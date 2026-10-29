#!/bin/sh
# Packs the macOS release from the release builds: Unbrowse.app with the node, `unb` and the browser in Contents/MacOS
# beside the window (each one looks for the next beside itself), and the same three programs as a tarball, for a
# machine that runs the node without the window.
#
#   usage: package-macos.sh <version> <out-dir>
#
# Builds first: `cargo build --release` in unbrowse-node and unbrowse-browser/cli, `bun run build` in
# unbrowse-node/app/ui, and `zig build app -Dversion=<version>` in unbrowse-node/window.
set -eu

version=$1
out=$2
arch=$(uname -m)
[ "$arch" = x86_64 ] && arch=x64
root=$(git rev-parse --show-toplevel)
programs="$root/unbrowse-node/target/release/unbrowse-node $root/unbrowse-node/target/release/unb $root/unbrowse-browser/cli/target/release/agent-browser"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app=$stage/Unbrowse.app
ditto "$root/unbrowse-node/window/zig-out/Unbrowse.app" "$app"
for p in $programs; do install -m 0755 "$p" "$app/Contents/MacOS/"; done

# Ad-hoc signatures: each program, then the bundle that seals them and its Resources. A Developer ID goes here when
# there is one; until then a downloaded copy needs its quarantine cleared before macOS opens it.
for p in "$app"/Contents/MacOS/*; do codesign --force --sign - "$p"; done
codesign --force --sign - "$app"
codesign --verify --strict "$app"

mkdir -p "$out"
ditto -c -k --keepParent "$app" "$out/Unbrowse-$version-macos-$arch.zip"

cli=$stage/unbrowse-$version-macos-$arch
mkdir "$cli"
for p in unbrowse-node unb agent-browser; do cp -p "$app/Contents/MacOS/$p" "$cli/"; done
tar -czf "$out/unbrowse-$version-macos-$arch.tar.gz" -C "$stage" "$(basename "$cli")"
