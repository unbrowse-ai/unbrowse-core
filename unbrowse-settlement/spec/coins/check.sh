#!/usr/bin/env bash
# Runs every result the spec's README reports, with fixed seeds, and prints one line each:
#   1. the invariants every switch holds (all_invariants), over a large sample, on each of the five modules;
#   2. each invariant under each switch, expected to hold or to fail as the README's table says. A failure is a
#      finding about the §101 rules, recorded here as expected; it is never fixed by changing a rule;
#   3. the reachability witnesses: each is violated, so the paths the invariants guard are reached.
# A line marked UNEXPECTED is a failure; the script exits non-zero if there is one.
#
#   cd unbrowse-settlement && spec/coins/check.sh        # SAMPLES=10000 STEPS=25 by default
set -uo pipefail
cd "$(dirname "$0")"
SAMPLES=${SAMPLES:-10000}
STEPS=${STEPS:-25}
bad=0

run() { # main invariant seed samples steps expect(ok|violation)
  local out res t0 mark=""
  t0=$(date +%s)
  out=$(quint run --main="$1" --invariant="$2" --seed="$3" --max-samples="$4" --max-steps="$5" coins.qnt 2>&1)
  # strip colour codes: a terminal that forces colour (FORCE_COLOR) puts them before the verdict
  res=$(sed $'s/\x1b\\[[0-9;]*m//g' <<<"$out" | grep -oE '^\[(ok|violation)\]' | tr -d '[]')
  [ -n "$res" ] || res="error"
  [ "$res" = "$6" ] || { mark="  UNEXPECTED"; bad=1; }
  printf '%-20s %-56s seed=%-6s %-9s %4ss%s\n' "$1" "$2" "$3" "$res" "$(( $(date +%s) - t0 ))" "$mark"
}

MODULES="coins_current coins_no_graduation coins_route_key coins_dev_buy coins_fraud_proofs"

echo "== 1. the invariants every switch holds: expect ok ($SAMPLES samples, $STEPS steps)"
for m in $MODULES; do run "$m" all_invariants 0x1 "$SAMPLES" "$STEPS" ok; done

echo "== 2. each invariant that isn't in all_invariants, under each switch"
# Columns: invariant, then the expected result under current, no_graduation, route_key, dev_buy, fraud_proofs
# (o = ok, v = violation). A violation is found well inside the sample, so those run at a fixed 10,000 x 25.
while read -r inv e1 e2 e3 e4 e5; do
  i=0
  for m in $MODULES; do
    i=$((i + 1))
    exp=$(eval echo "\$e$i")
    if [ "$exp" = v ]; then run "$m" "$inv" 0x1 10000 25 violation; else run "$m" "$inv" 0x1 "$SAMPLES" "$STEPS" ok; fi
  done
done <<'EOF'
a_near_copy_never_launches_a_second_coin_for_its_route  v v o v v
the_routes_first_lister_launches_its_coin               o o v o o
splitting_stake_never_raises_rank                       v v v v v
security_needs_a_user_outside_the_listers_control       v v v v v
a_check_comes_from_another_controller                   v v v v v
dust_stake_never_takes_the_holders_pot                  v v v v v
a_broken_route_loses_its_rank                           v v v v v
no_exit_ahead_of_a_known_break                          v v v v v
a_bounty_whose_poster_used_the_route_pays_out           v v v v v
seeding_follows_holding                                 v v v v v
no_attacker_nets_unb_from_honest_non_traders            v v v v v
EOF

echo "== 3. reachability witnesses: expect violation"
for w in $(grep -oE 'val witness_never_[a-z_]+' coins.qnt | cut -c5-); do
  case "$w" in
    witness_never_a_dev_buy) run coins_dev_buy "$w" 0x7 10000 30 violation ;;
    witness_never_a_fraud_proof) run coins_fraud_proofs "$w" 0x7 10000 30 violation ;;
    *) run coins_current "$w" 0x7 10000 30 violation ;;
  esac
done
# And the two paths a switch takes away stay unreached.
run coins_no_graduation witness_never_a_graduation 0x7 "$SAMPLES" 30 ok
run coins_current witness_never_a_fraud_proof 0x7 "$SAMPLES" 30 ok

exit $bad
