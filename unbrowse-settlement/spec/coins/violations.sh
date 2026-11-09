#!/usr/bin/env bash
# Writes the shortest counterexample the simulator finds for each expected violation (each finding) to
# spec/coins/violations/<name>.json, in the step format of test/coins/fixtures/quint/*.json plus a `broken` field: ""
# on every step but the last, where the invariant fails, which carries its name. For each, it tries ever longer runs
# (6, 8, ... 30 steps) with a fixed seed on one thread and keeps the first that breaks the invariant, so the same Quint
# writes the same files. The simulator doesn't shrink a trace, so "shortest" is the shortest bound that finds one.
#
#   cd unbrowse-settlement && spec/coins/violations.sh
set -euo pipefail
cd "$(dirname "$0")"
out=violations
tmp=$(mktemp -d)
mkdir -p "$out"

# file-name  module  invariant  seed
while read -r name main inv seed; do
  found=""
  for steps in 6 8 10 12 14 16 18 20 22 24 26 28 30; do
    quint run --main="$main" --invariant="$inv" --seed="$seed" --n-threads=1 --max-samples=10000 \
      --max-steps="$steps" --out-itf="$tmp/$name.itf.json" coins.qnt > "$tmp/$name.log" 2>&1 || true
    if sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/$name.log" | grep -qE '^\[violation\]'; then found=$steps; break; fi
  done
  [ -n "$found" ] || { echo "$name: no violation within 30 steps"; exit 1; }
  node itf-to-steps.mjs "$tmp/$name.itf.json" "$out/$name.json" "$inv"
done <<'LIST'
F01_near_copy_second_coin          coins_current         a_near_copy_never_launches_a_second_coin_for_its_route  0x7101
F02_route_coin_taken_from_builder  coins_route_key       the_routes_first_lister_launches_its_coin               0x7102
F04_rank_without_outside_user      coins_current         security_needs_a_user_outside_the_listers_control       0x7104
F05_self_check                     coins_current         a_check_comes_from_another_controller                   0x7105
F06_dust_stake_takes_the_pot       coins_current         dust_stake_never_takes_the_holders_pot                  0x7106
F07_broken_route_keeps_rank        coins_current         a_broken_route_loses_its_rank                           0x7107
F08_exit_ahead_of_break            coins_current         no_exit_ahead_of_a_known_break                          0x7108
F09_bounty_taken_back              coins_current         a_bounty_whose_poster_used_the_route_pays_out           0x7109
F09_bounty_taken_back_own_wallet   coins_current         a_bounty_its_poster_called_is_never_withdrawn           0x710a
F09_lock_bypassed_by_second_wallet coins_bounty_lock     a_bounty_whose_poster_used_the_route_pays_out           0x710b
F11_bounty_front_run               coins_current         no_attacker_nets_unb_from_honest_non_traders            0x7111
F11_bounty_front_run_dev_buy       coins_bounty_dev_buy  no_attacker_nets_unb_from_honest_non_traders            0x7112
F12_stake_lowers_rank              coins_current         a_stake_never_lowers_rank                               0x7113
LIST
rm -rf "$tmp"
