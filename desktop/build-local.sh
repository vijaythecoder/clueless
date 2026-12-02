#!/bin/sh
# Builds Clueless for this Mac.
#   ./build-local.sh            debug .app, signed ad hoc (for development)
#   ./build-local.sh --release  release .app and .dmg
#
# Release builds are signed and notarized when these are set:
#   APPLE_SIGNING_IDENTITY                  for example "Developer ID Application: Name (TEAMID)"
#   APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID  Apple ID, app-specific password and team, for notarization
#   TAURI_SIGNING_PRIVATE_KEY               also builds signed auto-update artifacts
set -eu

cd "$(dirname "$0")"
target="$(rustc --print host-tuple)"
case "$target" in
    *-apple-darwin) ;;
    *) echo "Clueless requires macOS 15 or later." >&2; exit 1 ;;
esac

profile=debug
case "${1:-}" in
    "") ;;
    --release) profile=release ;;
    *) echo "usage: $0 [--release]" >&2; exit 2 ;;
esac

if [ "$profile" = release ]; then
    cargo build --manifest-path backend/Cargo.toml --locked --release
else
    cargo build --manifest-path backend/Cargo.toml --locked
fi
mkdir -p src-tauri/binaries
cp "backend/target/$profile/clueless-desktop-backend" "src-tauri/binaries/clueless-desktop-backend-$target"
audio/build.sh "src-tauri/binaries/clueless-audio-$target"

tauri() {
    npm exec --yes --package=@tauri-apps/cli@2.13.0 -- tauri "$@"
}
if [ "$profile" = debug ]; then
    tauri build --debug --bundles app
elif [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    tauri build --bundles app,dmg --config src-tauri/tauri.updater.conf.json
else
    tauri build --bundles app,dmg
fi
