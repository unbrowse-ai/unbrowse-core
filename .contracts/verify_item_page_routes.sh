#!/bin/sh
# An item's own page learns a route another item can be asked of: sibling inputs, values read again per call, no linked box.
set -e
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}"
cargo test -p unbrowse-learn --lib replay::signing_tests::a_value_read_from_a_step_that_takes_the_callers_input_is_read_again_on_each_call
cargo test -p unbrowse-node-app --bin unbrowse-node -- learn::tests::a_page_opened_from_a_list_takes_the_pieces_its_siblings_differ_by_as_inputs learn::tests::a_call_about_a_thing_the_page_links_to_on_another_site_is_not_the_page
