#!/bin/sh
# Runs all 17 Nov 27 -> staging engine regression tests (14 in unbrowse-learn, 3 in unbrowse-node-app)
# and passes only when every named test ran and passed.
set -u
root="$(cd "$(dirname "$0")/../.." && pwd)"
log="$(mktemp)"
trap 'rm -f "$log"' EXIT

learn_tests="
fields::tests::a_single_entity_goal_does_not_let_one_noisy_word_starve_other_requested_fields
fields::tests::a_requested_long_text_field_and_skipped_chrome_never_fail_answers_none_of_the_goal
fields::tests::priced_submenus_and_financial_nav_history_survive_chrome_menu_filtering
fields::tests::a_deeper_varying_timestamp_never_drops_a_shallow_constant_date_or_price
goal::tests::point_in_time_modifiers_before_a_singular_entity_keep_wants_one_true
slice::table_tests::enclosing_module_handles_multibyte_utf8_at_the_lookback_boundary
graph::held_tests::authorization_and_cross_host_headers_are_never_demoted_to_plaintext_unconfirmed
answer::tests::list_cut_too_far_allows_truncated_reply_when_main_list_in_data_is_uncut
answer::tests::hidden_login_modal_with_navbar_sign_in_link_is_not_a_sign_in_wall
page::tests::singular_preserves_uncountable_and_irregular_s_words
replay::fill_tests::recomputed_and_recalled_steps_never_escalate_auth_or_rate_limit_to_needs_browser
client::client_state_tests::cached_bootstrap_replies_are_isolated_by_session_cookies_and_skip_set_cookie_steps
client::client_state_tests::a_held_heal_for_needs_browser_never_falls_through_to_rebuild_when_browser_has_no_answer
sandbox::tests::parsed_elements_support_writable_classname_and_classlist_mutations_in_strict_mode
"

node_tests="
run::tests::replay_for_a_non_link_goal_with_point_modifier_keeps_structured_fields_over_embedded_markup
learn::own_ask_tests::about_another_section_ignores_ordinary_filter_values_and_news_links
learn::own_ask_tests::page_detoured_with_allows_completed_sso_bounce_and_cross_origin_auth_iframe
"

fail=0
cargo test --locked --manifest-path "$root/unbrowse-node/Cargo.toml" -p unbrowse-learn --lib -- --exact $learn_tests >"$log" 2>&1
code1=$?
grep -E "^test |panicked|^  left|^ right|assertion|test result" "$log" || tail -n 20 "$log"
for t in $learn_tests; do
  if ! grep -q "^test $t \.\.\. ok$" "$log"; then
    echo "NOV27_ENGINE_FAIL: $t (cargo exit $code1)"
    fail=1
  fi
done
if [ "$fail" -ne 0 ]; then
  exit 1
fi

cargo test --locked --manifest-path "$root/unbrowse-node/Cargo.toml" -p unbrowse-node-app --bin unbrowse-node -- --exact $node_tests >"$log" 2>&1
code2=$?
grep -E "^test |panicked|^  left|^ right|assertion|test result" "$log" || tail -n 20 "$log"
for t in $node_tests; do
  if ! grep -q "^test $t \.\.\. ok$" "$log"; then
    echo "NOV27_ENGINE_FAIL: $t (cargo exit $code2)"
    fail=1
  fi
done

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "NOV27_ENGINE_SOURCE_OK: all 17 regression tests passed"
