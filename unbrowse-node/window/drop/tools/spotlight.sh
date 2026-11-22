#!/bin/sh
# Live gate for Drop as the node's spotlight: the real window starts Drop, Ctrl+Space opens it over the app the owner
# was in, and every way of dismissing it leaves key focus where it belongs.
#
#   drop/tools/spotlight.sh [OUT_DIR]     (after `zig build`; default OUT_DIR: a temp dir; DROP_BIN=dir tests another build)
#
# A virtual X display (Xvfb :79) with KWin (kwin_x11, private D-Bus) managing it, a stand-in app with a text field
# (tools/prev_app.py), and `unbrowse-window` run as an owner with a fresh home, no node and no keyring: it starts
# `unbrowse-drop` beside itself. Keys and clicks are real X input (xdotool). Checks:
#   1  the window started one Drop, it grabbed Ctrl+Space and warmed up
#   2  Ctrl+Space from the app opens Drop with the keys; Esc closes it and the app has the keys again
#   3  Ctrl+Space twice: open, close, the app has the keys again
#   4  a click into the app while Drop is open closes Drop, and the app keeps the keys
#   5  opening the window a second time starts no second Drop; `unbrowse-drop` run again exits at once
#   6  the drop-in and dismiss timings in Drop's trace are inside ux-spec §4 (tools/check_trace.py)
#   7  Drop's log has no error, critical or panic line
#   8  KWin is told to draw no closing animation over Drop's own dismiss (_KDE_NET_WM_SKIP_CLOSE_ANIMATION = 1)
# Prints SPOTLIGHT_LIVE_OK when all pass, else SPOTLIGHT_LIVE_FAIL and the failed checks. Needs Xvfb, kwin_x11,
# dbus-run-session, xdotool, python3-gi (GTK 3). Runs at CPU weight 10000 (a loaded box drops frames otherwise).
set -u
HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN=$(cd "${DROP_BIN:-$HERE/../zig-out/bin}" && pwd)
OUT=${1:-$(mktemp -d)}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
D=:79
U=drop-spot-$$
RUN=$(mktemp -d)
OWNER=$(mktemp -d)
TRACE=$OUT/spotlight.jsonl
# The window opens links (sign-in, terms) through the desktop: here they are only written down, so nothing starts a
# browser (on SteamOS, Steam) that would take the keys mid-check.
FAKE=$RUN/bin
mkdir -p "$FAKE"
for p in xdg-open gio kde-open kde-open5 kioclient5 x-www-browser sensible-browser steam; do
  printf '#!/bin/sh\necho "$0 $*" >> "%s/opened.txt"\n' "$OUT" > "$FAKE/$p"; chmod +x "$FAKE/$p"
done
fails=""
fail() { fails="$fails $1"; echo "FAIL $1: $2"; }
pass() { echo "PASS $1: $2"; }
cleanup() { systemctl --user stop $U-w $U-w2 $U-a $U-k $U-x 2>/dev/null; rm -rf "$RUN" "$OWNER"; }
trap cleanup EXIT
rm -f "$TRACE" "$OUT/opened.txt"

systemd-run --user -q -G --unit=$U-x -p CPUWeight=10000 "$(command -v Xvfb)" $D -screen 0 1280x800x24 +extension GLX -nolisten tcp
sleep 2
systemd-run --user -q -G --unit=$U-k -p CPUWeight=10000 -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= dbus-run-session -- kwin_x11
sleep 5
# The window as a new owner would run it: its own home, no node to find (PATH without one), no Wayland.
systemd-run --user -q -G --unit=$U-w -p CPUWeight=10000 -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= \
  -E HOME="$OWNER" -E PATH="$FAKE:/usr/bin:/bin" -E BROWSER="$FAKE/xdg-open" -E UNB_DROP_TRACE="$TRACE" -E DBUS_SESSION_BUS_ADDRESS=disabled: \
  "$BIN/unbrowse-window"
LOG=$OWNER/.unbrowse/drop.log
# Drop warm, and the window drawn (a window that maps late takes the keys from whatever had them).
i=0; while [ $i -lt 60 ] && ! { grep -q '"warm":"done"' "$TRACE" 2>/dev/null && DISPLAY=$D xdotool search --onlyvisible --name '^Unbrowse$' >/dev/null 2>&1; }; do sleep 0.5; i=$((i+1)); done
sleep 2
cgroup_drops() { # Drop processes inside a unit
  cg=$(systemctl --user show "$1" -p ControlGroup --value 2>/dev/null)
  n=0; for p in $(cat "/sys/fs/cgroup$cg/cgroup.procs" 2>/dev/null); do [ "$(cat /proc/$p/comm 2>/dev/null)" = unbrowse-drop ] && n=$((n+1)); done; echo $n
}
n=$(cgroup_drops $U-w.service)
if [ "$n" = 1 ] && grep -q "Ctrl+Space opens Drop" "$LOG" 2>/dev/null && grep -q '"warm":"done"' "$TRACE" 2>/dev/null; then
  pass 1 "the window started 1 Drop; it holds Ctrl+Space and is warm"
else fail 1 "drops=$n; log: $(tr '\n' ' ' < "$LOG" 2>/dev/null | cut -c1-300)"; fi

systemd-run --user -q -G --unit=$U-a -E DISPLAY=$D -E GDK_BACKEND=x11 /usr/bin/python3 -I "$HERE/tools/prev_app.py"
sleep 2
APP=$(DISPLAY=$D xdotool search --name '^previous-app$' | head -1)
active() { DISPLAY=$D xdotool getactivewindow 2>/dev/null; }
name() { DISPLAY=$D xdotool getwindowname "$1" 2>/dev/null; }
focus_app() { DISPLAY=$D xdotool windowactivate --sync "$APP" 2>/dev/null; sleep 0.5; }
key() { DISPLAY=$D xdotool key "$1"; }
DROPW=$(DISPLAY=$D xdotool search --name '^Drop$' | head -1)

focus_app
[ "$(active)" = "$APP" ] || fail 2 "the stand-in app never had focus (active $(active), app $APP)"
key ctrl+space; sleep 0.8
a=$(active)
if [ "$a" = "$DROPW" ]; then
  key Escape; sleep 0.8
  if [ "$(active)" = "$APP" ]; then pass 2 "Ctrl+Space opened Drop with the keys; Esc gave them back to the app"
  else fail 2 "after Esc the active window is $(active) ($(name $(active))), not the app $APP"; fi
else fail 2 "after Ctrl+Space the active window is $a ($(name $a)), not Drop $DROPW"; fi

focus_app
key ctrl+space; sleep 0.8
a=$(active)
key ctrl+space; sleep 0.8
if [ "$a" = "$DROPW" ] && [ "$(active)" = "$APP" ]; then pass 3 "Ctrl+Space opened and closed Drop; the app has the keys"
else fail 3 "open: active $a (Drop $DROPW); closed: active $(active) '$(name $(active))' (app $APP)"; fi

focus_app
key ctrl+space; sleep 0.8
a=$(active)
DISPLAY=$D xdotool mousemove 640 700 click 1; sleep 0.8
hidden=$(tail -n 400 "$TRACE" | grep -c '"focus":"left"')
if [ "$a" = "$DROPW" ] && [ "$(active)" = "$APP" ] && [ "$hidden" -ge 1 ]; then pass 4 "a click into the app closed Drop; the app kept the keys"
else fail 4 "open: active $a; after the click: active $(active), focus-left marks $hidden"; fi

# The usual open: after Drop sat hidden a while.
focus_app; sleep 5
key ctrl+space; sleep 0.8
a=$(active)
key Escape; sleep 0.8
if [ "$a" = "$DROPW" ] && [ "$(active)" = "$APP" ]; then pass 4b "after 5 s hidden: Ctrl+Space opened Drop, Esc gave the keys back"
else fail 4b "open: active $a (Drop $DROPW); after Esc: active $(active) (app $APP)"; fi

systemd-run --user -q -G --unit=$U-w2 -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= \
  -E HOME="$OWNER" -E PATH="$FAKE:/usr/bin:/bin" -E BROWSER="$FAKE/xdg-open" -E DBUS_SESSION_BUS_ADDRESS=disabled: "$BIN/unbrowse-window"
sleep 4
again=$(DISPLAY=$D XDG_RUNTIME_DIR="$RUN" timeout 10 "$BIN/unbrowse-drop" 2>&1; echo "exit $?")
n1=$(cgroup_drops $U-w.service); n2=$(cgroup_drops $U-w2.service)
if [ "$n1" = 1 ] && [ "$n2" = 0 ] && echo "$again" | grep -q "already running" && echo "$again" | grep -q "exit 0"; then
  pass 5 "a second window started no second Drop; unbrowse-drop again exits ($(echo "$again" | tr '\n' ' '))"
else fail 5 "drops: first window $n1, second $n2; unbrowse-drop again: $(echo "$again" | tr '\n' ' ')"; fi

if python3 -I "$HERE/tools/check_trace.py" "$TRACE" > "$OUT/check.txt" 2>&1; then pass 6 "timings inside §4: $(grep -c PASS "$OUT/check.txt") measures ($OUT/check.txt)"
else fail 6 "$(grep -v '^PASS' "$OUT/check.txt" | head -5 | tr '\n' ' ')"; fi

cp "$LOG" "$OUT/drop.log" 2>/dev/null
bad=$(grep -iE 'error|critical|panic|segfault' "$LOG" 2>/dev/null | head -5)
if [ -z "$bad" ]; then pass 7 "Drop's log has no error line ($(wc -l < "$LOG") lines)"
else fail 7 "$bad"; fi

skip=$(DISPLAY=$D xprop -id "$DROPW" _KDE_NET_WM_SKIP_CLOSE_ANIMATION 2>&1)
if echo "$skip" | grep -q "= 1$"; then pass 8 "KWin skips its close animation on Drop"
else fail 8 "$skip"; fi

[ -n "$fails" ] && for w in $(DISPLAY=$D xdotool search --name . 2>/dev/null); do echo "window $w: '$(name $w)'"; done
if [ -z "$fails" ]; then echo SPOTLIGHT_LIVE_OK; else echo "SPOTLIGHT_LIVE_FAIL:$fails"; exit 1; fi
