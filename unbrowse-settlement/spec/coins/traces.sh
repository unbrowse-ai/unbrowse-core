#!/usr/bin/env bash
# Regenerates the trace fixtures (test/coins/fixtures/quint/*.json) that the Foundry replay of the route-coin contracts
# runs (test/coins/QuintCoinsReplay.sol, QuintCoinsTraces.t.sol), from `coins_current`, and the same fixtures as
# Solidity string constants (test/coins/utils/QuintFixtures.sol), which the replay reads without file access.
#
# Each trace is a short random run of the model stopped where it first takes the path it is named for: the run checks
# an "invariant" that says the path is never taken (a reachability witness of coins.qnt, or an expression of the same
# kind), and the trace is its counterexample; "-" is a plain random run. Seeds are fixed and the simulator runs on one
# thread, so the same Quint writes the same files.
#
#   cd unbrowse-settlement && spec/coins/traces.sh
set -euo pipefail
cd "$(dirname "$0")"
out=../../test/coins/fixtures/quint
lib=../../test/coins/utils/QuintFixtures.sol
tmp=$(mktemp -d)
mkdir -p "$out"
rm -f "$out"/*.json

# The newest lot of the stepping wallet in the stepped coin: the one a `stake` step just made.
newest='posOf(world, last.key, last.who).lots[posOf(world, last.key, last.who).lots.length() - 1]'
lot_of='posOf(world, last.key, world.entries.get(last.entry).lister).lots'

# name | seed | the path, as an invariant whose counterexample takes it ("-": a plain random run)
# The seeds are the first, from a base per trace, whose run reaches its path without an earlier step that sends the
# contracts down another path (a fetch parked under the price window that can't complete before its coin trades
# again, a fetch on a coin the model holds sold out, a bounty line in its posting minute): see QuintCoinsReplay.sol.
# The finding_* traces keep two that did diverge, for what they show: finding_same_minute_use still stops (the model
# counts a line made before the post in its minute), finding_posting_second now replays to its end (audit round 2 L-1).
while IFS='|' read -r name seed inv; do
  [ -z "$name" ] && continue
  args=(--main=coins_current --max-steps=30 --seed="$seed" --n-threads=1 --out-itf="$tmp/$name.itf.json")
  if [ "$inv" != "-" ]; then
    args+=(--max-samples=20000 --invariant="${inv//@newest/$newest}")
    args[${#args[@]}-1]="${args[${#args[@]}-1]//@lots/$lot_of}"
    verdict='^\[violation\]'
  else
    args+=(--max-samples=1)
    verdict='^\[(ok|violation)\]'
  fi
  quint run "${args[@]}" coins.qnt > "$tmp/$name.log" 2>&1 || true
  # strip colour codes: a terminal that forces colour (FORCE_COLOR) puts them before the verdict
  sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/$name.log" | grep -qE "$verdict" || { cat "$tmp/$name.log"; exit 1; }
  node itf-to-steps.mjs "$tmp/$name.itf.json" "$out/$name.json"
done <<'TRACES'
snipe_then_sale|0x6402|not(last.kind == "sell" and world.unb.get("burned") > 0)
graduation|0x7102|witness_never_a_graduation
pool_trade|0x6601|witness_never_a_pool_trade
pool_sale|0x7401|not(last.kind == "poolSell")
pool_fees_collected|0x670b|witness_never_pool_fees_collected
stake_hour|0x6804|not(last.kind == "stake" and @newest.delay == 60)
stake_day|0x6306|not(last.kind == "stake" and @newest.delay == 1440)
stake_week|0x6307|not(last.kind == "stake" and @newest.delay == 10080)
unstake_withdrawn|0x6905|witness_never_an_unstake_withdrawn
fetch_pays_and_buys|0x6a07|not(last.kind == "pay" and last.note == "bought" and world.holderPaid.get(last.entry).length() > 0 and world.holderPaid.get(last.entry)[world.holderPaid.get(last.entry).length() - 1].t == world.time)
failed_paid_call|0x6b02|witness_never_a_failed_paid_call
holder_claims|0x630b|witness_never_a_holder_claims
bounty_launch|0x630c|witness_never_a_bounty_launch
bounty_buys_trading|0x7011|witness_never_a_bounty_buys_a_trading_coin
bounty_released_by_use|0x7203|witness_never_a_bounty_released_by_use
bounty_refunded|0x630f|witness_never_a_bounty_refunded
limit_not_filled|0x6310|not(last.kind == "settle" and not(last.ok) and world.bounties.foldl(false, (a, b) => a or (b.state == "refunded" and b.limit > 0 and CONTENTS.exists(e => routeOf(e) == b.site and bountyUsdc(world, b, e) > 0))))
dust_bounty_exit|0x6e26|not(last.kind == "approve" and @lots.foldl(false, (a, l) => a or l.delay == 60) and @lots.foldl(false, (a, l) => a or l.delay == 1440))
finding_same_minute_use|0x630e|witness_never_a_bounty_released_by_use
finding_posting_second|0x6d03|witness_never_a_bounty_released_by_use
random_1|0x7301|-
random_2|0x6313|-
TRACES

# The fixtures as Solidity string constants, one function per file, minified.
node --input-type=module -e '
import fs from "node:fs";
const [dir, lib] = process.argv.slice(1);
const names = fs.readdirSync(dir).filter((f) => f.endsWith(".json")).sort();
const fns = names.map((f) => {
  const json = JSON.stringify(JSON.parse(fs.readFileSync(`${dir}/${f}`, "utf8")));
  if (json.includes("\x27")) throw new Error(`${f} holds a single quote`);
  return `    function ${f.replace(/\.json$/, "")}() internal pure returns (string memory) {\n        return \x27${json}\x27;\n    }`;
});
fs.writeFileSync(lib, `// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

// forgefmt: disable-start
/// @notice The trace fixtures in test/coins/fixtures/quint, as written by spec/coins/traces.sh (do not edit): each
///         file minified into a string constant, so the replay parses it with vm.parseJson and needs no file access.
library QuintFixtures {
${fns.join("\n\n")}
}
// forgefmt: disable-end
`);
console.log(`${lib}: ${names.length} fixtures`);
' "$out" "$lib"
rm -rf "$tmp"
