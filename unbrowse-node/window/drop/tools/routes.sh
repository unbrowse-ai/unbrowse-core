#!/bin/sh
# Live gate for Drop on a node's own routes: the real panel, real keys, a real node. Ctrl+Space, type a query, Enter:
# the route runs on the node and its result is drawn in the view the §6 rule picks; a route whose result no view fits
# is drawn as plain text.
#
#   drop/tools/routes.sh NODE_HOME [OUT_DIR]   (after `zig build`; DROP_BIN=dir tests another build)
#
# NODE_HOME is the HOME of a running node to test against: never the owner's own (`$HOME`). It must keep the routes
# the queries find: Q1 (default "service status": githubstatus incidents, a timeline) and Q2 (default "top story
# ids": HN's top ids, a list of numbers, so plain text). Drop runs alone on a virtual X display (Xvfb :77, KWin
# managing it) beside a stand-in app (tools/prev_app.py), with its own runtime dir, so it never meets the owner's Drop.
# Checks:
#   1  Drop starts, grabs Ctrl+Space, warms up, and its open reads the node's routes (S2 rows from the node)
#   2  Q1 + Enter: the route runs and Drop draws S9 in a view of the rule (not plain, not empty)
#   3  Q2 + Enter: the route runs and Drop draws S9 as plain text
#   4  Esc gives the keys back to the app
#   5  the drop-in and dismiss timings are inside ux-spec §4 (tools/check_trace.py)
#   6  Drop's log has no error, critical or panic line
# Prints ROUTES_LIVE_OK when all pass, else ROUTES_LIVE_FAIL and the failed checks. Needs Xvfb, kwin_x11,
# dbus-run-session, xdotool, python3-gi (GTK 3).
set -u
HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN=$(cd "${DROP_BIN:-$HERE/../zig-out/bin}" && pwd)
NODE_HOME=${1:?usage: routes.sh NODE_HOME [OUT_DIR]}
NODE_HOME=$(cd "$NODE_HOME" && pwd)
[ "$NODE_HOME" = "$(cd "$HOME" && pwd)" ] && { echo "ROUTES_LIVE_FAIL: NODE_HOME is the owner's own home; use a test node"; exit 2; }
OUT=${2:-$(mktemp -d)}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
Q1=${Q1:-service status}
Q2=${Q2:-top story ids}
D=:77
U=drop-routes-$$
RUN=$(mktemp -d)
TRACE=$OUT/routes.jsonl
LOG=$OUT/drop.log
FAKE=$RUN/bin
mkdir -p "$FAKE"
for p in xdg-open gio kde-open kde-open5 kioclient5 x-www-browser sensible-browser steam; do
  printf '#!/bin/sh\necho "$0 $*" >> "%s/opened.txt"\n' "$OUT" > "$FAKE/$p"; chmod +x "$FAKE/$p"
done
fails=""
fail() { fails="$fails $1"; echo "FAIL $1: $2"; }
pass() { echo "PASS $1: $2"; }
cleanup() { systemctl --user stop $U-d $U-a $U-k $U-x 2>/dev/null; rm -rf "$RUN"; }
trap cleanup EXIT
rm -f "$TRACE" "$LOG" "$OUT/opened.txt"

systemd-run --user -q -G --unit=$U-x -p CPUWeight=10000 "$(command -v Xvfb)" $D -screen 0 1280x800x24 +extension GLX -nolisten tcp
sleep 2
systemd-run --user -q -G --unit=$U-k -p CPUWeight=10000 -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= dbus-run-session -- kwin_x11
sleep 5
systemd-run --user -q -G --unit=$U-d -p CPUWeight=10000 -p StandardOutput=file:"$LOG" -p StandardError=file:"$LOG" \
  -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= -E HOME="$NODE_HOME" -E PATH="$FAKE:/usr/bin:/bin" \
  -E BROWSER="$FAKE/xdg-open" -E DBUS_SESSION_BUS_ADDRESS=disabled: -E UNB_DROP_TRACE="$TRACE" "$BIN/unbrowse-drop"
i=0; while [ $i -lt 60 ] && ! grep -q '"warm":"done"' "$TRACE" 2>/dev/null; do sleep 0.5; i=$((i+1)); done
systemd-run --user -q -G --unit=$U-a -E DISPLAY=$D -E GDK_BACKEND=x11 /usr/bin/python3 -I "$HERE/tools/prev_app.py"
sleep 2
APP=$(DISPLAY=$D xdotool search --name '^previous-app$' | head -1)
DROPW=$(DISPLAY=$D xdotool search --name '^Drop$' | head -1)
active() { DISPLAY=$D xdotool getactivewindow 2>/dev/null; }
key() { DISPLAY=$D xdotool key "$1"; }
type_() { DISPLAY=$D xdotool type --delay 40 "$1"; }
focus_app() { DISPLAY=$D xdotool windowactivate --sync "$APP" 2>/dev/null; sleep 0.5; }
# The trace's last {"shown":…} mark after line $1, as "state view route".
shown_after() { tail -n +"$1" "$TRACE" | python3 -I -c '
import json, sys
last = ""
for l in sys.stdin:
    r = json.loads(l)
    if "shown" in r: last = "%s %s %s" % (r["shown"], r["view"], r["route"])
print(last)'; }
# Waits up to $2 s for a shown-9 or shown-15 mark after line $1.
wait_result() { n=0; while [ $n -lt $(( $2 * 2 )) ]; do s=$(shown_after "$1"); case "$s" in 9\ *|10\ *|13\ *|15\ *) echo "$s"; return;; esac; sleep 0.5; n=$((n+1)); done; shown_after "$1"; }

focus_app
key ctrl+space; sleep 1.2
rows=$(tail -n 40 "$TRACE" | python3 -I -c '
import json, sys
n = 0
for l in sys.stdin:
    r = json.loads(l)
    if r.get("s") == 2: n = max(n, r["rows"])
print(n)')
if grep -q "Ctrl+Space opens Drop" "$LOG" && [ "$(active)" = "$DROPW" ] && grep -q '"node":"routes"' "$TRACE" && [ "$rows" -ge 1 ]; then
  pass 1 "Drop opened with the keys and the node's routes ($rows rows at S2)"
else fail 1 "active $(active) (Drop $DROPW); rows $rows; log: $(tr '\n' ' ' < "$LOG" | cut -c1-300)"; fi

at=$(wc -l < "$TRACE")
type_ "$Q1"; sleep 1.5; key Return
r1=$(wait_result "$at" 40)
case "$r1" in
  "9 plain "*|"9 empty "*|"") fail 2 "'$Q1': shown '$r1'";;
  "9 "*) pass 2 "'$Q1' ran on the node: S9 in view $(echo "$r1" | cut -d' ' -f2) (route $(echo "$r1" | cut -d' ' -f3))";;
  *) fail 2 "'$Q1': shown '$r1' ($(grep -v '^drop: ' "$LOG" | tail -3 | tr '\n' ' '))";;
esac

# Typing over a result starts a new query (S9 → S3).
at=$(wc -l < "$TRACE")
type_ "$Q2"; sleep 1.5; key Return
r2=$(wait_result "$at" 40)
case "$r2" in
  "9 plain "*) pass 3 "'$Q2' ran on the node: S9 as plain text (route $(echo "$r2" | cut -d' ' -f3))";;
  *) fail 3 "'$Q2': shown '$r2'";;
esac

key Escape; sleep 0.8
if [ "$(active)" = "$APP" ]; then pass 4 "Esc gave the keys back to the app"
else fail 4 "after Esc the active window is $(active), not the app $APP"; fi

if python3 -I "$HERE/tools/check_trace.py" "$TRACE" > "$OUT/check.txt" 2>&1; then pass 5 "timings inside §4: $(grep -c PASS "$OUT/check.txt") measures ($OUT/check.txt)"
else fail 5 "$(grep -v '^PASS' "$OUT/check.txt" | head -5 | tr '\n' ' ')"; fi

bad=$(grep -iE 'error|critical|panic|segfault' "$LOG" 2>/dev/null | head -5)
if [ -z "$bad" ]; then pass 6 "Drop's log has no error line ($(wc -l < "$LOG") lines)"
else fail 6 "$bad"; fi

if [ -z "$fails" ]; then echo ROUTES_LIVE_OK; else echo "ROUTES_LIVE_FAIL:$fails"; exit 1; fi
