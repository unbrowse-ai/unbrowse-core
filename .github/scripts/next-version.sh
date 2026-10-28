#!/bin/sh
# Prints the version (without the v) the next release of HEAD gets, or nothing when HEAD has nothing to release.
#
# The last release is the highest vX.Y.Z tag HEAD already contains. Each commit since then (merges aside) asks for a
# bump with a `Release:` trailer, `major`, `minor`, `patch` or `none`, and a commit without one asks for a patch: the
# release takes the biggest. When every commit says `none`, or there are none, nothing is released. With no release
# yet, the first is 0.1.0, the version the manifests carry. An argument (major, minor or patch) overrides the commits.
#
# No release is below 13.0.0: the packages are published as `unbrowse`, which npm already has at 12.5.0.
#
#   usage: next-version.sh [auto|major|minor|patch]
set -eu

bump=${1:-auto}
case $bump in auto | major | minor | patch) ;; *) echo "bump: auto, major, minor or patch, not $bump" >&2; exit 2 ;; esac

last=$(git tag --merged HEAD --list 'v*' --sort=-v:refname | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | head -n 1 || true)
floor() {
  read -r v
  if [ "${v%%.*}" -lt 13 ]; then echo 13.0.0; else echo "$v"; fi
}

if [ -z "$last" ]; then
  echo 0.1.0 | floor
  exit 0
fi

if [ "$bump" = auto ]; then
  bump=$(git log --no-merges --format='[%(trailers:key=Release,valueonly,separator=%x2C)]' "$last..HEAD" |
    tr '[:upper:]' '[:lower:]' |
    awk '
      { v = $0; gsub(/[][ ]/, "", v); if (v == "") v = "patch" }
      v == "major" { r = 3 } v == "minor" && r < 2 { r = 2 } v == "patch" && r < 1 { r = 1 }
      v != "major" && v != "minor" && v != "patch" && v != "none" { print "unknown Release: trailer: " v > "/dev/stderr"; exit 2 }
      END { print (r == 3 ? "major" : r == 2 ? "minor" : r == 1 ? "patch" : "none") }')
  [ "$bump" = none ] && exit 0
fi

IFS=. read -r major minor patch <<V
${last#v}
V
case $bump in
  major) echo "$((major + 1)).0.0" ;;
  minor) echo "$major.$((minor + 1)).0" ;;
  patch) echo "$major.$minor.$((patch + 1))" ;;
esac | floor
