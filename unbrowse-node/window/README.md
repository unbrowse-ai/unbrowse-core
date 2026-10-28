# Unbrowse window

The node's native window, in Zig on [nanoui](https://github.com/justrach/nanoui). It talks to the node on 127.0.0.1
with the owner's token, starts the node if nothing answers, and leaves it running when it closes: agents keep working
without the window.

Screens (`src/screens/`): overview, routes, the live walk, activity, access (agent keys and approvals), the vault and
settings.

## Build and run

Zig 0.17, macOS.

```bash
zig build run                                  # the native screens
zig build run -- --web                         # the web window (../app/ui/dist) in a webview
zig build run -- --web=http://localhost:1420   # the web window from its dev server, with reloads
zig build test
```

`--web` needs the web window built first: `cd ../app/ui && bun install && bun run build`. In that mode the page
reaches the node over nanoui's bridge and the window adds the owner's token, so the page never holds it
(`src/web.zig`; [app/ui/README.md](../app/ui/README.md) has the details).

## Licence

[Apache-2.0](../../LICENSE).
