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

# When full Xcode is available (e.g. macOS 26 release runners), also build the native App Intents
# extension bundle (`UnbrowseIntents.appex`) with extracted `Metadata.appintents` so dragging
# `Unbrowse.app` from `Unbrowse-macos-arm64.dmg` registers Unbrowse directly in Siri, Spotlight,
# and Apple Shortcuts with zero extra setup.
if processor=$(xcrun --find appintentsmetadataprocessor 2>/dev/null); then
    swift build -c release --product UnbrowseIntents
    appex="$out/UnbrowseIntents.appex"
    rm -rf "$appex"
    mkdir -p "$appex/Contents/MacOS" "$appex/Contents/Resources"
    install -m 0755 "$bin_dir/UnbrowseIntents" "$appex/Contents/MacOS/UnbrowseIntents"
    cat > "$appex/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Unbrowse Intents</string>
  <key>CFBundleExecutable</key><string>UnbrowseIntents</string>
  <key>CFBundleIdentifier</key><string>network.unbrowse.window.intents</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>UnbrowseIntents</string>
  <key>CFBundlePackageType</key><string>XPC!</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>EXAppExtensionAttributes</key>
  <dict>
    <key>EXExtensionPointIdentifier</key><string>com.apple.appintents-extension</string>
  </dict>
</dict>
</plist>
PLIST
    if "$processor" \
        --output "$appex/Contents/Resources" \
        --toolchain-dir "$(dirname "$(dirname "$processor")")" \
        --module-name UnbrowseAppleIntelligence \
        --sdk-root "$(xcrun --show-sdk-path)" \
        --binary-file "$appex/Contents/MacOS/UnbrowseIntents" \
        --swift-version 6.0 2>/dev/null \
        && [ -d "$appex/Contents/Resources/Metadata.appintents" ]; then
        echo "built $appex (with Metadata.appintents)"
    else
        # Never ship a half-wired .appex without Metadata.appintents: appintentsd ignores it.
        rm -rf "$appex"
        echo "note: appintentsmetadataprocessor did not emit Metadata.appintents; skipping UnbrowseIntents.appex"
    fi
fi
echo "built $out/unbrowse-apple"
