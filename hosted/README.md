# Clueless hosted prototype

Laravel Rust 0.1.4 accepts signed meeting transcript events from Recall. Two scoped viewer tokens can read a preassigned meeting over HTTP or subscribe to its server-sent events. An optional control API can create and stop a Recall bot for a Zoom, Google Meet, Microsoft Teams, Webex or GoTo Meeting join link. Postgres stores one row per finalized turn.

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
| `HOSTED_APP_URL` | Trusted origin. Defaults to `http://127.0.0.1`. For bot control, use a public HTTPS origin or set a webhook override. |
| `HOSTED_RECALL_API_KEY` | Recall API key. Set together with the region and control token to enable bot control. |
| `HOSTED_RECALL_REGION` | Recall workspace region, for example `us-west-2`. |
| `HOSTED_CONTROL_TOKEN` | Distinct, random URL-safe operator token, 32–512 characters. |
| `HOSTED_RECALL_WEBHOOK_URL` | Optional public HTTPS callback ending in `/webhooks/recall`; defaults to that path on `HOSTED_APP_URL`. |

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

The smoke test simulates Recall traffic for the preassigned bot and uses no provider credentials. The stream polls committed rows and uses turn IDs as cursors, so readers can catch up from Postgres after a disconnect. Turns include a nullable provider `participant_id`. Rows saved before that field was added return `null`.

### Optional meeting bot control

To run the bot service on your own Mac for the Clueless app, follow [Run your own meeting bot](SELF_HOSTING.md).

You can omit the preassigned meeting and its viewer tokens when only using dynamic control. The Recall signing secret is required in either mode. Configure the bot-status webhook in the Recall dashboard to use the same signed callback as the live transcript webhook for prompt updates when the bot leaves or fails. Status polling uses the provider API as a fallback.

- `GET /connection` returns `{"service":"clueless-meeting-bot"}` when joining by link is set up and the token is right. The app calls it before saving the address and token.
- `POST /captures` with JSON `{"meeting_url":"https://teams.microsoft.com/meet/…","bot_name":"Jordan's notetaker"}` returns `{id,status}`. `bot_name` is optional and is the name other participants see. It defaults to `Clueless` and can be up to 100 characters.
- `POST /captures/{id}/stop` requests that the bot leave and returns `{id,status}`.
- `GET /captures/{id}/turns?after=0` returns `{turns,cursor,status}`.

Authenticate these routes with `Authorization: Bearer <HOSTED_CONTROL_TOKEN>`. A successful start acknowledges the bot reservation and can precede admission to the meeting. A timeout leaves the meeting reserved until the bot can be identified by its provider metadata or a signed webhook. Repeating start for a reserved meeting join link returns the same capture; a bot must reach a confirmed terminal state before that link is available for another bot. The join link and its password are passed to Recall at creation and are not stored in the hosted database.
