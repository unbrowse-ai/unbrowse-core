#!/bin/sh
# Packs a Linux or Windows release from the release builds: the window, the node, `unb` and the browser in one folder
# (each looks for the next beside itself), as `unbrowse-<version>-<os>-<arch>.tar.gz` on Linux and `.zip` on Windows.
# A Mac's release is Unbrowse.app instead (package-macos.sh).
#
#   usage: package-programs.sh <version> <platform> <out-dir>
#
# <platform> is linux-x64, linux-arm64 or win32-x64. Builds first: `cargo build --release` in unbrowse-node and
# unbrowse-browser/cli, and `zig build -Doptimize=ReleaseSafe` in unbrowse-node/window.
set -eu

version=$1
platform=$2
mkdir -p "$3"
out=$(cd "$3" && pwd)
root=$(git rev-parse --show-toplevel)
case $platform in
  linux-*) x="" name="unbrowse-$version-$platform" ;;
  win32-*) x=".exe" name="unbrowse-$version-windows-${platform#win32-}" ;;
  *) echo "package-programs.sh: $platform isn't Linux or Windows" >&2; exit 1 ;;
esac

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
for p in "unbrowse-node/target/release/unbrowse-node" "unbrowse-node/target/release/unb" \
  "unbrowse-browser/cli/target/release/agent-browser" "unbrowse-node/window/zig-out/bin/unbrowse-window"; do
  cp "$root/$p$x" "$stage/$name/"
done
chmod 0755 "$stage/$name"/*

case $platform in
  win32-*) (cd "$stage" && 7z a -tzip -bso0 "$out/$name.zip" "$name") ;;
  *) tar -czf "$out/$name.tar.gz" -C "$stage" "$name" ;;
esac
ls -1 "$out"
