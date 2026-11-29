#!/bin/sh
set -eu
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}" CARGO_INCREMENTAL=0
result=$(mktemp)
trap 'rm -f "$result"' EXIT
if ! cargo --config 'profile.test.package.unbrowse-node-app.debug=0' test -p unbrowse-learn --lib page::tests::main_article_wins_over_the_promotional_article_above_it -- --exact >"$result" 2>&1; then
    cat "$result"
    exit 1
fi
grep -F 'test page::tests::main_article_wins_over_the_promotional_article_above_it ... ok' "$result"
