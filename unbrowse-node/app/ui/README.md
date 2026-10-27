# The node's web window

The Unbrowse node's window in a browser: routes, agents and their approvals, the vault, the wallet and what the
node's browser sees while it learns. It talks to the node only through the SDK's owner client
(`UnbrowseOwner` in [`unbrowse-sdk/typescript`](../../../unbrowse-sdk/typescript)), imported from its source.

```bash
bun install
bun run dev        # or: bun run build && bun run preview
```

Open the **Window** link the server prints (`http://localhost:1420/#key=…`), not the plain address. The node must be
running (the Unbrowse app, or `unbrowse-node`).

## How it reaches the node

The page never holds the owner's token. It sends `/owner/*` to its own server, which passes it on to the node
(`vite.config.ts`):

1. **The window's key.** The server makes a random key when it starts and prints it only in the Window link. The page
   takes it from the link, keeps it for the tab, and sends it on every request. Without it the server signs nothing:
   the port is open to every user and process on the machine, the link is not.
2. **This window only.** A request whose host isn't this machine by name, or whose `Origin` or `Sec-Fetch-Site` says
   it came from another page, is refused, key or not.
3. **The owner's token.** The server reads `~/.unbrowse/owner.token` fresh for each request, since the node writes a
   new one every start, and adds it on the way through.

Events arrive over `GET /owner/events` on one connection that comes back by itself when the node restarts; every
screen refetches when it does.

The native window (`unbrowse-node/window`, Zig) talks to the same `/owner` API directly.
