#!/usr/bin/env bash
# Regenerates the trace fixtures (test/coins/fixtures/quint/*.json) a Foundry replay of the route-coin contracts will
# run, from `coins_current`. Each is the counterexample to one reachability witness, so each trace reaches the path it
# is named for, or a plain random run. Seeds are fixed and the simulator runs on one thread, so the same Quint gives the
# same traces.
#
#   cd unbrowse-settlement && spec/coins/traces.sh
set -euo pipefail
cd "$(dirname "$0")"
out=../../test/coins/fixtures/quint
tmp=$(mktemp -d)
mkdir -p "$out"

# name  witness (or "-" for a random run)  seed  [module, coins_current unless named: holders are paid USDC only in coins_before]
while read -r name witness seed main; do
  args=(--main="${main:-coins_current}" --max-steps=30 --seed="$seed" --n-threads=1 --out-itf="$tmp/$name.itf.json")
  if [ "$witness" != "-" ]; then args+=(--max-samples=20000 --invariant="$witness"); else args+=(--max-samples=1); fi
  quint run "${args[@]}" coins.qnt > "$tmp/$name.log" 2>&1 || true
  # strip colour codes: a terminal that forces colour (FORCE_COLOR) puts them before the verdict
  # a witness's fixture must be its counterexample: only [violation] means the trace reached the path it is named for
  if [ "$witness" != "-" ]; then verdict='^\[violation\]'; else verdict='^\[(ok|violation)\]'; fi
  sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/$name.log" | grep -qE "$verdict" || { cat "$tmp/$name.log"; exit 1; }
  node itf-to-steps.mjs "$tmp/$name.itf.json" "$out/$name.json"
done <<'TRACES'
bounty_launch        witness_never_a_bounty_launch                0x6101
bounty_buys_trading  witness_never_a_bounty_buys_a_trading_coin   0x6102
snipe                witness_never_a_snipe                        0x6103
graduation           witness_never_a_graduation                   0x6104
pool_trade           witness_never_a_pool_trade                   0x6105
holders_paid         witness_never_holders_paid                   0x6106  coins_before
holder_claims        witness_never_a_holder_claims                0x6107  coins_before
fetch_buys           witness_never_a_fetch_buys                   0x6113
unstake_withdrawn    witness_never_an_unstake_withdrawn           0x6108
failed_paid_call     witness_never_a_failed_paid_call             0x6109
bounty_refunded      witness_never_a_bounty_refunded              0x610a
random_1             -                                            0x6111
random_2             -                                            0x6112
TRACES
rm -rf "$tmp"
