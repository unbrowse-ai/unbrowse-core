#!/bin/sh
# Draws every Unbrowse icon from the U-magnet (icon.svg, the brand's favicon.svg from unbrowse-landing) with
# render.swift: the macOS app icon (AppIcon.icns, icon.png), and the web window's favicon set (app/ui/public).
# Needs only Swift and the system's iconutil. Run it again whenever the mark changes.
set -e
here=$(cd "$(dirname "$0")" && pwd)
public="$here/../ui/public"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
swiftc -O "$here/render.swift" -o "$work/render"
r="$work/render"

# macOS: Apple's icon grid (an 824-pixel tile in a 1024 canvas), every size the Dock and Finder ask for.
set="$work/AppIcon.iconset"
mkdir "$set"
for s in 16 32 128 256 512; do
    "$r" macos "$s" "$set/icon_${s}x${s}.png"
    "$r" macos "$((s * 2))" "$set/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$set" -o "$here/AppIcon.icns"
"$r" macos 1024 "$here/icon.png"

# The web window: the SVG for browsers that take one, an .ico of 16, 32 and 48 for those that don't, and a square
# for a phone's home screen (which rounds its own corners).
cp "$here/icon.svg" "$public/favicon.svg"
for s in 16 32 48; do "$r" tile "$s" "$work/ico-$s.png"; done
python3 - "$public/favicon.ico" "$work/ico-16.png" "$work/ico-32.png" "$work/ico-48.png" <<'PY'
import struct, sys
out, pngs = sys.argv[1], sys.argv[2:]
data = [open(p, "rb").read() for p in pngs]
sizes = [16, 32, 48]
head = struct.pack("<HHH", 0, 1, len(data))
offset = 6 + 16 * len(data)
entries = b""
for s, d in zip(sizes, data):
    entries += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(d), offset)
    offset += len(d)
open(out, "wb").write(head + entries + b"".join(data))
PY
"$r" square 180 "$public/apple-touch-icon.png"
echo "icons drawn: $here/AppIcon.icns, $here/icon.png, $public/favicon.{svg,ico}, $public/apple-touch-icon.png"
