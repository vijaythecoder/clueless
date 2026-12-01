# Clueless v2 for macOS

Clueless v2 bundles Vue, a Tauri Rust recorder, a native macOS audio helper, and a Laravel Rust 0.1.4 service backed by SQLite. Tauri launches the service on authenticated loopback. Each finalized turn commits before it appears in the window. Relaunching after an unexpected quit marks the call Interrupted and opens its saved turns in the original conversation.

## Build the desktop app

Use macOS 15 or later, Xcode Command Line Tools, Rust 1.99+, and Node 22. From this directory:

```sh
npm ci
./build-local.sh
```

The bundle is at `src-tauri/target/debug/bundle/macos/Clueless v2.app`. It keeps the earlier Rust prototype’s bundle identifier and data directory. Quit the earlier Rust prototype before opening v2. The legacy NativePHP app can run separately.

Open **Settings** to configure the OpenAI key in macOS Keychain. Launches can also supply `OPENAI_API_KEY` in the app environment. History and editing work without a key. Grant Clueless microphone and screen/system-audio access in macOS privacy settings before using both sources. See [Tauri’s macOS bundle guide](https://v2.tauri.app/distribute/macos-application-bundle/).

## Local calls and history

- **Calls** records microphone and system audio through independent OpenAI Realtime sessions. The app saves the transcript in local SQLite.
- Choose a **Live coaching** template to analyze finalized text through OpenAI Responses while recording continues. **Coaching** can also analyze recent saved turns on demand.
- **Details** edits conversation names and notes, displays imported insights, and imports previous Clueless data from the default NativePHP database locations. Import reads the legacy database and copies conversation history, transcript turns, insights, custom templates, and variables. Enter API credentials in v2 Settings.
- **Templates** and **Variables** edit analysis prompts and replacements, with JSON import and export.

Set `CLUELESS_MICROPHONE_ONLY=1` in the app process environment to capture only the microphone. Optionally set `CLUELESS_MICROPHONE_DEVICE` to the exact macOS device display name. The microphone status shows packet count and peak level in this mode.

## Teams and Sales Tools

The **Teams** workspace connects to the separate [Laravel Rust hosted service](../hosted/README.md). Set the service URL and control token in the app, then approve joining a Teams meeting. The hosted service needs Postgres, Recall credentials, and a public HTTPS webhook. Clueless attaches the transcript to the original conversation on reconnect and can use an explicitly assigned salesperson for coaching.

**Sales Tools** supports configured HTTPS MCP servers, optional bearer tokens in Keychain, discovery, and connection checks. Enable Sales Tools explicitly for a live call or a manual analysis. Review and approve or deny each requested tool call from the selected conversation before any tool executes.

## Development checks

```sh
npm run check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo build --locked --manifest-path backend/Cargo.toml
python3 backend/tests/smoke.py backend/target/debug/clueless-desktop-backend
```

For a desktop recovery check, start a test call with distinct microphone and remote speech. Wait for both source labels on saved turns, force-quit Clueless during the call, and relaunch the same bundle. In History, confirm the call is marked Interrupted and each previously finalized turn appears once.
