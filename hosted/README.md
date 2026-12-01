# Clueless hosted prototype

Laravel Rust 0.1.4 accepts finalized Teams transcript events from one configured Recall bot. Two scoped viewer tokens can read the same meeting over HTTP or subscribe to its live server-sent events. Postgres stores one row per finalized turn. The application ignores other bot IDs and non-final events.

## Start locally

Use Rust 1.99+, Python 3.9+ for the smoke test, and a dedicated Postgres database. Set these environment variables before starting the application.

| Variable | Purpose |
| --- | --- |
| `HOSTED_DATABASE_URL` | Connection URL for the prototype Postgres database |
| `HOSTED_MEETING_ID` | Meeting path identifier, such as `synthetic-teams-meeting` |
| `HOSTED_RECALL_BOT_ID` | Bot permitted to publish into this meeting |
| `HOSTED_RECALL_SECRET` | Recall signing key in `whsec_<base64>` format. Generate a random key for synthetic testing. |
| `HOSTED_VIEWER_TOKENS` | Two distinct, comma-separated, randomly generated URL-safe tokens, at least 32 characters each |
| `HOSTED_UNASSIGNED_VIEWER_TOKEN` | Optional third identity without meeting access, used by the smoke test |
| `HOSTED_APP_URL` | Trusted origin. Defaults to `http://127.0.0.1`. |

Run from the repository root.

```sh
cargo run --locked --manifest-path hosted/Cargo.toml -- migrate --force
cargo run --locked --manifest-path hosted/Cargo.toml -- serve --host 127.0.0.1 --port 8080
```

Run the test from a second shell with the same configuration. Use a dedicated fixture meeting because the smoke test saves two synthetic turns.

```sh
python3 hosted/tests/smoke.py http://127.0.0.1:8080
```

The test opens two concurrent connections before it sends any turns. It checks identical IDs and content in both streams, parallel provider retries, replay under a new webhook ID, signed request rejection, meeting authorization, and reconnect from the last received event. Use a third token to exercise a recognized viewer without a grant.

## HTTP API

- `POST /webhooks/recall` takes the Recall `transcript.data` payload and `webhook-id`, `webhook-timestamp`, and `webhook-signature` headers.
- `GET /meetings/{id}/transcript?after=0` returns an ordered page with `turns` and the next `cursor`. Authenticate with `Authorization: Bearer <token>`.
- `GET /meetings/{id}/stream?after=0` sends the same turns as SSE `transcript` events. Supply the same authorization header. On reconnect, `Last-Event-ID` takes precedence over `after`.

The prototype uses configured tokens and a preassigned bot ID. The smoke test simulates Recall traffic and runs without provider credentials or paid requests. The stream polls committed rows and uses turn IDs as cursors, so readers can catch up from Postgres after a disconnect.
