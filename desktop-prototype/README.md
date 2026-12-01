# Clueless v2 for macOS

The local desktop app bundles a Vue window, the Tauri Rust recorder, a native microphone and system-audio helper, and a Laravel Rust 0.1.4 SQLite service. Tauri starts a new authenticated loopback service for each launch. The service saves each finalized turn before the window shows it. History stays in the local SQLite database. Relaunching after a force-quit marks the call as interrupted and opens its saved turns in the original conversation.

## Local build

Use macOS 15 or later, Xcode Command Line Tools, Rust 1.99+, and Node 22. From this directory:

```sh
npm ci
./build-local.sh
```

The bundle is written to `src-tauri/target/debug/bundle/macos/Clueless Rust Prototype.app`. Copy the signed app to `~/Applications` and open that copy once so macOS can find it by bundle ID. Add the installed copy under Privacy & Security → Screen & System Audio Recording if the app is missing from that list, then fully quit and relaunch. Allow microphone access when prompted. Recording requires `OPENAI_API_KEY` in the app process environment. History can open without that variable.

The prototype uses two independent OpenAI Realtime transcription sessions. During recording it sends microphone and system audio to OpenAI and stores finalized text locally. The second app can be installed alongside the desktop app with its own macOS permissions and data directory.

## Checks

```sh
npm run check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo build --locked --manifest-path backend/Cargo.toml
python3 backend/tests/smoke.py backend/target/debug/clueless-desktop-backend
```

Set `CLUELESS_MICROPHONE_ONLY=1` in the app process environment to test only the microphone. Optionally set `CLUELESS_MICROPHONE_DEVICE` to its exact macOS display name to select a specific device. The microphone status shows the PCM packet count and peak input level. This mode leaves system audio off.

For the desktop recovery check, start a test call with distinct microphone and remote speech, wait for both source labels to appear on saved turns, and force-quit the app during the call. Relaunch the same bundle and open the call in History. Confirm the call is marked Interrupted and each previously finalized turn appears exactly once in the original conversation.
