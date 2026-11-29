#!/bin/sh
# The learn's goal readers: optional fields, one record on a page that lists many, a private no-answer log line.
set -e
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}"
cargo test -p unbrowse-learn --lib goal::tests::a_field_asked_for_only_where_the_page_shows_one_is_not_required
cargo test -p unbrowse-node-app --bin unbrowse-node -- learn::tests::a_call_holding_one_record_does_not_answer_a_page_that_lists_many learn::tests::a_closed_browser_flow_with_no_answer_is_visible_to_xray
