#!/usr/bin/env bash
# Runs every result the spec's README reports, with fixed seeds, and prints one line each:
#   1. the invariants every switch holds (all_invariants), over a large sample, on ten modules. Every module but
#      coins_graduation (the with-graduation comparison) runs without graduation since 11 Nov 2026, so each varies one
#      thing from the design;
#   2. each invariant under each switch, expected to hold or to fail as the README's table says. A failure is a
#      finding about the §101 rules, recorded here as expected; it is never fixed by changing a rule;
#   3. the reachability witnesses: each is violated, so the paths the invariants guard are reached;
#   4. the scenario tests: fixed sequences for a broken route, one big holder, a stayer, a price pump, a paid record
#      against the median, the concentration bonus, a lister launching ahead of a bounty opted in or out, an open
#      bounty holding the launch, and the fixes of 10 Nov 2026: a keeper's bounty on a mature route, wash calls against
#      a rival and against a bounty, dust records, locked launch coins and a weightless stake. The 21 `n_` scenarios run
#      on six modules, coins_dev_buy among them: the node lists with a first buy by default (11 Nov 2026,
#      `decide.dev-buy-default-on`), a client default that coins_dev_buy models;
#   5. bond, slashing and griefing (11 Nov 2026): A (coins_current) against a lister's bond (B), a stake slash (C), and
#      each with failure reports as a fault (B', C'): all_invariants on the four, the six griefing invariants on all
#      five, and the 12 `g_` scenarios on all five.
# A line marked UNEXPECTED is a failure; the script exits non-zero if there is one.
#
#   cd unbrowse-settlement && spec/coins/check.sh        # SAMPLES=10000 STEPS=25 by default
set -uo pipefail
cd "$(dirname "$0")"
SAMPLES=${SAMPLES:-10000}
# Which of the five sections below to run (CI runs them side by side, one job each): all five by default.
SECTIONS=${SECTIONS:-1 2 3 4 5}
want() { case " $SECTIONS " in *" $1 "*) return 0 ;; esac; return 1; }
for s in $SECTIONS; do case $s in 1|2|3|4|5) ;; *) echo "SECTIONS names no section $s"; exit 2 ;; esac; done
# Section 2's rows split over SHARD=k/n jobs (row r runs in shard ((r - 1) % n) + 1): its 60 runs were one job's 20
# minutes, the longest in CI (UNB-235). Every row still runs in exactly one shard; the default is all of them.
SHARD=${SHARD:-1/1}
shard_k=${SHARD%/*} shard_n=${SHARD#*/}
case "$shard_k/$shard_n" in *[!0-9/]* | /* | */) echo "SHARD is k/n, got $SHARD"; exit 2 ;; esac
[ "$shard_k" -ge 1 ] && [ "$shard_k" -le "$shard_n" ] || { echo "SHARD is k/n with 1 <= k <= n, got $SHARD"; exit 2; }
STEPS=${STEPS:-25}
bad=0

# An expected violation is looked for under up to ten seeds at 30 steps, stopping at the first that finds it: a
# finding's path can be long, and one seed's sample may miss it.
find() { # main invariant
  # Read from a file, as `run` does: read from a pipe, quint's verdict line is often lost, and the search then went
  # through all ten seeds for every row and fell back to 0x5 (most of the script's time until 12 Nov 2026).
  local sd tmp
  tmp=$(mktemp)
  for sd in 0x1 0x2 0x3 0x4 0x5 0x8 0x9 0xa 0xc 0xd; do
    NO_COLOR=1 quint run --main="$1" --invariant="$2" --seed="$sd" --max-samples=10000 --max-steps=30 coins.qnt >"$tmp" 2>&1
    if sed $'s/\x1b\\[[0-9;]*m//g' "$tmp" | grep -qE '^\[violation\]'; then rm -f "$tmp"; echo "$sd"; return; fi
  done
  rm -f "$tmp"
  echo none
}

run() { # main invariant seed samples steps expect(ok|violation)
  local res t0 mark=""
  t0=$(date +%s)
  # The run prints a whole trace, tens of thousands of lines, and quint exits before a pipe has drained: read from a
  # pipe, the verdict line at the end is often lost. So the output goes to a file and the verdict is read from it.
  local tmp; tmp=$(mktemp)
  NO_COLOR=1 quint run --main="$1" --invariant="$2" --seed="$3" --max-samples="$4" --max-steps="$5" coins.qnt >"$tmp" 2>&1
  res=$(sed $'s/\x1b\\[[0-9;]*m//g' "$tmp" | grep -oE '^\[(ok|violation)\]' | head -1 | tr -d '[]')
  [ -n "$res" ] || res="error"
  [ "$res" = "$6" ] || { mark="  UNEXPECTED"; bad=1; }
  printf '%-20s %-56s seed=%-6s %-9s %4ss%s\n' "$1" "$2" "$3" "$res" "$(( $(date +%s) - t0 ))" "$mark"
  [ "$res" != "error" ] || said "$tmp"
  rm -f "$tmp"
}

# A line with no verdict (a run that printed neither [ok] nor [violation], a test that passed fewer scenarios than it
# has) prints the end of what quint said under it: without it, a quint that never started (its evaluator not fetched,
# 27 Nov 2026) showed only "0 passing" on every line.
said() { sed $'s/\x1b\\[[0-9;]*m//g' "$1" | tail -n 12 | sed 's/^/    | /'; }

MODULES="coins_current coins_graduation coins_route_key coins_dev_buy coins_fraud_proofs coins_bounty_dev_buy"

tests() { # main match count
  local t0 out passing mark=""
  t0=$(date +%s)
  local tmp; tmp=$(mktemp)
  NO_COLOR=1 quint test --main="$1" --match "$2" coins.qnt >"$tmp" 2>&1
  passing=$(sed $'s/\x1b\\[[0-9;]*m//g' "$tmp" | grep -oE '^ *[0-9]+ passing' | grep -oE '[0-9]+')
  [ "${passing:-0}" = "$3" ] || { mark="  UNEXPECTED"; bad=1; }
  printf '%-20s %-56s %-16s %4ss%s\n' "$1" "quint test ($3 scenarios)" "${passing:-0} passing" "$(( $(date +%s) - t0 ))" "$mark"
  [ -z "$mark" ] || said "$tmp"
  rm -f "$tmp"
}

if want 1; then
echo "== 1. the invariants every switch holds: expect ok ($SAMPLES samples, $STEPS steps)"
# coins_small_net is the same design in a network of ten other entries and wallets (the medians read the network).
# coins_before is the release candidate before the second round of 10 Nov (the 9 Nov split, opt-in, fixed delays), and
# coins_weighted the current design with the identity weight still on.
for m in $MODULES coins_small_net coins_before coins_weighted coins_all_buy; do run "$m" all_invariants 0x1 "$SAMPLES" "$STEPS" ok; done

fi

if want 2; then
echo "== 2. each invariant that isn't in all_invariants, under each switch"
# Columns: invariant, then the expected result under current, graduation, route_key, dev_buy, fraud_proofs,
# bounty_dev_buy (o = ok, v = violation). A violation is found well inside the sample, so those run at a fixed
# up to five seeds of 10,000 x 30 (see find). splitting_stake_never_raises_rank isn't sampled: its path is long, and
# section 4's scenario shows it. The two broken-route rows are accepted since 10 Nov (no payout factor, no clock).
row=0
while read -r inv e1 e2 e3 e4 e5 e6; do
  row=$((row + 1))
  [ $(( (row - 1) % shard_n + 1 )) -eq "$shard_k" ] || continue
  i=0
  for m in $MODULES; do
    i=$((i + 1))
    exp=$(eval echo "\$e$i")
    if [ "$exp" = v ]; then
      sd=$(find "$m" "$inv")
      if [ "$sd" = none ]; then run "$m" "$inv" 0x5 10000 30 violation; else run "$m" "$inv" "$sd" 10000 30 violation; fi
    else run "$m" "$inv" 0x1 "$SAMPLES" "$STEPS" ok; fi
  done
done <<'EOF'
the_routes_first_lister_launches_its_coin               o o v o o o
security_needs_a_user_outside_the_listers_control       v v v v v v
a_broken_route_loses_its_rank                           v v v v v v
a_broken_route_loses_its_rank_within_the_window         v v v v v v
a_check_comes_from_another_controller                   v v v v v v
a_bounty_whose_poster_used_the_route_pays_out           o o o o o o
a_bounty_its_poster_called_is_never_withdrawn           o o o o o o
wash_calls_never_steer_a_bounty                         v v v v v v
no_exit_ahead_of_a_known_break                          v v v v v v
no_attacker_nets_unb_from_honest_non_traders            v v v v v v
EOF

fi

if want 3; then
echo "== 3. reachability witnesses: expect violation"
# The witnesses the README reports, run whether or not a grep finds them: one deleted or renamed from coins.qnt makes
# quint print no verdict, an UNEXPECTED error line, instead of being skipped silently.
WITNESSES="witness_never_a_launch witness_never_a_bounty_launch witness_never_a_bounty_buys_a_trading_coin
  witness_never_a_snipe witness_never_a_sale witness_never_a_graduation witness_never_a_pool_trade
  witness_never_pool_fees_collected witness_never_holders_paid witness_never_a_holder_claims
  witness_never_an_unstake_withdrawn witness_never_a_failed_paid_call witness_never_a_fetch_buys witness_never_a_pick_by_rank witness_never_an_exploration_pick witness_never_a_pick_after_a_failed_call witness_never_counted_security
  witness_never_a_weighted_attacker witness_never_two_weighted_attackers witness_never_sybil_feedback_counts
  witness_never_a_sale_lowers_a_broken_routes_rank witness_never_a_broken_route_ranked_beside_a_working_one
  witness_never_an_exact_copy witness_never_a_near_copy_outranks_the_original witness_never_a_near_copy_coin
  witness_never_a_bounty_refunded witness_never_a_bounty_released_by_use witness_never_a_bounty_buys_launch_coins
  witness_never_a_dev_buy witness_never_a_fraud_proof witness_never_a_known_break_lands"
# plus any witness coins.qnt declares (val or def, pure or not) that the list doesn't name yet
extra=$(grep -oE '(val|def)[[:space:]]+witness_never_[a-z_]+' coins.qnt | awk '{print $2}' | awk '!seen[$0]++' \
  | grep -vxF -f <(tr -s ' \n' '\n' <<<"$WITNESSES"))
for w in $WITNESSES $extra; do
  case "$w" in
    witness_never_a_dev_buy) run coins_dev_buy "$w" 0x7 10000 30 violation ;;
    # a kept by-use share is filled by a later settle only after the price comes back: a path longer than 30 steps
    witness_never_a_kept_share_filled) run coins_current "$w" 0x1 20000 40 violation ;;
    # holders are paid USDC, and a bounty buys locked launch coins, only before the second round of 10 Nov
    witness_never_holders_paid|witness_never_a_holder_claims|witness_never_a_bounty_buys_launch_coins)
      sd=$(find coins_before "$w"); [ "$sd" = none ] && sd=0x5; run coins_before "$w" "$sd" 10000 30 violation ;;
    witness_never_a_fraud_proof) run coins_fraud_proofs "$w" 0x7 10000 30 violation ;;
    # graduation and its pool exist only in the comparison module since 11 Nov 2026
    witness_never_a_graduation|witness_never_a_pool_trade|witness_never_pool_fees_collected)
      sd=$(find coins_graduation "$w"); [ "$sd" = none ] && sd=0x5; run coins_graduation "$w" "$sd" 10000 30 violation ;;
    # bond and slashing (11 Nov 2026): reached only where a fault slashes
    witness_never_a_slash|witness_never_an_attacker_slashed) run coins_lister_bond "$w" 0x5 10000 30 violation ;;
    witness_never_a_report_slash) run coins_bond_on_reports "$w" 0x5 10000 30 violation ;;
    # Since the pick became an action (10 Nov), sampling does reach a broken entry and a working one of the same
    # route both ranked, so a_stayer_cant_keep_a_broken_route_on_top is exercised by the random runs too.
    witness_never_a_broken_route_ranked_beside_a_working_one) run coins_current "$w" 0x7 10000 30 violation ;;
    *) sd=$(find coins_current "$w"); [ "$sd" = none ] && sd=0x5; run coins_current "$w" "$sd" 10000 30 violation ;;
  esac
done
# And the two paths a switch takes away stay unreached.
run coins_current witness_never_a_graduation 0x7 "$SAMPLES" 30 ok
run coins_current witness_never_a_fraud_proof 0x7 "$SAMPLES" 30 ok
run coins_current witness_never_a_slash 0x7 "$SAMPLES" 30 ok
run coins_stake_slash witness_never_a_slash 0x5 10000 30 violation
run coins_stake_slash_on_reports witness_never_a_report_slash 0x5 10000 30 violation

fi

if want 4; then
echo "== 4. scenario tests"
TESTS='^(broken_route_rank_falls_once_holders_sell|a_broken_route_keeps_rank_inside_the_window|one_big_holder_scores_as_two_with_the_same_capital|a_stayer_keeps_a_broken_route_ranked|a_pump_lifts_rank_through_the_market_cap_and_outlasts_its_capital|a_paid_record_doesnt_drag_a_rival_down|a_dust_stake_earns_only_its_share|the_lister_keeps_what_unstaked_and_unchecked_coins_would_earn|a_fresh_near_copy_ranks_nothing|a_near_copy_outranks_only_once_it_is_backed_more|splitting_across_two_paid_identities_never_raises_rank|an_opted_in_lister_cant_profit_from_launching_ahead|a_lister_gains_by_opting_out|an_open_bounty_holds_the_launch|a_quiet_working_route_keeps_its_rank|wash_calls_never_lower_a_rival_in_a_large_network|a_washer_out_paying_half_a_small_network_lowers_a_rival|dust_records_dont_move_the_median|a_bounty_pays_locked_launch_coins_the_lower_of_cost_and_market|washing_a_bounty_released_by_use_loses_money|a_weightless_stake_raises_rank)$'
# The 21 scenarios of the first round are stated for the design before the second (coins_before); the `n_` scenarios
# for the current one.
for m in coins_before coins_before_small; do tests "$m" "$TESTS" 21; done
for m in coins_current coins_small_net coins_weighted coins_bounty_dev_buy coins_all_buy coins_dev_buy; do tests "$m" '^n_' 21; done
# A by-use share kept inside a pump and filled once the price is back (audit round 3 H-2, 11 Nov 2026).
tests coins_current '^k_' 1

fi

if want 5; then
echo "== 5. bond, slashing and griefing (11 Nov 2026)"
# A = coins_current (no bond, no slashing), B = coins_lister_bond, C = coins_stake_slash, B' = coins_bond_on_reports,
# C' = coins_stake_slash_on_reports. B and C slash on a proof of equivocation; B' and C' also on failure reports.
for m in coins_lister_bond coins_stake_slash coins_bond_on_reports coins_stake_slash_on_reports; do
  run "$m" all_invariants 0x1 "$SAMPLES" "$STEPS" ok
done
# Columns: A, B, C, B', C' (o = ok, v = violation), as the README's table says.
while read -r inv e1 e2 e3 e4 e5; do
  i=0
  for m in coins_current coins_lister_bond coins_stake_slash coins_bond_on_reports coins_stake_slash_on_reports; do
    i=$((i + 1))
    exp=$(eval echo "\$e$i")
    if [ "$exp" = v ]; then
      sd=$(find "$m" "$inv")
      if [ "$sd" = none ]; then run "$m" "$inv" 0x5 10000 30 violation; else run "$m" "$inv" "$sd" 10000 30 violation; fi
    else run "$m" "$inv" 0x1 "$SAMPLES" "$STEPS" ok; fi
  done
done <<'EOF2'
no_holding_falls_by_anothers_act                                    o o v v v
no_exit_is_lengthened_by_anothers_act                               v v v v v
no_honest_wallet_is_slashed                                         o o v v v
slashing_takes_no_more_from_honest_wallets_than_from_the_attacker   o o v v v
a_fault_proof_never_pays_the_faulty_side                            o v v v v
no_attacker_profits_from_slashing                                   o o v v v
EOF2
for m in coins_current coins_lister_bond coins_stake_slash coins_bond_on_reports coins_stake_slash_on_reports; do
  tests "$m" '^g_' 12
done

fi

exit $bad
