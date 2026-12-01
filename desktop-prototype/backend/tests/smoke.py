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
