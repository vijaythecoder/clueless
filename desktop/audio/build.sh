#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    printf 'usage: %s <output-path>\n' "$0" >&2
    exit 2
fi

audio_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
output="$1"
arch="${ARCH:-$(uname -m)}"
mkdir -p -- "$(dirname -- "$output")"
module_cache="$(mktemp -d "${TMPDIR:-/tmp}/clueless-swift-modules.XXXXXX")"
trap 'rm -rf -- "$module_cache"' EXIT

xcrun swiftc -parse-as-library -O -target "${arch}-apple-macosx15.0" -module-cache-path "$module_cache" \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$audio_dir/Info.plist" \
    "$audio_dir/Capture.swift" "$audio_dir/PcmEncoder.swift" -o "$output"
