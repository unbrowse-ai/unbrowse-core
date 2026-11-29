#!/bin/sh
# A section takes its one piece as the input; a route with no input says the one page it answers for.
set -e
cd "$(dirname "$0")/../unbrowse-node"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/unbrowse-dev-target}"
cargo test -p unbrowse-node-app --bin unbrowse-node -- learn::tests::a_section_opened_from_the_menu_takes_its_one_piece_as_the_input learn::tests::a_first_walk_of_a_value_the_site_has_nothing_for_keeps_no_route api::tests::a_route_with_no_input_says_it_answers_only_its_own_page
