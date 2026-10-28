# The node's web window

The Unbrowse node's window as a web page: routes, agents and their approvals, the vault, the wallet and what the
node's browser sees while it learns. It talks to the node only through the SDK's owner client
(`UnbrowseOwner` in [`unbrowse-sdk/typescript`](../../../unbrowse-sdk/typescript)), imported from its source.

It runs two ways, from the same build.

**In the Unbrowse app** (nanoui's webview, `unbrowse-node/window`):

```bash
bun run build                                   # app/ui/dist, which the app reads at start
cd ../../window && zig build run -- --web       # or: zig-out/bin/unbrowse-window --web
zig build run -- --web=http://localhost:1420    # from the dev server instead, with reloads (bun run dev first)
zig build app && open zig-out/Unbrowse.app --args --web   # the app with its icon, for the Dock and Finder
```

The icons (the app's, and this page's favicon set in `public/`) are drawn from the U-magnet by
`app/icons/make.sh`; run it again if the mark changes.

**In a browser:**

```bash
bun install
bun run dev        # or: bun run build && bun run preview
```

Open the **Window** link the server prints (`http://localhost:1420/#key=…`), not the plain address. The node must be
running (the Unbrowse app, or `unbrowse-node`); the app starts it if it isn't.

## How it reaches the node

The page never holds the owner's token. `src/core.ts` gives the SDK one of two lines for `/owner/*`:

**In the app**, over nanoui's bridge (`window.nanoui`). A request goes to the app as `Owner.request` and its answer
comes back as an `owner_reply` event; the node's events come back as `owner_event`, written into the stream the SDK
reads. The app sends each request on with the owner's token, as its native screens do, on a thread of its own so a
long command never holds the window (`unbrowse-node/window/src/web.zig`). It sends nothing outside `/owner/`.

**In a browser**, to its own server, which passes it on to the node (`vite.config.ts`):

1. **The window's key.** The server makes a random key when it starts and prints it only in the Window link. The page
   takes it from the link, keeps it for the tab, and sends it on every request. Without it the server signs nothing:
   the port is open to every user and process on the machine, the link is not.
2. **This window only.** A request whose host isn't this machine by name, or whose `Origin` or `Sec-Fetch-Site` says
   it came from another page, is refused, key or not.
3. **The owner's token.** The server reads `~/.unbrowse/owner.token` fresh for each request, since the node writes a
   new one every start, and adds it on the way through.

Events arrive over `GET /owner/events` on one connection that comes back by itself when the node restarts; every
screen refetches when it does.

Without `--web`, the app shows its native screens, which talk to the same `/owner` API directly.

## Licence

[Apache-2.0](../../../LICENSE).
