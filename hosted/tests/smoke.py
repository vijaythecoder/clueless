#!/usr/bin/env python3
"""Exercise synthetic Recall ingest and viewer fan-out in a smoke-only meeting."""

import argparse
import base64
import concurrent.futures
import hashlib
import hmac
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


HTTP_TIMEOUT = 5
STREAM_TIMEOUT = 10
QUIET_SECONDS = 0.5


class SmokeError(RuntimeError):
    pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, _fp, _code, _msg, _headers, _url):
        return None


opener = urllib.request.build_opener(NoRedirect())


def check(condition, message):
    if not condition:
        raise SmokeError(message)


def required_env(name):
    value = os.environ.get(name, '').strip()
    check(value, f'Missing {name}')
    return value


def viewer_headers(token, **extra):
    return {'Authorization': f'Bearer {token}', **extra}


def request(url, *, headers=None, data=None, timeout=HTTP_TIMEOUT):
    return opener.open(urllib.request.Request(url, data=data, headers=headers or {}), timeout=timeout)


def status(url, **options):
    try:
        with request(url, **options) as response:
            return response.status
    except urllib.error.HTTPError as error:
        error.close()
        return error.code


def snapshot(meeting_url, token, after):
    headers = viewer_headers(token, Accept='application/json')
    with request(f'{meeting_url}/transcript?after={after}', headers=headers) as response:
        page = json.load(response)
    check(isinstance(page, dict), 'Transcript response must be a JSON object')
    cursor = page.get('cursor')
    turns = page.get('turns')
    check(type(cursor) is int and cursor >= after and isinstance(turns, list), 'Invalid transcript page or cursor')
    check(all(isinstance(turn, dict) and type(turn.get('id')) is int for turn in turns), 'Invalid transcript turn ID')
    return turns, cursor


def initial_cursor(meeting_url, token):
    cursor = 0
    for _ in range(25):
        turns, next_cursor = snapshot(meeting_url, token, cursor)
        if not turns:
            return next_cursor
        check(next_cursor > cursor, 'Transcript paging cursor did not advance')
        cursor = next_cursor
    raise SmokeError('Could not reach the end of the fixture transcript in 25 pages')


def recall_transcript(bot_id, participant_id, participant, text, relative, nonce):
    return json.dumps({
        'event': 'transcript.data',
        'data': {
            'bot': {'id': bot_id},
            'transcript': {'id': f'synthetic-transcript-{nonce}'},
            'recording': {'id': f'synthetic-recording-{nonce}'},
            'realtime_endpoint': {'id': f'synthetic-endpoint-{nonce}'},
            'data': {
                'participant': {'id': participant_id, 'name': participant, 'platform': 'microsoft_teams'},
                'words': [
                    {
                        'text': word,
                        'start_timestamp': {'relative': relative + index * 0.25},
                        'end_timestamp': {'relative': relative + index * 0.25 + 0.125},
                    }
                    for index, word in enumerate(text.split())
                ],
                'language_code': 'en',
            },
        },
    }, separators=(',', ':')).encode()


def signature_headers(secret, webhook_id, body, timestamp=None):
    timestamp = str(int(time.time()) if timestamp is None else timestamp)
    signature = base64.b64encode(hmac.digest(secret, f'{webhook_id}.{timestamp}.'.encode() + body, hashlib.sha256)).decode()
    return {
        'Content-Type': 'application/json',
        'webhook-id': webhook_id,
        'webhook-timestamp': timestamp,
        'webhook-signature': f'v1,{signature}',
    }


def post_webhook(url, body, headers):
    code = status(url, headers=headers, data=body)
    check(200 <= code < 300, f'Signed webhook returned HTTP {code}')


def read_stream(url, headers, count, ready):
    deadline = time.monotonic() + STREAM_TIMEOUT
    turns = []
    turn_id = None
    event_name = None
    data = []
    with request(url, headers=headers, timeout=HTTP_TIMEOUT) as response:
        check(response.headers.get_content_type() == 'text/event-stream', 'Viewer did not receive an SSE stream')
        ready.set()
        while time.monotonic() < deadline:
            try:
                raw = response.readline(65_537)
            except TimeoutError:
                if len(turns) == count:
                    return turns
                raise SmokeError('SSE stream timed out before all expected turns arrived') from None
            if not raw:
                break
            check(len(raw) <= 65_536, 'SSE line exceeded the smoke test limit')
            line = raw.decode('utf-8').rstrip('\r\n')
            if line.startswith(':'):
                continue
            if line:
                field, _, value = line.partition(':')
                value = value.lstrip(' ')
                if field == 'id':
                    turn_id = int(value)
                elif field == 'event':
                    event_name = value
                elif field == 'data':
                    data.append(value)
                continue
            if not data:
                continue
            check(turn_id is not None and event_name, 'SSE turn is missing its ID or event name')
            turn = json.loads('\n'.join(data))
            check(isinstance(turn, dict) and turn.get('id') == turn_id, 'SSE ID does not match the turn ID')
            turns.append(turn)
            check(len(turns) <= count, 'SSE emitted an unexpected additional turn')
            if len(turns) == count:
                deadline = min(deadline, time.monotonic() + QUIET_SECONDS)
            turn_id, event_name, data = None, None, []
    check(len(turns) == count, f'SSE delivered {len(turns)} of {count} expected turns')
    return turns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('base_url', help='Base URL for the smoke-only installation')
    args = parser.parse_args()
    parsed_url = urllib.parse.urlsplit(args.base_url)
    check(parsed_url.scheme in ('http', 'https') and parsed_url.hostname and not parsed_url.username
          and not parsed_url.password and not parsed_url.query and not parsed_url.fragment, 'Invalid base URL')
    base_url = args.base_url.rstrip('/')
    configured_secret = required_env('HOSTED_RECALL_SECRET')
    check(configured_secret.startswith('whsec_'), 'HOSTED_RECALL_SECRET must use the standard whsec_ format')
    secret = base64.b64decode(configured_secret.removeprefix('whsec_'), validate=True)
    check(secret, 'HOSTED_RECALL_SECRET has no signing key bytes')
    tokens = [value.strip() for value in required_env('HOSTED_VIEWER_TOKENS').split(',')]
    check(len(tokens) == 2 and all(tokens) and tokens[0] != tokens[1], 'Provide two distinct viewer tokens')
    bot_id = required_env('HOSTED_RECALL_BOT_ID')
    meeting_id = urllib.parse.quote(required_env('HOSTED_MEETING_ID'), safe='')
    meeting_url = f'{base_url}/meetings/{meeting_id}'
    webhook_url = f'{base_url}/webhooks/recall'
    nonce = uuid.uuid4().hex
    cursor = initial_cursor(meeting_url, tokens[0])
    check(snapshot(meeting_url, tokens[1], cursor) == ([], cursor), 'Viewers did not agree on the baseline cursor')

    bad_token = f'invalid-viewer-{nonce}'
    unassigned = os.environ.get('HOSTED_UNASSIGNED_VIEWER_TOKEN')
    for route in ('transcript', 'stream'):
        code = status(f'{meeting_url}/{route}?after={cursor}', headers=viewer_headers(bad_token))
        check(code == 401, f'Unrecognized viewer was not rejected from {route} (HTTP {code})')
        if unassigned:
            code = status(f'{meeting_url}/{route}', headers=viewer_headers(unassigned))
            check(code == 403, f'Unassigned viewer was not denied from {route} (HTTP {code})')
        wrong_meeting = f'{base_url}/meetings/other-{nonce}/{route}'
        check(status(wrong_meeting, headers=viewer_headers(tokens[0])) == 404,
              f'Viewer accessed another meeting through {route}')

    participants = ('Synthetic Alice', 'Synthetic Bob')
    texts = (f'Synthetic {nonce} turn one', f'Synthetic {nonce} turn two')
    participant_base = int(nonce[:7], 16) * 2 + 10
    bodies = [
        recall_transcript(bot_id, participant_base + index, participant, text, 10 + index * 3, nonce)
        for index, (participant, text) in enumerate(zip(participants, texts))
    ]
    bad_headers = signature_headers(b'invalid-smoke-signing-key', f'smoke-invalid-{nonce}', bodies[0])
    code = status(webhook_url, headers=bad_headers, data=bodies[0])
    check(code == 401, f'Invalid Recall signature was not rejected (HTTP {code})')
    stale_headers = signature_headers(secret, f'smoke-stale-{nonce}', bodies[0], int(time.time()) - 600)
    check(status(webhook_url, headers=stale_headers, data=bodies[0]) == 401,
          'Stale signed webhook was not rejected')
    other_body = recall_transcript(f'other-{bot_id}', participant_base, 'Other bot', 'Ignore me', 1, nonce)
    post_webhook(webhook_url, other_body, signature_headers(secret, f'smoke-other-bot-{nonce}', other_body))

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        readers = []
        for token in tokens:
            ready = threading.Event()
            headers = viewer_headers(token, Accept='text/event-stream')
            reader = pool.submit(read_stream, f'{meeting_url}/stream?after={cursor}', headers, 2, ready)
            readers.append((reader, ready))
        for reader, ready in readers:
            if not ready.wait(HTTP_TIMEOUT):
                if reader.done():
                    reader.result()
                raise SmokeError('SSE did not send headers before the first turn')

        first_headers = signature_headers(secret, f'smoke-first-{nonce}', bodies[0])
        replay_headers = signature_headers(secret, f'smoke-replayed-turn-{nonce}', bodies[0])
        with concurrent.futures.ThreadPoolExecutor(max_workers=3) as senders:
            deliveries = [
                senders.submit(post_webhook, webhook_url, bodies[0], headers)
                for headers in (first_headers, first_headers, replay_headers)
            ]
            for delivery in deliveries:
                delivery.result(timeout=HTTP_TIMEOUT)
        post_webhook(webhook_url, bodies[1], signature_headers(secret, f'smoke-second-{nonce}', bodies[1]))
        streams = [reader.result(timeout=STREAM_TIMEOUT + HTTP_TIMEOUT) for reader, _ in readers]

    turns, latest_cursor = snapshot(meeting_url, tokens[0], cursor)
    check([(turn.get('participant'), turn.get('text')) for turn in turns] == list(zip(participants, texts)),
          'Transcript did not contain exactly the two distinct synthetic turns')
    first_id, second_id = [turn['id'] for turn in turns]
    check(cursor < first_id < second_id and latest_cursor == second_id, 'Transcript IDs or cursor are out of order')
    check(streams == [turns, turns], 'Concurrent viewers did not receive the same ordered turns as the transcript')
    check(snapshot(meeting_url, tokens[1], first_id) == ([turns[1]], second_id), 'Cursor backfill did not return just the second turn')

    headers = viewer_headers(tokens[1], Accept='text/event-stream', **{'Last-Event-ID': str(first_id)})
    resumed = read_stream(f'{meeting_url}/stream', headers, 1, threading.Event())
    check(resumed == [turns[1]], 'Last-Event-ID reconnect did not return just the second turn')
    print('PASS: signed ingest, replay deduplication, two authorized SSE viewers, cursor backfill, and reconnect')


if __name__ == '__main__':
    try:
        main()
    except (SmokeError, OSError, ValueError) as exc:
        sys.exit(f'FAIL: {exc}')
