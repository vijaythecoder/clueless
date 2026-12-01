#!/bin/sh
set -eu

cd "$(dirname "$0")"
target="$(rustc --print host-tuple)"
case "$target" in
    *-apple-darwin) ;;
    *) echo "This prototype requires macOS 15 or later." >&2; exit 1 ;;
esac

cargo build --manifest-path backend/Cargo.toml --locked
mkdir -p src-tauri/binaries
cp backend/target/debug/clueless-desktop-backend "src-tauri/binaries/clueless-desktop-backend-$target"
audio/build.sh "src-tauri/binaries/clueless-audio-$target"
npm exec --yes --package=@tauri-apps/cli@2.13.0 -- tauri build --debug --bundles app
