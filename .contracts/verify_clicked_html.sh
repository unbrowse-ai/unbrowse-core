#!/bin/sh
set -eu
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}" CARGO_INCREMENTAL=0
result=$(mktemp)
trap 'rm -f "$result"' EXIT
if ! cargo --config 'profile.test.package.unbrowse-node-app.debug=0' test -p unbrowse-node-app --bin unbrowse-node learn::tests::clicked_html_result_is_a_reusable_read -- --exact >"$result" 2>&1; then
    cat "$result"
    exit 1
fi
grep -F 'test learn::tests::clicked_html_result_is_a_reusable_read ... ok' "$result"
