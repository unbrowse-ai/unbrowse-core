#!/bin/sh
# Packs `unbrowse` for npm and PyPI from the release's programs: each carries the agent skill and the client, and the
# programs ride along for each machine they were built for. On a Mac that is Unbrowse.app (the window, with the node,
# unb and the browser beside it in Contents/MacOS); on Linux and Windows the same four programs in `bin`. The `unbrowse`
# command runs them from there (`unbrowse app` opens the window).
#
# On npm each machine's programs are a package of their own (`@unbrowse/darwin-arm64`, `@unbrowse/linux-x64`,
# `@unbrowse/win32-x64`, …) that `unbrowse` names as an optional dependency, so npm fetches only the one that runs where
# it installs. On PyPI each machine has a wheel tagged for it, and a plain wheel is the client for any other.
#
#   usage: pack-sdks.sh <version> <programs-dir> <out-dir>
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

# platform  archive  npm os/cpu  wheel tag. Linux is built on Ubuntu 22.04, whose glibc is 2.35.
machines="darwin-arm64 Unbrowse-$version-macos-arm64.zip darwin arm64 macosx_11_0_arm64
darwin-x64 Unbrowse-$version-macos-x64.zip darwin x64 macosx_11_0_x86_64
linux-x64 unbrowse-$version-linux-x64.tar.gz linux x64 manylinux_2_35_x86_64
linux-arm64 unbrowse-$version-linux-arm64.tar.gz linux arm64 manylinux_2_35_aarch64
win32-x64 unbrowse-$version-windows-x64.zip win32 x64 win_amd64"

# Each machine's programs, unpacked to $stage/<platform>/ as Unbrowse.app or bin, and its npm package.
echo "$machines" | while read -r platform archive os cpu tag; do
  [ -f "$programs/$archive" ] || { echo "no $archive: $platform is left out"; continue; }
  dir=$stage/$platform
  mkdir -p "$dir/unpacked"
  case $archive in
    *.zip) unzip -q "$programs/$archive" -d "$dir/unpacked" ;;
    *) tar -xzf "$programs/$archive" -C "$dir/unpacked" ;;
  esac
  if [ "$os" = darwin ]; then
    what=Unbrowse.app
    mv "$dir/unpacked/Unbrowse.app" "$dir/Unbrowse.app"
    for p in unbrowse-window unbrowse-node unb agent-browser; do test -x "$dir/Unbrowse.app/Contents/MacOS/$p"; done
    about="Unbrowse.app for $os-$cpu: the window, the node, unb and the node's browser."
  else
    what=bin
    mv "$dir/unpacked"/unbrowse-* "$dir/bin"
    x=""; [ "$os" = win32 ] && x=.exe
    for p in unbrowse-window unbrowse-node unb agent-browser; do test -f "$dir/bin/$p$x"; done
    about="The Unbrowse window, the node, unb and the node's browser for $os-$cpu."
  fi
  rmdir "$dir/unpacked"
  libc=""; [ "$os" = linux ] && libc='
  "libc": ["glibc"],'
  mkdir "$dir/npm"
  cp -Rp "$dir/$what" "$dir/npm/$what"
  cp "$root/LICENSE" "$dir/npm/"
  cat > "$dir/npm/package.json" <<EOF
{
  "name": "@unbrowse/$platform",
  "version": "$version",
  "description": "$about Installed by the unbrowse package.",
  "license": "Apache-2.0",
  "os": ["$os"],
  "cpu": ["$cpu"],$libc
  "files": ["$what", "LICENSE"]
}
EOF
  (cd "$dir/npm" && npm pack --pack-destination "$out" >/dev/null)
  echo "$platform $what $tag" >> "$stage/machines"
done
[ -s "$stage/machines" ] || { echo "pack-sdks.sh: no programs in $programs"; exit 1; }

# npm: the package that names each machine's programs.
ts=$root/unbrowse-sdk/typescript
rm -rf "$ts/skill" && cp -R "$root/skills/unbrowse" "$ts/skill"
(
  cd "$ts"
  npm ci --ignore-scripts
  npm run build
  # Named after the install, which would otherwise look for platform packages not yet published.
  npm version "$version" --no-git-tag-version --allow-same-version >/dev/null
  while read -r platform what tag; do npm pkg set "optionalDependencies.@unbrowse/$platform=$version"; done < "$stage/machines"
  npm pack --pack-destination "$out" >/dev/null
)

# PyPI: the client for any Python 3, then a wheel for each machine with its programs in it.
py=$root/unbrowse-sdk/python
rm -rf "$py/src/unbrowse/skill" "$py/src/unbrowse/Unbrowse.app" "$py/src/unbrowse/bin"
cp -R "$root/skills/unbrowse" "$py/src/unbrowse/skill"
sed -i.bak "s/^version = \".*\"/version = \"$version\"/" "$py/pyproject.toml" && rm "$py/pyproject.toml.bak"
grep -qx "version = \"$version\"" "$py/pyproject.toml"
python3 -m pip install --quiet build
python3 -m build --outdir "$out" "$py"
while read -r platform what tag; do
  cp -Rp "$stage/$platform/$what" "$py/src/unbrowse/$what"
  UNBROWSE_WHEEL_TAG="py3-none-$tag" python3 -m build --wheel --outdir "$out" "$py"
  rm -rf "$py/src/unbrowse/$what"
done < "$stage/machines"

ls -1 "$out"
