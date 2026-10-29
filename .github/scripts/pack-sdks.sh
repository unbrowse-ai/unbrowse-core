#!/bin/sh
# Packs `unbrowse` for npm and PyPI from the macOS app: each carries the agent skill and the client, and Unbrowse.app
# rides along for Apple silicon Macs: the window, with the node, unb and the browser beside it in Contents/MacOS, which
# the `unbrowse` command runs from there (`unbrowse app` opens the window). On npm the app is a package of its own
# (`@unbrowse/darwin-arm64`) that `unbrowse` names as an optional dependency, so npm fetches it only on a machine it runs
# on. On PyPI the wheel that holds it is tagged for that machine, and a plain wheel is the client for any other.
#
#   usage: pack-sdks.sh <version> <Unbrowse.app> <out-dir>
#
# <Unbrowse.app> is the signed bundle the release's macOS job makes (unpacked from Unbrowse-<version>-macos-arm64.zip).
set -eu

version=$1
app=$(cd "$2" && pwd)
mkdir -p "$3"
out=$(cd "$3" && pwd)
root=$(git rev-parse --show-toplevel)
platform=darwin-arm64

for p in unbrowse-window unbrowse-node unb agent-browser; do test -x "$app/Contents/MacOS/$p"; done

# npm: the app, then the package that names it.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$platform"
cp -Rp "$app" "$stage/$platform/Unbrowse.app"
cp "$root/LICENSE" "$stage/$platform/"
cat > "$stage/$platform/package.json" <<EOF
{
  "name": "@unbrowse/$platform",
  "version": "$version",
  "description": "Unbrowse.app for Apple silicon Macs: the window, the node, unb and the node's browser. Installed by the unbrowse package.",
  "license": "Apache-2.0",
  "os": ["darwin"],
  "cpu": ["arm64"],
  "files": ["Unbrowse.app", "LICENSE"]
}
EOF
(cd "$stage/$platform" && npm pack --pack-destination "$out" >/dev/null)

ts=$root/unbrowse-sdk/typescript
rm -rf "$ts/skill" && cp -R "$root/skills/unbrowse" "$ts/skill"
(
  cd "$ts"
  npm ci --ignore-scripts
  npm run build
  # Named after the install, which would otherwise look for a platform package not yet published.
  npm version "$version" --no-git-tag-version --allow-same-version >/dev/null
  npm pkg set "optionalDependencies.@unbrowse/$platform=$version"
  npm pack --pack-destination "$out" >/dev/null
)

# PyPI: the client for any Python 3, and the wheel for Apple silicon Macs with the app in it.
py=$root/unbrowse-sdk/python
rm -rf "$py/src/unbrowse/skill" "$py/src/unbrowse/Unbrowse.app"
cp -R "$root/skills/unbrowse" "$py/src/unbrowse/skill"
sed -i.bak "s/^version = \".*\"/version = \"$version\"/" "$py/pyproject.toml" && rm "$py/pyproject.toml.bak"
grep -qx "version = \"$version\"" "$py/pyproject.toml"
python3 -m pip install --quiet build
python3 -m build --outdir "$out" "$py"
cp -Rp "$app" "$py/src/unbrowse/Unbrowse.app"
python3 -m build --wheel --outdir "$out" "$py"
rm -rf "$py/src/unbrowse/Unbrowse.app"

ls -1 "$out"
