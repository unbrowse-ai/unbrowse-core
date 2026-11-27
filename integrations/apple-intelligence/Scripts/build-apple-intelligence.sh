#!/bin/sh
# Builds the Apple Intelligence CLI (`unbrowse-apple`) for macOS and, when full Xcode's
# `appintentsmetadataprocessor` is present, extracts `Metadata.appintents` for Unbrowse.app.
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
echo "built $out/unbrowse-apple"

# When full Xcode is installed (such as macOS release runners), also extract App Intents
# metadata so Shortcuts, Siri, and Spotlight discover Unbrowse's App Intents.
processor=$(xcrun --find appintentsmetadataprocessor 2>/dev/null || true)
if [ -n "$processor" ] && [ -x "$processor" ]; then
  sdk=$(xcrun --show-sdk-path --sdk macosx)
  arch=$(uname -m)
  build_dir="$bin_dir/UnbrowseAppleIntelligence.build"
  if [ -d "$build_dir" ]; then
    "$processor" \
      --module-name UnbrowseAppleIntelligence \
      --sdk-root "$sdk" \
      --platform-family macOS \
      --deployment-target 14.0 \
      --target-triple "${arch}-apple-macos14.0" \
      --output "$out/Metadata.appintents" \
      "$build_dir" && echo "extracted $out/Metadata.appintents" || echo "warning: Metadata.appintents extraction skipped"
  fi
fi
