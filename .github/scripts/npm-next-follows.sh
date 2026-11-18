#!/bin/sh
# After a production release, moves each package's `next` dist-tag up to the release when `next` is older, so
# `npm install unbrowse@next` never installs a release candidate the shipped release has passed (13.0.0-rc.151 after
# 13.0.0 shipped: the network refuses it, and the node is left to its self-update). A `next` that is newer than the
# release (a candidate for the release after it) is left where it is.
#
#   usage: npm-next-follows.sh <version> <package name>…
#
# Each package's platform packages (its optionalDependencies at that version, @unbrowse/darwin-arm64 and the rest) are
# moved with it, so the job needs nothing but the names.
#
# Trusted publishing covers `npm publish` only, not `npm dist-tag`, so this needs NPM_DIST_TAG_TOKEN: an npm granular
# token that may change dist-tags on these packages. Without it, each package whose `next` is behind gets a warning
# naming the command an owner runs, and the release still goes green: the packages are published either way.
set -eu

version=$1
shift
behind() { # $1 next, $2 release: true when next sorts before the release (semver, a pre-release before its release)
  node -e '
    const p = v => { const [core, pre] = v.split("-", 2); return [core.split(".").map(Number), pre] };
    const [[a, ap], [b, bp]] = [p(process.argv[1]), p(process.argv[2])];
    for (let i = 0; i < 3; i++) if (a[i] !== b[i]) process.exit(a[i] < b[i] ? 0 : 1);
    process.exit(ap !== undefined && bp === undefined ? 0 : 1);
  ' "$1" "$2"
}
if [ -n "${NPM_DIST_TAG_TOKEN:-}" ]; then
  rc=$(mktemp)
  printf '//registry.npmjs.org/:_authToken=%s\n' "$NPM_DIST_TAG_TOKEN" >"$rc"
  export NPM_CONFIG_USERCONFIG="$rc"
  trap 'rm -f "$rc"' EXIT
fi
names=
for name in "$@"; do
  deps=$(npm view "$name@$version" optionalDependencies --json 2>/dev/null || true)
  names="$names $name $(printf %s "$deps" | node -e 'let t="";process.stdin.on("data",d=>t+=d).on("end",()=>{try{console.log(Object.keys(JSON.parse(t||"{}")).join(" "))}catch{console.log("")}})')"
done
# shellcheck disable=SC2086 # the names are npm package names: no spaces, no globs
set -- $names
for name in "$@"; do
  next=$(npm view "$name" dist-tags.next 2>/dev/null || true)
  if [ -z "$next" ] || ! behind "$next" "$version"; then
    echo "$name: next is ${next:-unset}, left as it is"
    continue
  fi
  if [ -z "${NPM_DIST_TAG_TOKEN:-}" ]; then
    echo "::warning::$name's next is $next, behind the release $version, and this job has no NPM_DIST_TAG_TOKEN to move it. An owner runs: npm dist-tag add $name@$version next"
    continue
  fi
  npm dist-tag add "$name@$version" next
  echo "$name: next moved from $next to $version"
done
