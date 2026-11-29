#!/bin/sh
# A flow paged past its pick learns how the pick reads on, and a learn still holds its browsing once.
set -e
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}"
cargo test -p unbrowse-node-app --bin unbrowse-node -- learn::tests::a_flow_reads_on_as_the_picked_calls_next_repeat_says learn::tests::a_browsed_flow_scrolled_past_its_search_keeps_how_the_search_reads_on learn::tests::a_learn_holds_the_browsing_it_reads_once
