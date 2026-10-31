#!/bin/sh
# Packs each machine's programs for npm (`@unbrowse/darwin-arm64`, `@unbrowse/linux-x64`, `@unbrowse/win32-x64`, …) from
# the release's archives, and writes the release's manifest: its version, the oldest version the network takes
# (unbrowse-node/MIN_VERSION), and each machine's package with the sha512 of its tarball, as npm will keep it. The
# release signs the manifest next (sign-manifest.mjs) and pack-sdks.sh puts it in `unbrowse`, where nodes read it to
# update (unbrowse-node/app/src/update.rs). Nothing from a package registry runs here: only npm pack and Python's own
# library.
#
#   usage: pack-platforms.sh <version> <programs-dir> <out-dir>
#
# <programs-dir> holds the release's archives: Unbrowse-<version>-macos-<arch>.zip, unbrowse-<version>-linux-<arch>.tar.gz
# and unbrowse-<version>-windows-x64.zip. A machine whose archive isn't there is left out.
set -eu

version=$1
programs=$(cd "$2" && pwd)
mkdir -p "$3"
out=$(cd "$3" && pwd)
root=$(git rev-parse --show-toplevel)

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

# platform  archive  npm os/cpu
machines="darwin-arm64 Unbrowse-$version-macos-arm64.zip darwin arm64
darwin-x64 Unbrowse-$version-macos-x64.zip darwin x64
linux-x64 unbrowse-$version-linux-x64.tar.gz linux x64
linux-arm64 unbrowse-$version-linux-arm64.tar.gz linux arm64
win32-x64 unbrowse-$version-windows-x64.zip win32 x64"

echo "$machines" | while read -r platform archive os cpu; do
  [ -f "$programs/$archive" ] || { echo "no $archive: $platform is left out"; continue; }
  dir=$stage/$platform
  mkdir -p "$dir/unpacked" "$dir/npm"
  case $archive in
    *.zip) unzip -q "$programs/$archive" -d "$dir/unpacked" ;;
    *) tar -xzf "$programs/$archive" -C "$dir/unpacked" ;;
  esac
  if [ "$os" = darwin ]; then
    what=Unbrowse.app
    mv "$dir/unpacked/Unbrowse.app" "$dir/npm/Unbrowse.app"
    for p in unbrowse-window unbrowse-node unb agent-browser; do test -x "$dir/npm/Unbrowse.app/Contents/MacOS/$p"; done
    about="Unbrowse.app for $os-$cpu: the window, the node, unb and the node's browser."
  else
    what=bin
    mv "$dir/unpacked"/unbrowse-* "$dir/npm/bin"
    x=""; [ "$os" = win32 ] && x=.exe
    for p in unbrowse-window unbrowse-node unb agent-browser; do test -f "$dir/npm/bin/$p$x"; done
    about="The Unbrowse window, the node, unb and the node's browser for $os-$cpu."
  fi
  libc=""; [ "$os" = linux ] && libc='
  "libc": ["glibc"],'
  # npm's trusted publishing takes a package only when its repository is the one the workflow runs in.
  repository=""; [ -n "${GITHUB_REPOSITORY:-}" ] && repository="
  \"repository\": { \"type\": \"git\", \"url\": \"git+${GITHUB_SERVER_URL:-https://github.com}/$GITHUB_REPOSITORY.git\" },"
  cp "$root/LICENSE" "$dir/npm/"
  cat > "$dir/npm/package.json" <<EOF
{
  "name": "@unbrowse/$platform",
  "version": "$version",
  "description": "$about Installed by the unbrowse package.",
  "license": "Apache-2.0",$repository
  "os": ["$os"],
  "cpu": ["$cpu"],$libc
  "files": ["$what", "LICENSE"]
}
EOF
  (cd "$dir/npm" && npm pack --pack-destination "$out" >/dev/null)
done
ls "$out"/unbrowse-*-"$version".tgz >/dev/null 2>&1 || { echo "pack-platforms.sh: no programs in $programs"; exit 1; }

min=$(tr -d ' \n' < "$root/unbrowse-node/MIN_VERSION")
python3 -I - "$version" "$min" "$out" <<'PY'
import base64, glob, hashlib, json, os, re, sys
version, min_version, out = sys.argv[1:]
platforms = {}
for path in sorted(glob.glob(os.path.join(out, f"unbrowse-*-{version}.tgz"))):
    platform = re.fullmatch(rf"unbrowse-(.+)-{re.escape(version)}\.tgz", os.path.basename(path)).group(1)
    digest = hashlib.sha512(open(path, "rb").read()).digest()
    platforms[platform] = {"name": f"@unbrowse/{platform}", "integrity": "sha512-" + base64.b64encode(digest).decode()}
with open(os.path.join(out, "manifest.json"), "w") as f:
    json.dump({"version": version, "min_version": min_version, "platforms": platforms}, f, indent=2, sort_keys=True)
    f.write("\n")
PY
ls -1 "$out"
