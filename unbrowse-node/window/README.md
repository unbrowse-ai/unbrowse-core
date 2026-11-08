# Unbrowse window

The node's native window, in Zig on [nanoui](https://github.com/justrach/nanoui). It talks to the node on 127.0.0.1
with the owner's token, starts the node if nothing answers, and leaves it running when it closes: agents keep working
without the window.

Screens (`src/screens/`), each file named as its web window component: first run (the terms and keeping the node off
the network, before all else), the overview (`overview.zig`, the sidebar's Node), the live walk, the browser (a site's
page to click and type on when it needs the owner, `browser.zig`), routes, money (`money.zig`: balance, agent keys,
earnings, price), the vault (logins, card limits), access (agent keys), activity, the leaderboard (`leaderboard.zig`)
and settings (the per-fetch maximum and the backup key among them). The parts a screen draws sit beside it: the
overview's `city.zig` and `eye.zig`, the Live screen's `lanes.zig`, `kept.zig` and `fanout.zig`, and `links.zig`, the
dialog an `unbrowse://` link opens.

## Build and run

Zig 0.17. The native window builds and runs on macOS, Linux (GTK 4) and Windows; the web window (`--web`) is the Mac's.

```bash
zig build run                                  # the native screens
zig build run -- --web                         # the web window (../app/ui/dist) in a webview
zig build run -- --web=http://localhost:1420   # the web window from its dev server, with reloads
zig build test
zig build app                                  # zig-out/Unbrowse.app: the window with its icon, for the Dock and Finder (-Dversion=1.2.3 stamps it)
```

`--web` needs the web window built first: `cd ../app/ui && bun install && bun run build`; without it the window shows
the native screens. The page reaches the node over nanoui's bridge and the window adds the owner's token, so the page never
holds it (`src/web.zig`; [app/ui/README.md](../app/ui/README.md) has the details).

`Unbrowse.app` carries the web window's build inside it (build that first), since an app Finder or `open` starts runs
from `/`. Its icon, and the Dock icon the window sets when run bare, are drawn from the U-magnet by
`../app/icons/make.sh`.

## Licence

[Apache-2.0](../../LICENSE).
