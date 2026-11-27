#!/bin/sh
# Builds the native macOS Apple Intelligence CLI (`unbrowse-apple`) for bundling inside
# Unbrowse.app/Contents/MacOS/ and the macOS CLI archive.
#
#   usage: build-apple-intelligence.sh [out-dir]
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
out=${1:-"$here/.build/dist"}
mkdir -p "$out"

cd "$here"
swift build -c release --product unbrowse-apple

bin_dir=$(swift build -c release --show-bin-path)
install -m 0755 "$bin_dir/unbrowse-apple" "$out/unbrowse-apple"
if [ "${REQUIRE_FOUNDATION_MODELS:-0}" = "1" ]; then
    status_json=$("$out/unbrowse-apple" status --json)
    if ! printf '%s\n' "$status_json" | grep -q '"compiled_with_foundation_models"[[:space:]]*:[[:space:]]*true'; then
        echo "error: unbrowse-apple was built without FoundationModels (macOS 26 SDK required for release builds)" >&2
        exit 1
    fi
fi
echo "built $out/unbrowse-apple"
