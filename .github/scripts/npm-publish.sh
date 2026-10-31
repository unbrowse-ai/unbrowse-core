#!/bin/sh
# Publishes npm tarballs in the order given, by trusted publishing (the workflow's GitHub identity, no token). A version
# npm already has is left as it is, so a rerun finishes what an earlier run started. A package npm doesn't have at all
# can't be published this way: a trusted publisher is set in a package's settings on npmjs.com, which only a package
# that exists has. That is said before npm is asked, with what the owner does about it (docs/OPERATIONS.md §10).
#
#   usage: npm-publish.sh <version> <workflow file> <tarball>…
#
# <version> is the release's: the version a tarball of another (the update metadata's) is published at is its own.
set -eu

release=$1
workflow=$2
shift 2
repo=${GITHUB_REPOSITORY:-the repository}
for tgz in "$@"; do
  # A path npm is given must start with ./ or /: npm 11 reads `dist/x.tgz` as the GitHub repository `dist`.
  case $tgz in ./* | /*) ;; *) tgz=./$tgz ;; esac
  meta=$(tar -xzOf "$tgz" package/package.json)
  name=$(printf %s "$meta" | node -p 'JSON.parse(require("fs").readFileSync(0)).name')
  version=$(printf %s "$meta" | node -p 'JSON.parse(require("fs").readFileSync(0)).version')
  if ! npm view "$name" name >/dev/null 2>&1; then
    echo "::error::npm has no $name, and trusted publishing can't create a package. Publish it once by hand as a member of the npm org (npm publish --access public, any version), then on npmjs.com give $name a trusted publisher (GitHub Actions, $repo, workflow $workflow, environment release) and rerun this job"
    exit 1
  fi
  if npm view "$name@$version" version >/dev/null 2>&1; then
    echo "$name@$version is on npm already"
  elif ! npm publish "$tgz" --access public; then
    echo "::error::npm refused $name@$version (its error is above). If it couldn't authenticate (ENEEDAUTH), $name has no trusted publisher for this run: on npmjs.com give it one (GitHub Actions, $repo, workflow $workflow, environment release), then rerun this job"
    exit 1
  fi
done
echo "published release $release's packages"
