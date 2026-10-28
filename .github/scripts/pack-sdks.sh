#!/bin/sh
# Packs `unbrowse` for npm and PyPI from the macOS programs: each carries the agent skill and the client, and the
# programs ride along for Apple silicon Macs. On npm they are a package of their own (`@unbrowse/darwin-arm64`) that
# `unbrowse` names as an optional dependency, so npm fetches them only on a machine they run on. On PyPI the wheel
# that holds them is tagged for that machine, and a plain wheel is the client for any other.
#
#   usage: pack-sdks.sh <version> <programs-dir> <out-dir>
#
# <programs-dir> holds unbrowse-node, unb and agent-browser (the unpacked unbrowse-<version>-macos-arm64.tar.gz).
set -eu

version=$1
programs=$(cd "$2" && pwd)
mkdir -p "$3"
out=$(cd "$3" && pwd)
root=$(git rev-parse --show-toplevel)
platform=darwin-arm64

for p in unbrowse-node unb agent-browser; do test -x "$programs/$p"; done

# npm: the programs, then the package that names them.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$platform/bin"
for p in unbrowse-node unb agent-browser; do install -m 0755 "$programs/$p" "$stage/$platform/bin/"; done
cp "$root/LICENSE" "$stage/$platform/"
cat > "$stage/$platform/package.json" <<EOF
{
  "name": "@unbrowse/$platform",
  "version": "$version",
  "description": "The Unbrowse node, unb and the node's browser for Apple silicon Macs. Installed by the unbrowse package.",
  "license": "Apache-2.0",
  "os": ["darwin"],
  "cpu": ["arm64"],
  "files": ["bin", "LICENSE"]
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

# PyPI: the client for any Python 3, and the wheel for Apple silicon Macs with the programs in it.
py=$root/unbrowse-sdk/python
rm -rf "$py/src/unbrowse/skill" "$py/src/unbrowse/bin"
cp -R "$root/skills/unbrowse" "$py/src/unbrowse/skill"
sed -i.bak "s/^version = \".*\"/version = \"$version\"/" "$py/pyproject.toml" && rm "$py/pyproject.toml.bak"
grep -qx "version = \"$version\"" "$py/pyproject.toml"
python3 -m pip install --quiet build
python3 -m build --outdir "$out" "$py"
mkdir "$py/src/unbrowse/bin"
for p in unbrowse-node unb agent-browser; do install -m 0755 "$programs/$p" "$py/src/unbrowse/bin/"; done
python3 -m build --wheel --outdir "$out" "$py"
rm -rf "$py/src/unbrowse/bin"

ls -1 "$out"
