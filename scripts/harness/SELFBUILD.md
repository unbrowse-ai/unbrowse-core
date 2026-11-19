# The self-build loop

`selfbuild.py` asks each site of a list through a scratch node. Where an ask fails, it reads why with the x-ray and
leaves the repair to the node. It then asks again and keeps the repair or puts the node's routes back. Every decision
is one row of `decision.tsv`. It is started by the owner. It never runs on a timer, and it is not a PR CI job: CI
already takes an hour (UNB-166), and the node asks a site nothing nobody asked for (UNB-154).

## Run it

```sh
export CARGO_TARGET_DIR=...            # where unbrowse-node, unb and agent-browser are built
U=skills/verify-unbrowse/scripts/unbrowse-verify
python3 $U build                       # once per checkout
python3 -I scripts/harness/selfbuild.py run --start --port 17810 \
  --sites test-banks/gate/bank.json --from 0 --count 10 --out ~/.unbrowse-selfbuild/2026-11-19
python3 $U cleanup --port 17810        # when done
```

- `--sites`: the gate bank (its `tasks`), or a JSON list of `{id, url, goal, inputs?, check?, again?}`. `again` holds
  other inputs, e.g. `{"q": "erlang"}`, that a repaired route must also answer. The default is the gate bank, 5 sites
  from 0.
- `--port`: a scratch node `unbrowse-verify` recorded. `--start` starts one first. Port 7788 (the owner's node) is
  refused.
- `--out`: must be outside a repository, because a row names its site.
- Rerun with the same `--out`. A site whose last row is `passed` or `kept` is never asked again. A site with no ending
  is asked again. `--again failed,reverted,apart` also asks again the sites that ended that way.

The fixture, which asks no site: `node scripts/harness/check.mjs selfbuild-fixture` (also part of `self-test`).

## What it does per site

1. Ask. If the answer comes back and nothing was repaired behind it, the site `passed`. A route learned on that ask is
   asked once more, warm, because that is the route the next agent gets.
2. If the ask failed, or the node's repair log shows it found the route drifted while the walk answered (relearn behind
   the answer, `learn/repair.rs`), read the cause: `scripts/xray/route-xray.py <route> --why`, one word of
   `xray_why.CAUSES`.
3. A cause counted `apart` ends `apart:<cause>`. A cause nothing repairs ends `failed:<cause>`.
4. For a cause the engine repairs (`relearn`), the repair is the node's own. The ask that failed walks its page, and the
   route is learned again from that walk. If its log shows no repair, the ask is made once more as the trigger. The
   node's own asks stay held.
5. Recheck: ask again, plus `again`. If every recheck is answered by a route (`how` called, learned or network) and the
   node's row says `kept`, the site ends `kept`. Otherwise the node's `routes/` and `routes-retired/` are put back
   byte for byte as they were before the failed ask, what the repair added is moved to `<out>/reverted/<site>/`, and
   the site ends `reverted`.

## Output

| File | What it holds |
|---|---|
| `<out>/decision.tsv` | `ts site phase decision why evidence result`. `phase` is `why` (the cause and what it was read from), `repair` (the node's repair-log row), or `end` (one of `passed`, `kept`, `reverted`, `apart:<cause>`, `failed:<cause>`). `evidence` is the `unbrowse-verify` evidence file of the ask, or the repair log. A rerun reads this file. |
| `<out>/summary.json` | Counts by ending, the node's repair-log counts (`begun`, `kept`, `reverted`, `discarded`, `drifted`), and how many asks this run made. |
| `<out>/reverted/<site>/` | The route files a revert took out of the node. |
| `<node home>/repairs.jsonl` | The node's own repair rows (fields in `crates/files`, `REPAIRS`). |
| `~/.local/state/unbrowse-verify/evidence/<port>/` | Every ask's request, timings and whole reply. |

## The causes (`scripts/xray/xray_why.py`, `CAUSES`)

They are read most direct first: the node's repair log, the reply's `outcome` word (`app/src/outcome.rs`), the reply's
error, the route's own last failed call, then the route's x-ray findings (a break before a risk).

| Cause | Counted | Repair | What it means |
|---|---|---|---|
| `wall` | apart | none | A check for a person, or a wall, stood in the way (outcome `challenge`) |
| `gone` | apart | none | The site or page is not there: no connection, a 5xx, an offline page (outcome `gone`) |
| `session` | apart | none | The site's door: a sign-in only the owner can give, or a 401, 403 or 429 (outcomes `refused`, `needs_person`; finding `fixed-cookie`) |
| `drifted` | failure | relearn | The site moved the call: 404 or 410 there, or the node said it drifted |
| `broken` | failure | relearn | The route as kept cannot run: a read of a step it lacks or runs after, or a body refused |
| `open_hole` | failure | relearn | A value sent as walked should change with each ask: seen once, the walk's clock or date, or the caller's word baked in |
| `nothing_found` | failure | none | The site answered and listed nothing for a value it should have (outcome `answered_empty`) |
| `untold` | failure | none | Nothing the node or the x-ray said names a cause |

`apart` is never a pass and never a failure. A compatibility number reads `passed + kept` over the sites not counted
apart, and gives the apart counts beside it.

## Limits

- The fixture's node is a stand-in (`selfbuild_fixture.py`). The node's browser never reaches this machine
  (`proxy.rs` `browser_may_reach`), so a real node cannot walk a local page. The stand-in follows the engine's
  contract: outcome words, route files and repair rows. The engine's own repair is covered by its tests
  (`learn::tests::a_drift_is_found_while_the_heal_is_held_and_learned_again_only_from_the_asks_own_walk`, and the lab's
  recorded-walk test).
- Only `regex:` and `contains:` checks of the gate bank are applied. `count>=` and `items_match>=` belong to the gate's
  judge, so those sites are judged by the node's outcome alone.
- A cause is the node's word where it gives one. Where that word is wrong (a page step read as a challenge), the
  loop's count is wrong with it.
