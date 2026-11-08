#!/usr/bin/env bash
# Runs every check the spec's README reports, with fixed seeds, and prints one line each:
#   1. each fix undone: its invariant is violated (the pre-fix bug, found again);
#   2. the current design: every invariant holds over a large sample;
#   3. the reachability witnesses: each is violated, so the paths the invariants guard are reached;
#   4. the finding: an invariant the current design breaks.
# A line marked UNEXPECTED is a failure; the script exits non-zero if there is one.
#
#   cd unbrowse-settlement && spec/check.sh            # SAMPLES=50000 STEPS=30 by default for the current design
set -uo pipefail
cd "$(dirname "$0")"
SAMPLES=${SAMPLES:-50000}
STEPS=${STEPS:-30}
bad=0

run() { # file main invariant seed samples steps expect(ok|violation)
  local out res
  out=$(quint run --main="$2" --invariant="$3" --seed="$4" --max-samples="$5" --max-steps="$6" "$1" 2>&1)
  # strip colour codes: a terminal that forces colour (FORCE_COLOR) puts them before the verdict
  res=$(sed $'s/\x1b\\[[0-9;]*m//g' <<<"$out" | grep -oE '^\[(ok|violation)\]' | tr -d '[]')
  [ -n "$res" ] || res="error"
  local mark=""
  [ "$res" = "$7" ] || { mark="  UNEXPECTED"; bad=1; }
  printf '%-16s %-38s %-52s seed=%s %s%s\n' "$1" "$2" "$3" "$4" "$res" "$mark"
}

echo "== 1. each fix undone: expect violation"
while read -r f m i sd; do run "$f" "$m" "$i" "$sd" 20000 25 violation; done <<'EOF'
settlement.qnt   pre_topup_reads_balance              a_top_up_fills_what_a_withdrawal_leaves_spendable  0x403
settlement.qnt   pre_payer_moves_midstream            a_line_answers_to_its_own_payer                    0x375
settlement.qnt   pre_payer_moves_midstream            signed_lines_stay_payable                          0x3751
settlement.qnt   pre_cover_counts_every_payer         a_deposit_answers_only_for_its_own_payer           0x3752
settlement.qnt   pre_served_notes_in_memory           a_served_line_stays_owed                           0x414
settlement.qnt   pre_refusal_outlives_payment         a_refusal_ends_when_its_line_is_paid               0x4141
settlement.qnt   pre_cash_out_always_sent             a_cash_out_said_sent_moved_money                   0x327
settlement.qnt   pre_fee_write_ignores_prices         a_fee_write_moves_a_price                          0x437
settlement.qnt   pre_serves_delisted                  a_delisted_route_is_not_served                     0x370
settlement.qnt   pre_no_mend                          a_delist_said_done_is_done                         0x3701
settlement.qnt   pre_no_mend                          a_mark_and_its_entry_agree_after_a_pass            0x3702
settlement.qnt   pre_listing_waits_on_poster          a_route_read_as_listed_is_findable                 0x423
settlement.qnt   pre_listing_waits_on_poster          a_listing_never_waits_on_a_gone_poster             0x4231
settlement.qnt   mutant_withdraw_delay_within_window  signed_lines_stay_payable                          0x2
stakes.qnt       stakes_pre_no_inflight               a_stake_sent_is_staked_once                        0x369
stakes.qnt       stakes_pre_no_inflight               with_nothing_out_the_book_is_the_chain             0x3691
stakes.qnt       stakes_pre_count_twice               the_book_counts_no_more_than_the_chain_holds       0x3692
court.qnt        court_pre_no_owner                   a_commitment_open_to_reveal_keeps_its_salt         0x321
court.qnt        court_pre_no_owner                   no_commitment_lapses_unrevealed                    0x3211
court.qnt        court_pre_no_owner                   a_frozen_backer_is_settled_once_the_vote_is_over   0x3212
court.qnt        court_pre_no_owner                   a_case_closes_once_its_window_is_over              0x3213
withdrawals.qnt  withdrawals_pre_in_memory            a_withdrawal_heard_holds_for_the_version_read      0x431
withdrawals.qnt  withdrawals_pre_only_keepers_hear    a_withdrawal_heard_holds_for_the_version_read      0x4311
withdrawals.qnt  withdrawals_pre_takes_the_entry      a_withdrawal_takes_back_only_its_signers_listing   0x4312
withdrawals.qnt  withdrawals_pre_relist_keeps_version a_withdrawal_takes_back_only_its_signers_listing   0x4313
EOF

echo "== 2. the current design: expect ok ($SAMPLES samples, $STEPS steps)"
while read -r f m sd; do run "$f" "$m" all_invariants "$sd" "$SAMPLES" "$STEPS" ok; done <<'EOF'
settlement.qnt   current              0x1
settlement.qnt   current              0x2
stakes.qnt       stakes_current       0x1
court.qnt        court_current        0x1
withdrawals.qnt  withdrawals_current  0x1
EOF

echo "== 3. reachability witnesses on the current design: expect violation"
for w in $(grep -oE 'val witness_never_[a-z_]+' settlement.qnt | cut -c5-); do
  run settlement.qnt current "$w" 0x7 20000 30 violation
done

echo "== 4. the finding: expect violation on the current design"
run withdrawals.qnt withdrawals_current a_withdrawal_heard_holds 0x431f 20000 25 violation

exit $bad
