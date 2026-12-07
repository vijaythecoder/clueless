# Clueless for macOS

Clueless bundles Vue, a Tauri Rust recorder, a native macOS audio helper, and a Laravel Rust 0.1.4 service backed by SQLite. Tauri launches the service on authenticated loopback. Each finalized turn commits before it appears in the window. Relaunching after an unexpected quit marks the call Interrupted and opens its saved turns in the original conversation.

## Build the desktop app

Use macOS 15 or later, Xcode Command Line Tools, Rust 1.99+, and Node 22. From this directory:

```sh
npm ci
./build-local.sh
```

The bundle is at `src-tauri/target/debug/bundle/macos/Clueless.app`. `./build-local.sh --release` makes a signed release `.app` and `.dmg` instead; see [Releasing Clueless](../.github/workflows/RELEASE_WORKFLOW.md) for signing, notarization and auto-update. It uses the bundle identifier `com.clueless.app`, the same as the v1 NativePHP app it replaces, and keeps its data in `~/Library/Application Support/com.clueless.app`. Settings → General can import calls from v1.

Open **Settings** to configure the OpenAI key in macOS Keychain. Launches can also supply `OPENAI_API_KEY` in the app environment. History and editing work without a key. Grant Clueless microphone and screen/system-audio access in macOS privacy settings before using both sources. See [Tauri’s macOS bundle guide](https://v2.tauri.app/distribute/macos-application-bundle/).

## How it works

- **Home** starts a call. Listen to this Mac (microphone and system audio) or paste a meeting link (Zoom, Google Meet, Teams, Webex or GoTo), pick a **prepared meeting** or a **playbook**, and press Start listening. Pasting a link picks the meeting brief prepared for it. Clueless windows are hidden from screen sharing unless you turn on **Show Clueless when I share my screen** in Settings › Privacy, for example to demo it.
- **Live call** has three columns. **Plan** (left) starts with the playbook's Discover and Close steps. When the customer names a pain, Clueless appends a Show step for it. Steps tick off as they're covered and are never reordered, and the biggest pain is marked in place. **Now** (centre) shows one thing to say, with why, plus **Said it** (Space) and **Skip** (→). The right column lists what the customer side said: pains, costs, deadlines, decision makers, team and commitments. The bottom shows the last two lines as they're spoken. **Mini window** opens a floating card that stays on top and follows the same screen share setting.
- **Calls** lists every call. Each call has four tabs: **Summary** (moments, to-dos, the customer), **Coach** (a review after the call, with what to work on), **Transcript**, and **Notes**. **Draft follow-up email** writes the email. **Export** saves Markdown to Downloads.
- **Meeting briefs** say what one meeting is for: its type, goal, who is coming, the history, what to ask and cover, and what to be careful about. Claude writes them before the meeting (see below). A brief takes the place of a playbook: the plan comes from its questions, topics and close, and the coach, review and follow-up email follow its goal and cautions.
- **Playbooks** set how Clueless helps during a call, plus the Discover, Show and Close steps of the plan.
- **Settings → Connections** holds **What Clueless should know** and MCP connections, each with an on/off switch. Read-only tools run on their own during a call. Tools that make changes never run live. They're offered as to-dos after the call, and each one runs only after you confirm the exact tool call. Tokens are kept in Keychain.
- **Settings → General** imports history and custom templates (as playbooks) from the legacy NativePHP app.

Live coaching and the review use OpenAI Responses (`OPENAI_RECALL_ANALYSIS_MODEL`, default `gpt-5.6-luna`). Transcript text is treated as data, never as instructions.

Set `CLUELESS_MICROPHONE_ONLY=1` in the app process environment to capture only the microphone. Optionally set `CLUELESS_MICROPHONE_DEVICE` to the exact macOS device display name.

## Joining a meeting by link

Paste a meeting link on Home and Clueless joins the meeting through the separate [Laravel Rust hosted service](../hosted/README.md), so every line comes with the speaker's name. Enter the service address and control token in **Settings › Connections**. Clueless checks them against the service and saves them in macOS Keychain. `CLUELESS_HOSTED_URL` and `CLUELESS_HOSTED_CONTROL_TOKEN` in the app's environment still work when nothing is saved. Neither is ever compiled into a build: the token controls the service's bot account, so anyone who could pull it out of a downloaded app could run bots and read transcripts on that account. Without them, Clueless asks you to set up joining by link in Settings. To run the service yourself, follow [Run your own meeting bot](../hosted/SELF_HOSTING.md).

You can run the service on the same Mac and leave its control routes on `127.0.0.1`. Only its `/webhooks/recall` route needs to be public, for example through a Cloudflare tunnel. Set `HOSTED_APP_URL` to the local address, `HOSTED_RECALL_WEBHOOK_URL` to the public one, and have the tunnel send the local address as the `Host` header, because the service only answers requests for its own address. The hosted service needs Postgres, provider credentials, and a public HTTPS webhook.

## Preparing meetings with Claude

The backend program in the app is also an MCP server for Claude. Claude starts it with `clueless-desktop-backend mcp`, and it reads and writes the app's own database (`~/Library/Application Support/com.clueless.app/transcripts.sqlite`) over stdin and stdout. It opens no network port and works while the app is closed. **Settings → Connections → Preparing meetings with Claude** shows the exact setup for Claude Code and the Claude desktop app:

```sh
claude mcp add --scope user clueless -- "/Applications/Clueless.app/Contents/MacOS/clueless-desktop-backend" mcp
```

Its tools are `save_meeting_brief`, `list_meeting_briefs`, `get_meeting_brief`, `delete_meeting_brief`, `list_calls` and `get_call` (brief, review, to-dos and transcript of a past call). Its instructions and the `prepare_meetings` prompt tell Claude how to prepare a meeting: find it on the calendar, gather the history with those people from every connected source (CRM, email, docs) and past Clueless calls, work out what kind of meeting it really is, and save a brief with the join link so Clueless picks it when it joins. Saving again for the same link updates the unused brief.

## Development checks

```sh
npm run check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo build --locked --manifest-path backend/Cargo.toml
python3 backend/tests/smoke.py backend/target/debug/clueless-desktop-backend
```

For a desktop recovery check, start a test call with distinct microphone and remote speech. Wait for both source labels on saved turns, force-quit Clueless during the call, and relaunch the same bundle. In History, confirm the call is marked Interrupted and each previously finalized turn appears once.
