#!/bin/sh
# Demo gate: plays `unbrowse-drop --demo` (every state, mocked routes) in a real composited desktop off-screen,
# records it, checks the trace. The spotlight's own gate (window → Drop, hotkey, focus) is tools/spotlight.sh.
#
#   drop/tools/live.sh [OUT_DIR]   (after `zig build`; default: a temp dir) → OUT_DIR/{demo.mp4,demo.jsonl,demo.log,check.txt}
#
# A virtual X display (Xvfb :78, 1280x800) with KWin (kwin_x11 on a private D-Bus) compositing it, a light
# stand-in desktop behind (tools/backdrop.py) so the see-through margin shows, ffmpeg x11grab at 60 fps.
# (kwin_wayland --virtual works for the trace too, but its Xwayland is rootless and x11grab records black.)
# Everything runs at CPU weight 10000: on a loaded box (load 40 on 12 cores, 2026-11-23) a default-weight run
# drops frames for 100-500 ms, which is the box, not Drop. Prints CHECK_TRACE_OK when every §4 measure passes
# and every state S0-S15 was drawn. Needs: zig build done, Xvfb, kwin_x11, dbus-run-session, ffmpeg, python3-gi.
set -eu
HERE=$(cd "$(dirname "$0")/.." && pwd)
OUT=${1:-$(mktemp -d)}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
RUN=${XDG_RUNTIME_DIR:-/tmp}/drop-live
mkdir -p "$RUN"
D=:78
U=drop-live-$$
XVFB=$(command -v Xvfb)
systemd-run --user -q -G --unit=$U-x -p CPUWeight=10000 "$XVFB" $D -screen 0 1280x800x24 +extension GLX -nolisten tcp
trap 'systemctl --user stop $U-b $U-k $U-x 2>/dev/null || true' EXIT
sleep 2
systemd-run --user -q -G --unit=$U-k -p CPUWeight=10000 -E DISPLAY=$D -E XDG_RUNTIME_DIR="$RUN" -E WAYLAND_DISPLAY= dbus-run-session -- kwin_x11
sleep 5
systemd-run --user -q -G --unit=$U-b -E DISPLAY=$D -E GDK_BACKEND=x11 /usr/bin/python3 -I "$HERE/tools/backdrop.py"
sleep 2
rm -f "$OUT/demo.mp4" "$OUT/demo.jsonl"
systemd-run --user -q --scope -p CPUWeight=10000 sh -c "
  DISPLAY=$D ffmpeg -loglevel error -y -f x11grab -framerate 60 -video_size 1280x800 -i $D -t 95 -c:v libx264 -preset veryfast -crf 24 -pix_fmt yuv420p '$OUT/demo.mp4' &
  sleep 1
  DISPLAY=$D XDG_RUNTIME_DIR='$RUN' WAYLAND_DISPLAY= timeout 110 '$HERE/../zig-out/bin/unbrowse-drop' --demo --keep-open --trace='$OUT/demo.jsonl' > '$OUT/demo.log' 2>&1
  echo \"drop exit \$?\" >> '$OUT/demo.log'
  wait"
python3 -I "$HERE/tools/check_trace.py" "$OUT/demo.jsonl" --need-all-states | tee "$OUT/check.txt"
