# Unbrowse for Raycast (Commands + Raycast AI `@unbrowse`)

Native [Raycast](https://www.raycast.com) extension for your local [Unbrowse](https://unbrowse.ai) node. Run browserless web goals, search & replay learned API routes, walk new sites, manage signed-in sessions, and invoke `@unbrowse` directly from Raycast AI — all over Unbrowse's signed local protocol (`unbrowse/request/v2` + `unbrowse/reply/v1`).

## Features

- **Zero-setup local discovery**: Automatically reads `~/.unbrowse/bridges/first` → `bridges/agent-<id>.token` (falling back to `bridges/agent-0.token`) and `~/.unbrowse/owner.token`, with optional overrides in Raycast Extension Preferences.
- **5 Raycast Commands**:
  - **Ask Unbrowse** (`ask-unbrowse`) — Ask any natural-language goal (`POST /v1/do`), pull selected text or clipboard URL, view formatted Markdown + raw JSON, and copy with one shortcut.
  - **Search Unbrowse Routes** (`search-routes`) — Fuzzy search local & network routes (`GET /v1/routes`), filter by scope/write status, inspect schemas, and replay with dynamically generated input forms (secret masking + destructive confirmation on write routes).
  - **Walk & Learn Site** (`walk-site`) — Walk any URL (`POST /v1/walk`) to discover and learn its API routes.
  - **Manage Site Sessions** (`manage-sessions`) — List, import (`POST /owner/import_session`), re-import, or forget (`POST /owner/forget_session`) signed-in browser sessions.
  - **Unbrowse Node Status** (`node-status`) — Optional macOS menu bar indicator showing live node connectivity, learned route count, and 1-click launchers.
- **5 Raycast AI Tools (`@unbrowse`)**:
  - `unbrowse-do`, `unbrowse-search`, `unbrowse-call` (with native `Tool.Confirmation` on write routes), `unbrowse-walk`, and `unbrowse-sessions`.

## Install & Run Locally in Raycast

1. Make sure your local Unbrowse node is running (`unbrowse start` or open `Unbrowse.app`).
2. Install dependencies and load the extension into Raycast:

```sh
cd integrations/raycast
npm install
npm run dev
```

Raycast automatically imports the extension in development mode. To create a production build:

```sh
npm run build
```

## Install into Nanolight (macOS)

If you use [Nanolight](https://nanolight.dev) (which loads Raycast extensions from `~/Library/Application Support/Nanolight/extensions/`), bundle and install Unbrowse directly with one command:

```sh
cd integrations/raycast
npm install
npm run install:nanolight
```

Then restart Nanolight (or reload extensions) — **Ask Unbrowse**, **Search Unbrowse Routes**, **Walk & Learn Site**, **Manage Site Sessions**, and **Unbrowse Node Status** appear immediately.

## Testing

Zero-dependency Node 22+ unit tests (Keccak-256 + HMAC Rust vector parity, `~/.unbrowse` auto-discovery, `+` query encoding, `still_working` ask collection, write-route detection, session import/forget, redirect & tampered-reply refusal):

```sh
npm test
```

## Security

- Raw tokens never cross the wire — every call is authenticated with `x-unbrowse-key` (Keccak-256), `x-unbrowse-time`, `x-unbrowse-nonce`, and `x-unbrowse-signature` (HMAC-SHA256).
- Every response signature (`x-unbrowse-reply`) is verified before parsing, and HTTP redirects from the node are refused.
- Write routes prompt native Raycast confirmation dialogs both in the **Search Routes** UI and in Raycast AI (`unbrowse-call`).
