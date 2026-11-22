# drop — Drop, the node's spotlight

**Owns:** `unbrowse-drop`, a panel that drops from the top of the screen on Ctrl+Space from any app, runs the
owner's routes and hands key focus back when it goes. The node window starts it (`../src/spotlight.zig`); it runs on,
hidden and warm, after the window closes. Spec: ux-spec (hub programme 3f81a9, `ux-spec.md` §1–§10, owner-approved
2026-11-23). Linux (X11, or Xwayland) for now; Mac and Windows have no Drop yet. Routes are still mocked (`mock.zig`).

**Verify:** from `unbrowse-node/window`, Zig 0.17:

```bash
zig build test-drop            # Drop's 47 tests (in `zig build test` too): timeline, machine, view rule, focus rules, hotkey, panel under ui.Tester
zig build && drop/tools/spotlight.sh   # live: window → Drop, Ctrl+Space, Esc, click-away, focus back → SPOTLIGHT_LIVE_OK
drop/tools/live.sh             # live: every state on a script, recorded, §4 timings → CHECK_TRACE_OK
```

`DROP_BIN=<dir>` runs `spotlight.sh` against another build (a release build: `zig build -Doptimize=ReleaseSafe
-Dcpu=baseline -p <prefix>`). Both live gates start their own Xvfb + kwin_x11 as systemd user units and stop them.
They never touch the owner's desktop.

## Files

| File | Holds |
|---|---|
| `src/spec.zig` | Every ux-spec number and tolerance (sizes, colours, ms). Change it here and everything follows. |
| `src/motion.zig` | Pure: easing, `dropIn`, `dismiss`, row cascade, height, fade, thread. |
| `src/machine.zig` | Pure state machine. `Drop.event(ev, now)`, `tick`, `geom`, `code()` (S0–S15), `takeEffects()` (show, hide, notify, open_url, open_window, copy), `nextDue()`. |
| `src/mock.zig` | Mocked routes and `CallResult`s, one per outcome. **Step 5 replaces this with the node's routes.** |
| `src/views.zig` | §6 rule, pure: `pick(data, fields)` → view, `format`, `fieldsOf(CallResult)`, `fitting`. Step 5 reuses it. |
| `src/panel.zig` | nanoui view: keys → events, the shape, input row, per-state body, result views, thread. `Panel.hook` gets a `Frame` per drawn frame. |
| `src/focus.zig` | Pure: `ownerLeft` (is a focus out really the owner leaving?) and `giveBackTo` (who gets the keys back on dismiss). |
| `src/linux.zig` | GTK 3/GDK/Xlib via dlsym. Covers the RGBA keep-above frameless window, the pointer's monitor, the input region, timers, `ghost` (warm-up). Also `Hotkey` (Ctrl+Space, a passive key grab on the root window), `activeWindow`/`activate` (`_NET_ACTIVE_WINDOW`) and `skipCloseAnimation`. |
| `src/main.zig` | The host. Covers single instance, warm-up, effects, the focus hand-back, the control pipe `$XDG_RUNTIME_DIR/unbrowse-drop.ctl` (`unbrowse-drop toggle\|result\|quit`), `--trace`/`UNB_DROP_TRACE`, and flags `--open --demo --notch --reduced-motion --empty-node --node-down --notify --keep-open`. |
| `src/demo.zig` | `--demo`: an ~88 s script through every state, sent as events. |
| `tools/patch_nanoui.zig` | Build step: copies nanoui's `src` and patches its clear so a see-through background stays see-through. Only Drop builds against the copy; the window keeps nanoui as fetched. A nanoui update that moves either line fails the build. |
| `tools/spotlight.sh` | Live gate for the spotlight: 9 checks (below). |
| `tools/live.sh`, `tools/backdrop.py` | Demo gate: records `--demo` and checks the trace. |
| `tools/check_trace.py` | Checks a trace against §4 with the tolerances read from `src/spec.zig`. Prints `CHECK_TRACE_OK`; `--need-all-states` is optional. |
| `tools/prev_app.py` | `spotlight.sh`'s stand-in for the app the owner was typing in. |

## How it runs

- **Start.** The window runs `unbrowse-drop` from beside itself on Linux (`spotlight.start`), detached, logging to
  `~/.unbrowse/drop.log`. A Drop that finds the control pipe answered exits at once ("already running"), so one runs
  per session however often the window opens. `UNB_NO_DROP=1` keeps it off. The tarball and the .deb ship it
  beside the window (`.github/scripts/package-programs.sh`, `package-linux-deb.sh`; the .deb recommends `libgtk-3-0`).
- **Own process.** Drop uses GTK 3 on X11 (`NANOUI_GTK=3`, `GDK_BACKEND=x11`): it's the only Linux toolkit path that
  lets a window place itself at the top of the screen and stay above others. The window runs GTK 4, and one
  process can't load both.
- **Hotkey.** Ctrl+Space is grabbed on the root window, with Caps Lock and Num Lock either way. Held keys don't
  repeat-toggle. If another app holds it, or there is no X11, the log says so and the owner binds
  `unbrowse-drop toggle` in the desktop's shortcut settings (§10 Q2).
- **Focus.** On open Drop records `_NET_ACTIVE_WINDOW` and presents itself with the key press's timestamp.
  - Dismissed by Esc, the hotkey or a finished run: Drop asks the window manager (as a pager, source 2) to activate
    that app again, if the app still exists.
  - Dismissed by a click into another app: that app keeps the keys.
  - A focus out counts as the owner leaving only after 40 ms with no hotkey press in between, and only if Drop isn't
    active again. The hotkey's own key grab sends a focus out just before the key.
  - Trace marks: `{"focus":"0x…"}` (handed back), `"left"` (stayed where the owner clicked), `"gone"` (the app had
    closed).
- **Warm-up.** One drop-in is drawn at start at opacity 1/255, without focus, then hidden. At opacity 0 KWin skips the
  window, and the first real open then waited ~80 ms on KWin.

## `spotlight.sh` checks

- **1** The window started 1 Drop, which grabbed Ctrl+Space and warmed up.
- **2** Ctrl+Space opens Drop with the keys; Esc gives them back to the app.
- **3** Ctrl+Space twice: open, then close, and the app has the keys again.
- **4** A click into the app closes Drop, and the app keeps the keys.
- **4b** After 5 s hidden, the same open and Esc work.
- **5** A second window starts no second Drop; `unbrowse-drop` run again exits 0.
- **6** §4 timings (`check_trace.py`).
- **7** Drop's log has no error line.
- **8** `_KDE_NET_WM_SKIP_CLOSE_ANIMATION = 1` on Drop's window.

The window under test runs with a fresh home and no node. Its URL openers (xdg-open, steam, …) are stubs that write
to `OUT/opened.txt`: SteamOS's GTK input-method module runs `steam -if-running steam://open/keyboard` on every focus.

## Trace format

One JSON line per drawn frame: `t` (panel clock, ms), `s` (state 0–15), `w`, `h`, `ink`, `content`, `caret`, `visible`,
`thread`, `thread_alpha`, `row0_dy`, `row0_alpha`, `rows`, `fade`. Marks: `{"t","ev":"<machine.Event>"}` for every
event sent through `Host.send` (the hotkey, focus_lost, demo keys), `{"t","say":…}` (demo), `{"t","warm":"start"|"done"}`,
`{"t","focus":…}`. Frames are when the view ran, not when the compositor showed them.

## Open

- Step 5: replace `mock.zig` with the node's routes (owner `call_route`, agent key for search and goal mode, §10 Q9).
  Wire the `open_window` effect (now a log line) to the window. The node's wire has `fields.returned: [path]` +
  `fields.more: [AnswerField]`, while the spec and `views.fieldsOf` expect `{path,kind,example}`.
- Mac (NSPanel via `TitleBar.popover`, ⌥Space, menu-bar icon) and Windows: no Drop yet; `spotlight.program` returns
  none there.
- Wayland without Xwayland focus: the grab only sees keys while an X11 window has focus. The owner binds
  `unbrowse-drop toggle` instead. Not checked on a live Plasma Wayland session.
- On the owner's live desktop (:0), KWin's open effects were not watched (only the close-animation property is set and
  checked on :79).
- Load: a debug build at load ~30 (llvmpipe, Xvfb) showed one 48–84 ms frame on the first open with the node window
  running. The release build at load ~7: 18–29 ms over 4 runs; a debug build at load 6: 37.7 ms. The release build
  was not run at load 30.
- Upstream the clear patch to nanoui (a public PR to justrach/nanoui: Lewis's call).
