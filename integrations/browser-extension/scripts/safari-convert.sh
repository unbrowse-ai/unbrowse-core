#!/bin/sh
# Converts Plasmo's Safari MV3 build (`build/safari-mv3-prod`) into a native macOS Safari Web
# Extension Xcode project using Apple's `xcrun safari-web-extension-converter`.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$here"

if [ ! -d build/safari-mv3-prod ]; then
  npm run build:safari
fi

xcrun safari-web-extension-converter build/safari-mv3-prod \
  --project-location build/safari-xcode \
  --app-name "Unbrowse for Safari" \
  --bundle-identifier network.unbrowse.safari \
  --macos-only \
  --no-prompt \
  --force

echo "Safari Web Extension Xcode project written to $here/build/safari-xcode"
