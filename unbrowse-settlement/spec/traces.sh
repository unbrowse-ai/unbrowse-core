#!/usr/bin/env bash
# Regenerates the traces the Foundry replay runs (test/lean/fixtures/quint/*.json) from the `replayable` module.
# Each is the counterexample to one reachability witness, so each trace reaches the path it is named for, or a plain
# random run. Seeds are fixed, so the same Quint gives the same traces.
#
#   cd unbrowse-settlement && spec/traces.sh
set -euo pipefail
cd "$(dirname "$0")"
out=../test/lean/fixtures/quint
tmp=$(mktemp -d)
mkdir -p "$out"

# name  witness (or "-" for a random run)  seed
while read -r name witness seed; do
  args=(--main=replayable --max-steps=30 --seed="$seed" --out-itf="$tmp/$name.itf.json")
  if [ "$witness" != "-" ]; then args+=(--max-samples=20000 --invariant="$witness"); else args+=(--max-samples=1); fi
  quint run "${args[@]}" settlement.qnt > "$tmp/$name.log" 2>&1 || true
  # strip colour codes: a terminal that forces colour (FORCE_COLOR) puts them before the verdict
  sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/$name.log" | grep -qE '^\[(ok|violation)\]' || { cat "$tmp/$name.log"; exit 1; }
  node itf-to-steps.mjs "$tmp/$name.itf.json" "$out/$name.json"
done <<'EOF'
cash_out_pays         witness_never_a_cash_out_pays             0x5101
delisted_entry_paid   witness_never_a_delisted_entry_is_paid    0x5102
withdraw_after_claim  witness_never_a_withdrawal_after_a_claim  0x5103
claim_shows_listing   witness_never_a_claim_shows_the_listing   0x5104
pass_delists_again    witness_never_the_pass_delists_again      0x5105
wallet_delists        witness_never_the_wallet_delists          0x5106
four_lines_paid       witness_never_four_lines_paid             0x5109
relist_on_chain       witness_never_a_relist_on_chain           0x510a
random_1              -                                         0x5107
random_2              -                                         0x5108
EOF
rm -rf "$tmp"
