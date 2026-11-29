#!/bin/sh
# A record's text that opens with the looked-for value (a snippet's date) comes back by default.
set -e
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}"
cargo test -p unbrowse-learn --lib fields::tests::a_snippet_that_opens_with_the_looked_for_value_is_where_a_record_shows_it
