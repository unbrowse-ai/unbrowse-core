# Unbrowse Browser Extension (Plasmo — Chrome, Firefox, Safari)

Cross-browser WebExtension built with [Plasmo](https://docs.plasmo.com) that connects **Chrome**, **Firefox**, and **Safari** directly to your local Unbrowse node (`http://127.0.0.1:7788`).

## Features

- **Route discovery & replay for the active tab:** Toolbar badge shows how many routes exist for the site you are browsing; click the icon to inspect or replay read routes inline.
- **One-click route learning:** Click **Learn** (or right-click → *Unbrowse: Learn route from this page*) to turn the page you are viewing into a reusable HTTP route.
- **One-click session sharing (`POST /owner/import_session`):** Share your signed-in browser session for the current site into your local Unbrowse node's cookie jar and browser profile — counts only, cookies stay on your machine.
- **Signed local requests only:** Pure-TypeScript Keccak-256 + WebCrypto HMAC-SHA256 (`unbrowse/request/v2`, `unbrowse/reply/v1`) matching `unbrowse_core::signed`. Raw tokens are stored only in local extension storage and never cross the wire.

## Build and load locally

Requires Node 20.3+:

```sh
cd integrations/browser-extension
npm install

# Run protocol & signed loopback client tests (no browser needed)
npm test

# Build for Chrome (MV3), Firefox (MV3), and Safari (MV3)
npm run build:chrome     # -> build/chrome-mv3-prod
npm run build:firefox    # -> build/firefox-mv3-prod
npm run build:safari     # -> build/safari-mv3-prod
```

### Load in Chrome / Brave / Arc / Edge
1. Open `chrome://extensions`, turn on **Developer mode**.
2. Click **Load unpacked** and select `integrations/browser-extension/build/chrome-mv3-prod`.

### Load in Firefox
1. Open `about:debugging#/runtime/this-firefox`.
2. Click **Load Temporary Add-on…** and select `integrations/browser-extension/build/firefox-mv3-prod/manifest.json`.

### Load in Safari (macOS)
1. Run `sh scripts/safari-convert.sh` (requires Xcode's `safari-web-extension-converter`).
2. Open the generated project in `build/safari-xcode` and enable **Unbrowse for Safari** in Safari → Settings → Extensions.

## Connect to your local node

1. Open the extension popup → **Settings**.
2. Paste your Agent Token (`unbrowse agent token`) for route search, learning, and calls.
3. Optionally paste your Owner Token (`~/.unbrowse/owner.token`) to enable one-click **Share Session** and **Forget Session**.

## Licence

[Apache-2.0](../../LICENSE).
