# Clueless Rust desktop prototype

This local macOS prototype bundles a Vue window, the Tauri Rust recorder, a native microphone and system-audio helper, and a Laravel Rust 0.1.4 SQLite service. Tauri starts a new authenticated loopback service for each launch. The service saves each finalized turn before the window shows it. History is stored under the prototype's own application support directory.

## Local build

Use macOS 15 or later, Xcode Command Line Tools, Rust 1.99+, and Node 22. From this directory:

```sh
npm ci
./build-local.sh
```

The bundle is written to `src-tauri/target/debug/bundle/macos/Clueless Rust Prototype.app`. To record, launch the bundle executable with `OPENAI_API_KEY` set in the environment. History can open without that variable. Allow the app to use the microphone and Screen & System Audio Recording when prompted. Restart the app if macOS requests it after a permission change.

The prototype uses two independent OpenAI Realtime transcription sessions. During recording it sends microphone and system audio to OpenAI and stores finalized text locally. The second app can be installed alongside the desktop app with its own macOS permissions and data directory.

## Checks

```sh
npm run check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo build --locked --manifest-path backend/Cargo.toml
python3 backend/tests/smoke.py backend/target/debug/clueless-desktop-backend
```

For the desktop recovery check, start a test call with distinct microphone and remote speech, wait for both source labels to appear on saved turns, and force-quit the app during the call. Relaunch the same bundle and open the call in History. The same finalized turns should appear once, in the same conversation.
