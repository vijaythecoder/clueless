#!/usr/bin/env python3
"""Exercise an isolated SQLite database, including cross-process replay."""

import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request


def request(port, path, token=None, data=None, content_type='application/json'):
    headers = {'Accept': 'application/json'}
    if token is not None:
        headers['Authorization'] = f'Bearer {token}'
    if data is not None:
        if content_type:
            headers['Content-Type'] = content_type
        data = json.dumps(data).encode()
    url = f'http://127.0.0.1:{port}/api/{path}'
    try:
        with urllib.request.urlopen(urllib.request.Request(url, data, headers), timeout=3) as response:
            return response.status, json.load(response)
    except urllib.error.HTTPError as error:
        error.close()
        return error.code, None


def available_port():
    with socket.socket() as endpoint:
        endpoint.bind(('127.0.0.1', 0))
        return endpoint.getsockname()[1]


def await_ready(process, port, token):
    deadline = time.monotonic() + 8
    while process.poll() is None and time.monotonic() < deadline:
        try:
            assert request(port, 'health', token) == (200, {'service': 'clueless-desktop', 'status': 'ok'})
            return
        except urllib.error.URLError:
            time.sleep(0.05)
    raise RuntimeError('The sidecar did not become ready')


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(4)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    token = secrets.token_urlsafe(32)
    with tempfile.TemporaryDirectory(prefix='clueless-backend-smoke-') as scratch:
        database = Path(scratch) / 'application data' / 'meetings.sqlite'
        env = {
            **os.environ,
            'DESKTOP_DB_PATH': str(database),
            'DESKTOP_API_TOKEN': token,
            'DESKTOP_PARENT_PIPE': '1',
        }
        subprocess.run([binary, 'migrate', '--force'], env=env, cwd=scratch, check=True, timeout=10)
        assert database.is_file()

        rejected = subprocess.run(
            [binary, 'serve', '--host', '0.0.0.0', '--port', '0'],
            env=env, cwd=scratch, stdin=subprocess.DEVNULL, capture_output=True, timeout=3,
        )
        assert rejected.returncode != 0 and b'only serves on 127.0.0.1' in rejected.stderr

        port = available_port()
        serve = [binary, 'serve', '--host', '127.0.0.1', '--port', str(port)]
        process = subprocess.Popen(serve, env=env, cwd=scratch, stdin=subprocess.PIPE)
        try:
            await_ready(process, port, token)
            assert request(port, 'health')[0] == 401
            assert request(port, 'conversations', secrets.token_urlsafe(32))[0] == 401
            assert request(port, 'conversations', data={})[0] == 401
            assert request(port, 'conversations', token, data={}, content_type='text/plain')[0] == 415
            assert request(port, 'conversations', token, data={'unexpected': True})[0] == 400
            assert request(port, 'conversations/100/turns', token)[0] == 404

            created, conversation = request(port, 'conversations', token, data={})
            assert created == 201 and conversation['created_at'].endswith('Z')
            assert conversation['status'] == 'recording'
            path = f'conversations/{conversation["id"]}/turns'
            assert request(port, path)[0] == 401
            assert request(port, path, data={})[0] == 401
            assert request(port, path, token, data={'source': 'invalid', 'item_id': 'anything', 'text': 'anything'})[0] == 400

            mic = {'source': 'mic', 'item_id': 'item-synthetic', 'text': 'Synthetic microphone turn'}
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as workers:
                duplicates = list(workers.map(lambda _: request(port, path, token, data=mic), range(4)))
            assert sorted(status for status, _ in duplicates) == [200, 200, 200, 201]
            turn = duplicates[0][1]
            assert all(saved == turn for _, saved in duplicates)
            assert request(port, path, token, data={**mic, 'text': 'Discard this replay body'}) == (200, turn)
            assert request(port, 'conversations/100/turns', token, data=mic)[0] == 404

            code, system = request(port, path, token, data={**mic, 'source': 'system', 'text': 'Synthetic system turn'})
            assert code == 201 and system['id'] != turn['id']
            assert request(port, path, token) == (200, [turn, system])

            created, finished = request(port, 'conversations', token, data={})
            assert created == 201 and finished['status'] == 'recording'
            finish_path = f'conversations/{finished["id"]}/finish'
            assert request(port, finish_path, data={'interrupted': False})[0] == 401
            assert request(port, finish_path, token, data={})[0] == 400
            assert request(port, finish_path, token, data={'interrupted': False}) == (200, None)
            assert request(port, finish_path, token, data={'interrupted': False}) == (200, None)
            finished['status'] = 'completed'
            listed = request(port, 'conversations', token)[1]
            assert listed[0]['ended_at'].endswith('Z')
            finished['ended_at'] = listed[0]['ended_at']
            assert listed == [finished, conversation]

            # Playbooks replace templates: Discover/Always/Close steps, no variables.
            status, books = request(port, 'templates', token, data={'action': 'list'})
            sales = next(book for book in books['playbooks'] if book['id'] == 'sales')
            assert status == 200 and sales['discover'] and sales['close'] and sales['always'] == []
            assert request(port, 'variables', token, data={'action': 'list'})[0] in (404, 405)
            assert request(port, 'templates', token, data={'action': 'export'})[0] in (400, 422)
            draft = {'name': ' Renewal ', 'prompt': 'Help renew.', 'description': '', 'discover': ['Usage', ' '], 'always': [], 'close': ['Agree terms']}
            status, saved = request(port, 'templates', token, data={'action': 'save', 'playbook': draft})
            book = next(book for book in saved['playbooks'] if book['id'] == saved['saved_id'])
            assert status == 200 and book['name'] == 'Renewal' and book['discover'] == ['Usage'] and book['description'] is None
            assert request(port, 'templates', token, data={'action': 'save', 'playbook': {**draft, 'discover': ['x'] * 13}})[0] == 422

            # Live state, review and to-dos belong to a call.
            live = f'conversations/{conversation["id"]}/live'
            assert request(port, live, token) == (200, None)
            state = {'playbook_id': 'sales', 'plan': [], 'facts': []}
            assert request(port, live, token, data=state) == (200, state)
            assert request(port, live, token) == (200, state)
            assert request(port, 'conversations/999/live', token, data=state)[0] == 404
            review = f'conversations/{conversation["id"]}/review'
            assert request(port, review, token, data={'title': 'Northwind — Discovery', 'who': 'Maya Chen'})[0] == 200
            listed = request(port, 'conversations', token)[1]
            assert listed[1]['title'] == 'Northwind — Discovery' and listed[1]['who'] == 'Maya Chen' and listed[1]['playbook_id'] == 'sales'
            conversation.update(title=listed[1]['title'], who='Maya Chen', playbook_id='sales')
            todos = {'action': 'generated', 'conversation_id': conversation['id'], 'items': [
                {'text': 'Send the migration guide', 'tool': None},
                {'text': 'Create a quote', 'tool': {'server_label': 'pricing', 'name': 'create_quote', 'connection': 'Pricing'}}]}
            status, result = request(port, 'todos', token, data=todos)
            assert status == 200 and [item['text'] for item in result['todos']] == ['Send the migration guide', 'Create a quote']
            first = result['todos'][0]['id']
            request(port, 'todos', token, data={'action': 'toggle', 'id': first, 'done': True})
            assert [item['text'] for item in request(port, 'todos', token, data={'action': 'list'})[1]['todos']] == ['Create a quote']
            request(port, 'todos', token, data=todos)
            assert len(request(port, 'todos', token, data={'action': 'list', 'conversation_id': conversation['id']})[1]['todos']) == 3
            assert request(port, 'settings', token, data={'action': 'get'}) == (200, {'context': '', 'screen_share_visible': False})
            assert request(port, 'settings', token, data={'action': 'save', 'context': 'We sell Clueless.'}) == (200, {'context': 'We sell Clueless.', 'screen_share_visible': False})
            assert request(port, 'settings', token, data={'action': 'screen_share', 'visible': True}) == (200, {'context': 'We sell Clueless.', 'screen_share_visible': True})
            assert request(port, 'conversations', token) == (200, [finished, conversation])
            assert all(turn['created_at'].endswith('Z') for turn in request(port, path, token)[1])
            turn, system = request(port, path, token)[1]

            # Meeting briefs: Claude saves them over MCP while the app is running.
            mcp_env = {key: value for key, value in env.items() if key != 'DESKTOP_API_TOKEN'}
            messages = [
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
                    'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'smoke', 'version': '1'}}},
                {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': 'save_meeting_brief', 'arguments': {
                    'title': 'Northwind renewal', 'meeting_type': 'Renewal', 'goal': 'Agree terms',
                    'starts_at': '2030-01-02T10:00:00-08:00', 'meeting_url': 'https://us02web.zoom.us/j/123?pwd=x',
                    'questions': ['Who signs?'], 'people': [{'name': 'Maya Chen', 'role': 'COO', 'side': 'them'}]}}},
                {'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {'name': 'save_meeting_brief', 'arguments': {
                    'title': 'x', 'meeting_type': 'y', 'goal': ''}}},
                {'jsonrpc': '2.0', 'id': 4, 'method': 'tools/call', 'params': {'name': 'list_calls', 'arguments': {}}},
            ]
            served = subprocess.run(
                [binary, 'mcp'], env=mcp_env, cwd=scratch, capture_output=True, text=True, timeout=10,
                input=''.join(json.dumps(message) + '\n' for message in messages),
            )
            replies = [json.loads(line) for line in served.stdout.splitlines()]
            assert [reply['id'] for reply in replies] == [1, 2, 3, 4], served.stdout
            assert replies[0]['result']['serverInfo']['name'] == 'clueless'
            saved = json.loads(replies[1]['result']['content'][0]['text'])
            assert saved['status'] == 'created' and saved['brief']['starts_at'] == '2030-01-02T18:00:00Z'
            assert replies[2]['result']['isError'] and replies[2]['result']['content'][0]['text'] == 'goal is required'
            listed_calls = json.loads(replies[3]['result']['content'][0]['text'])['calls']
            assert [call['id'] for call in listed_calls] == [conversation['id']]
            brief = saved['brief']['id']
            found = request(port, 'briefs', token, data={'action': 'match', 'meeting_url': 'https://zoom.us/j/123'})
            assert found[0] == 200 and found[1]['brief']['id'] == brief
            assert request(port, 'briefs', token, data={'action': 'list', 'upcoming': True})[1]['briefs'][0]['id'] == brief
            status, linked = request(port, 'briefs', token, data={'action': 'link', 'id': brief, 'conversation_id': finished['id']})
            assert status == 200 and linked['conversation_id'] == finished['id']
            assert request(port, 'briefs', token, data={'action': 'link', 'id': brief, 'conversation_id': conversation['id']})[0] == 409
            assert request(port, 'briefs', token, data={'action': 'match', 'meeting_url': 'https://zoom.us/j/123'}) == (200, {'brief': None})
            owned = request(port, 'briefs', token, data={'action': 'for_conversation', 'conversation_id': finished['id']})
            assert owned[1]['brief']['id'] == brief
            # Saving without an id updates only the unused brief with the same link and start time.
            def save_brief(starts_at=None, url='https://zoom.us/j/456'):
                fields = {'title': 'Room', 'meeting_type': 'Check-in', 'goal': 'Catch up', 'meeting_url': url}
                if starts_at:
                    fields['starts_at'] = starts_at
                status, saved = request(port, 'briefs', token, data={'action': 'save', 'brief': fields})
                assert status == 200, status
                return saved['id']
            timed = save_brief('2030-01-03T10:00:00Z')
            undated = save_brief()
            assert undated != timed, 'an undated save must not overwrite a timed brief'
            assert save_brief('2030-01-03T10:00:00Z') == timed
            assert save_brief() == undated
            # A link match skips briefs for meetings that started more than 12 hours ago.
            save_brief('2020-01-01T10:00:00Z', 'https://zoom.us/j/789')
            assert request(port, 'briefs', token, data={'action': 'match', 'meeting_url': 'https://zoom.us/j/789'}) == (200, {'brief': None})
            finished['title'] = 'Northwind renewal'
            assert request(port, 'conversations', token) == (200, [finished, conversation])

            competing = subprocess.run(
                [*serve[:-1], '0'], env=env, cwd=scratch, stdin=subprocess.DEVNULL,
                capture_output=True, timeout=4,
            )
            assert competing.returncode != 0 and b'already open' in competing.stderr
            assert request(port, 'conversations', token) == (200, [finished, conversation])

            process.kill()
            assert process.wait(timeout=4) < 0, 'The original sidecar must be force-killed'
        finally:
            stop(process)

        process = subprocess.Popen(serve, env=env, cwd=scratch, stdin=subprocess.PIPE)
        try:
            await_ready(process, port, token)
            conversation['status'] = 'interrupted'
            assert request(port, 'conversations', token) == (200, [finished, conversation])
            assert request(port, path, token) == (200, [turn, system])
            assert request(port, path, token, data=mic) == (200, turn)
            assert request(port, path, token, data={**mic, 'source': 'system'}) == (200, system)
            process.stdin.close()
            assert process.wait(timeout=4) == 0, 'Parent pipe EOF did not stop the sidecar'
        finally:
            stop(process)
    print('PASS: concurrent deduplication, clean call finish, exclusive ownership, and crash recovery for both sources')


if __name__ == '__main__':
    main()
