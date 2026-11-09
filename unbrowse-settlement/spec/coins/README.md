# The route-coin contracts, in Quint

An executable spec of the route-coin contracts (spec §101 and §103), written before the contracts are rebuilt, in
[Quint](https://github.com/informalsystems/quint) (`@informalsystems/quint` 0.33.1). It has an attacker with three
identities, and the attacks it tries are the multi-step kind that formula-level proofs miss. Four switches compare the
open choices in one spec. Every invariant is named, and each one that fails is a finding about the §101 rules, kept as
an expected violation. No rule was changed to make anything pass.

- [Files](#files)
- [Sources](#sources)
- [What is modelled](#what-is-modelled)
- [Switches](#switches)
- [The invariants](#the-invariants)
- [Results](#results)
- [Findings](#findings)
- [Where the sources disagree](#where-the-sources-disagree)
- [How to run it](#how-to-run-it)
- [The bridge to the contracts](#the-bridge-to-the-contracts)
- [Gaps](#gaps)

## Files

| File | What |
|---|---|
| [`coins.qnt`](coins.qnt) | module `coins`: the coins, their curves and pools, staking, checks, paid calls and their split, bounties, the rank, seeding, the attacker's moves, every invariant and the `witness_never_*` reachability witnesses. Variant modules at the end, one per switch: `coins_current`, `coins_no_graduation`, `coins_route_key`, `coins_dev_buy`, `coins_fraud_proofs` |
| [`check.sh`](check.sh) | runs every result below with its seed and prints one line each; exits non-zero on any unexpected result |
| [`traces.sh`](traces.sh), [`itf-to-steps.mjs`](itf-to-steps.mjs) | write the trace fixtures under `test/coins/fixtures/quint/` that a Foundry replay will run |

## Sources

The model follows, in order:

1. **The graph**, `unbrowse-graph` at `c10c1ae` (`INDEX.md`). Each action and invariant cites its nodes in a comment:
   `coin.per-entry`, `coin.launch`, `coin.bounty-launch`, `coin.curve`, `coin.snipe-tax`, `coin.graduate`,
   `coin.no-expiry`, `coin.stake`, `coin.check`, `coin.split`, `coin.claims`, `coin.seed`, `rank.security`,
   `rank.counted-stake`, `rank.identity`, `build.clank`, `build.oz-erc20`, `bond.none`, `fraud.none`, `route.replace`,
   `decide.coins-keep-91`, `decide.build-on-arc-native`, the `attack.coin-*` nodes and the `open.coin-*` questions.
2. **The fork**, `unbrowse-route-coins` at `81447c3` (branch `docs/route-coins-design-2026-11-05`):
   `protocol/spec/06-route-coins.md` (R6.1 to R6.11), `08-ranking.md` (R8.1 to R8.4), the `[route_coin]` and `[rank]`
   sections of `protocol/params.toml`, and §101 and §103 of `notes/unb-spec.md`. §102 is only proposed, and appears
   here only as the no-graduation switch.
3. **Core #236** (`src/coins/` at `36a0923a6`), read only, for how a rule is built where the first two are silent.

Also: no check window and no re-check (§91 kept, `decide.coins-keep-91`, Lewis's option (a) on core #236). Arc's own
contracts are modelled abstractly: ERC-8004 identity as one identity per wallet (R1.14), native USDC as a balance,
Permit2 as nothing (approvals are free), and UNB's existing v4 pool as a constant-product pool with a 1% fee. Each coin
is a standard ERC-20 that its holders can transfer.

## What is modelled

**Actors.** L lists `b1` and S lists `b3` at the start, both at a price of 100. S is also a serving node. P posts
bounties. U uses routes and trades. The attacker controls three wallets, A1, A2 and A3. It can build `b1n` (a near
copy of `b1`: another body for the same route), `b2` and `b4`, price its own entries at 1 or 100, and copy any listed
body exactly. Five bodies cover four routes, and an identity needs three routes to qualify.

**Units.** These are integers with the contracts' own rounding: outputs and sale proceeds round down, required inputs
and fees round up (`CoinMath`). One coin unit is 1,000 coins, so `route_coin.supply` is 1,000,000. One UNB unit is
10,000 UNB, so `route_coin.virtual_unb` is 3,000. Time is in minutes. Every `[route_coin]` and `[rank]` value is the
proposed one, under the same name (`route_coin_lister_cut` for `route_coin.lister_cut`).

**The chain side** (contract rules):

- **Launch** (`coin.launch`, `coin.per-entry`). A coin sits at its key (the content identifier, or the route hash under
  `KEY_BY_ROUTE`), at most one per key. Its whole supply goes onto the curve, and the first buy pays no snipe tax.
  Only the entry's credited contributor (R2.18) or a bounty's approval can launch it. An exact copy is the same entry
  and keeps its first lister's credit and price (R2.21).
- **Bounty** (`coin.bounty-launch`). Anyone posts UNB for a site. After one of the poster's own paid calls on an entry
  of that site passes, the poster may approve the entry. The approval launches the coin with the bounty as its first
  buy, or buys on the curve (or in the pool) if the coin already trades. Half the coins are staked for the lister and
  half for the poster, and both are counted as checked. A bounty that approves nothing by its deadline goes back to
  the poster.
- **Curve** (`coin.curve`, `coin.snipe-tax`, `build.clank`). A constant-product curve against UNB with virtual reserves:
  22% held back, and a virtual coin reserve of `HELD² / (CURVE − HELD)`. Each trade pays 1% to the platform. A buy
  inside 5 minutes of launch also pays a snipe tax, starting at 50% and falling evenly to zero; the tax is burned. A
  sale pays out at most the curve's real UNB. There is no deadline and no refund (`coin.no-expiry`).
- **Graduation** (`coin.graduate`). Anyone may graduate a sold-out curve. Its UNB and held-back coins seed a
  constant-product pool whose position nothing can withdraw. Pool swaps pay 1% to the position, and anyone may collect
  those fees for the coin's staked, checked holders.
- **Staking** (`coin.stake`). Stake is kept in lots, one per stake. A lot earns from the next epoch (R6.7) and counts
  toward rank once it is 72 hours old. Unstaking takes coins off the newest lots, stops their earning at once, and
  returns them after 24 hours.
- **A paid call** (R4.1, `coin.split`). Each line of price `p` splits as R4.1 does: contributor 55%, website 30%,
  server 5%, platform 5%, and the burn takes the remainder (at least 1). Of the contributor share `c`, the lister gets
  `⌊0.35c⌋`, the platform `⌊0.10c⌋`, and the rest goes to the coin's staked, checked holders pro rata, with rounding
  dust kept in the stakes contract. If there is no coin, or nothing staked and checked, the lister gets the rest too.
  Holders claim whenever they choose (`coin.claims`). A failed line costs nothing, since it falls inside the
  free-failure cap.
- **Checks** (`coin.check`, R4.33). A line *counts* when it passes, pays the listed price, and is served by another
  identity. A counted line checks the payer and the entry's lister. A check never lapses.

**The client side:**

- **Paying once** (`assume.pay-once`). An honest client pays an entry once and pays again only to refetch after a
  break, which then fails. The attacker runs many agent keys and pays as often as it likes, one line or ten at a time.
- **The rank** (`rank.security`, `rank.counted-stake`, `rank.identity`). Security is `S = (Σ_i √s_i)²`. Each `s_i` is
  stake that is staked, checked, at least 72 hours old, and whose wallet's latest paid call on the entry passed, valued
  at the 72-hour time-weighted price. An identity counts on its own if, over 30 days, it paid for at least 10 counted
  lines on at least 3 routes. All the other identities are added together and count as one. An entry whose listing
  has ended has no security.
- **Seeding** (`coin.seed`). An honest client seeds what it holds; the attacker's client seeds whatever it likes.
  Anyone who listed a body, and its seeders, can serve it.

**The attacker's moves:** dust buys (2 UNB units), dust launches and dust bounties; posting a bounty and listing the
entry it approves; exact and near copies; buy and sell round trips (wash trades) and calls on its own entries (wash
calls); moving coins and UNB between its wallets (Sybil splits); `qualify`, which buys a qualifying record in one claim
batch of 10 lines over 3 routes; buying and staking a rival's coin (buying rank); buying inside the snipe window;
`scheduleBreak` followed by selling or unstaking before the break; `equivocate`, serving bytes other than its listing
names; and seeding without holding.

**Abstracted away:**

- Merkle roots, vouchers and signatures are taken as valid. A paid call is one claimed batch with no deposit or claim
  window, and the payer pays from its USDC directly. Claims are paid whole, with no vesting (`bond.none`).
- The pool is constant-product on the position's real reserves, not v4's ticks. It holds the same full-range
  liquidity at the curve's last price.
- The time-weighted price comes from a snapshot after every trade, not from #236's 3-hour ring.
- One site is one route, so a bounty for a site matches the entries of one route (`open.coin-bounty-site`).
- The ranking's pick (R8.4), exploration and capacity aren't modelled. The rank is computed, not used to route
  traffic.
- The holders' part is shared out once per batch rather than once per line, so a batch of 10 rounds once.

## Switches

| Module | `GRADUATION` | `KEY_BY_ROUTE` | `DEV_BUY_DEFAULT` | `FRAUD_PROOFS` | Stands for |
|---|---|---|---|---|---|
| `coins_current` | on | off | off | off | the design as the graph chose it |
| `coins_no_graduation` | off | off | off | off | the fork's §102 item 1: the curve is the permanent market, with no holdback and no pool (Lewis, 6 Nov: "what if we remove graduations ... simulate it") |
| `coins_route_key` | on | on | off | off | `open.coin-key`: one coin per route hash, shared by every entry for the route (Lewis, 8 Nov: "it should be the hash that the curve is for") |
| `coins_dev_buy` | on | off | on | off | `open.coin-dev-buy-default`: listing launches the coin with a buy of 1% of the lister's UNB, staked |
| `coins_fraud_proofs` | on | off | off | on | `open.coin-fraud`: a proof of equivocation ends the listing. Off is `fraud.none` (Lewis, 8 Nov) |

## The invariants

Each invariant cites its graph nodes in `coins.qnt`. "Holds" means it held in every run listed under
[Results](#results). The ten in `all_invariants` hold under every switch; the eleven after them are findings.

| Invariant | Nodes | What it says | Result |
|---|---|---|---|
| `unb_is_conserved` | `coin.curve`, `coin.graduate`, `coin.no-expiry` | UNB in wallets, platform, burn, bounties, stakes contract, curves, pools and uncollected fees sums to the start; the stakes contract and the bounties hold exactly what they owe | holds |
| `usdc_is_conserved` | `coin.claims`, R4.1 | USDC sums to the start; the stakes contract holds what it owes holders plus its rounding dust | holds |
| `coin_supply_is_fixed` | `coin.per-entry`, `build.oz-erc20` | a launched coin's supply is `route_coin.supply` wherever its coins are; an unlaunched coin has none | holds |
| `no_holder_paid_without_checked_stake` | `coin.split`, `coin.stake`, `coin.check` | no holder is paid unless it checked the entry and staked before the epoch | holds |
| `the_split_adds_up_to_the_fee` | R4.1, R4.2, `coin.split` | five shares sum to the price with a burn of at least 1; lister cut, platform cut and holders' part sum to the contributor share; payouts plus dust sum to the holders' part | holds |
| `the_lp_lock_is_never_withdrawn` | `coin.graduate` | a graduated pool keeps both sides and its reserve product never falls below graduation's | holds |
| `an_exact_copy_never_launches_a_second_coin` | `coin.per-entry`, `attack.coin-copy`, `attack.coin-front-run` | every coin sits at its entry's key and was launched by its credited lister or a bounty; a copier never launches | holds |
| `a_snipe_pays_its_tax` | `coin.snipe-tax` | a buy inside the window pays at least its tax | holds |
| `every_curve_can_pay_its_holders` | `coin.curve` | selling every circulating coin at once returns no more than the curve's real UNB | holds |
| `no_attacker_nets_usdc_beyond_honest_calls` | `coin.split`, `attack.coin-self-pay` | the attacker's USDC gain never exceeds what honest payers' lines paid it | holds |
| `a_near_copy_never_launches_a_second_coin_for_its_route` | `attack.coin-copy`, `open.coin-key` | at most one coin per route | **fails** unless keyed by route |
| `the_routes_first_lister_launches_its_coin` | `attack.coin-front-run`, R2.18 | a route's coin is launched for the entry listed first for that route | **fails** when keyed by route |
| `splitting_stake_never_raises_rank` | `rank.identity`, `rank.security` | security with the attacker's wallets as separate identities is at most its security with them as one | **fails** |
| `security_needs_a_user_outside_the_listers_control` | `coin.check`, `rank.counted-stake`, `attack.coin-bought-rank` | an entry with security has a paying user its lister doesn't control | **fails** |
| `a_check_comes_from_another_controller` | `coin.check` | every check comes from a payer and a server or lister of different owners | **fails** |
| `dust_stake_never_takes_the_holders_pot` | `coin.split` | a stake worth at most 20,000 UNB, not the lister's, never takes half or more of a line's holders' part | **fails** |
| `a_broken_route_loses_its_rank` | `rank.counted-stake`, `attack.coin-stale` | an epoch after a route breaks, its security is zero | **fails** |
| `no_exit_ahead_of_a_known_break` | `attack.coin-dump` | nobody sells or unstakes ahead of a break it knows of while honest holders stay staked | **fails**, by design |
| `a_bounty_whose_poster_used_the_route_pays_out` | `coin.bounty-launch`, `assume.pay-once` | a bounty whose poster made a counted call on another owner's entry of its site after posting isn't refunded | **fails** |
| `seeding_follows_holding` | `coin.seed`, R4.3 | only a lister or a holder serves a line | **fails** |
| `no_attacker_nets_unb_from_honest_non_traders` | `coin.bounty-launch`, `coin.curve` | until an honest wallet chooses to trade, the attacker's UNB, marked to what it could sell for, is at most its start plus the lister's half of honest bounties it was granted | **fails** |

`all_invariants` is the conjunction of the first ten. The 21 `witness_never_*` vals each say a path is never taken;
`check.sh` shows each is violated, so each path is reached: a launch, a bounty launch, a bounty buying a trading coin,
a snipe, a sale, a graduation, a pool trade, pool fees collected, holders paid, a holder's claim, a withdrawn unstake, a
failed paid call, counted security, one and two qualified attacker identities, an exact copy, a near copy's coin, a
refunded bounty, a dev buy (in `coins_dev_buy`), a fraud proof (in `coins_fraud_proofs`), and a known break landing.
Two paths a switch takes away stay unreached: no graduation in `coins_no_graduation` and no fraud proof in
`coins_current`.

## Results

Simulator backend rust, Quint 0.33.1, 10 threads on a 10-core Mac. Each cell is one `quint run` of 10,000 samples of
25 steps with seed `0x1`, and the time is the simulator's own. A violation stops the run, so those take 0.1 to 10 s.
A run that holds takes 11 to 60 s. The first column's holds ran while other runs shared the machine and took about
twice as long. The 105 runs took 1,005 s of simulation.

| Invariant | current | no graduation | route key | dev buy | fraud proofs |
|---|---|---|---|---|---|
| `unb_is_conserved` | ok (33.0 s) | ok (17.9 s) | ok (20.4 s) | ok (16.5 s) | ok (18.6 s) |
| `usdc_is_conserved` | ok (30.7 s) | ok (16.8 s) | ok (18.0 s) | ok (15.3 s) | ok (16.6 s) |
| `coin_supply_is_fixed` | ok (60.0 s) | ok (32.2 s) | ok (33.4 s) | ok (31.7 s) | ok (32.4 s) |
| `no_holder_paid_without_checked_stake` | ok (22.9 s) | ok (12.0 s) | ok (12.6 s) | ok (11.3 s) | ok (12.3 s) |
| `the_split_adds_up_to_the_fee` | ok (22.2 s) | ok (11.9 s) | ok (12.5 s) | ok (11.0 s) | ok (12.0 s) |
| `the_lp_lock_is_never_withdrawn` | ok (23.5 s) | ok (12.5 s) | ok (13.0 s) | ok (11.7 s) | ok (13.1 s) |
| `an_exact_copy_never_launches_a_second_coin` | ok (23.7 s) | ok (12.5 s) | ok (13.3 s) | ok (12.0 s) | ok (13.0 s) |
| `a_near_copy_never_launches_a_second_coin_for_its_route` | **violation** (0.2 s) | **violation** (0.1 s) | ok (14.4 s) | **violation** (0.1 s) | **violation** (0.2 s) |
| `the_routes_first_lister_launches_its_coin` | ok (26.1 s) | ok (13.8 s) | **violation** (0.1 s) | ok (12.2 s) | ok (12.9 s) |
| `splitting_stake_never_raises_rank` | **violation** (0.3 s) | **violation** (2.8 s) | **violation** (3.6 s) | **violation** (2.3 s) | **violation** (0.5 s) |
| `security_needs_a_user_outside_the_listers_control` | **violation** (0.4 s) | **violation** (0.3 s) | **violation** (0.3 s) | **violation** (0.1 s) | **violation** (0.4 s) |
| `a_check_comes_from_another_controller` | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) |
| `dust_stake_never_takes_the_holders_pot` | **violation** (4.8 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.8 s) | **violation** (4.1 s) |
| `a_broken_route_loses_its_rank` | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) |
| `no_exit_ahead_of_a_known_break` | **violation** (0.2 s) | **violation** (0.2 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.2 s) |
| `a_snipe_pays_its_tax` | ok (12.0 s) | ok (12.7 s) | ok (12.6 s) | ok (11.4 s) | ok (12.2 s) |
| `a_bounty_whose_poster_used_the_route_pays_out` | **violation** (0.3 s) | **violation** (0.5 s) | **violation** (0.2 s) | **violation** (0.3 s) | **violation** (0.1 s) |
| `seeding_follows_holding` | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) | **violation** (0.1 s) |
| `every_curve_can_pay_its_holders` | ok (13.1 s) | ok (13.9 s) | ok (13.8 s) | ok (13.0 s) | ok (13.2 s) |
| `no_attacker_nets_usdc_beyond_honest_calls` | ok (13.2 s) | ok (14.4 s) | ok (13.7 s) | ok (13.1 s) | ok (13.3 s) |
| `no_attacker_nets_unb_from_honest_non_traders` | **violation** (9.9 s) | **violation** (0.3 s) | **violation** (7.8 s) | **violation** (1.2 s) | **violation** (2.9 s) |

`all_invariants` (the first ten together), 10,000 samples of 25 steps, seed `0x1`: ok on every switch (current 50 s, no graduation 49 s, route key 55 s, dev buy 57 s, fraud proofs 50 s, wall-clock).

The witnesses: all 21 are violated in under 7 s each at 10,000 samples of 30 steps (seed `0x7`), the dev-buy and
fraud-proof ones in their own modules. `witness_never_a_graduation` holds in `coins_no_graduation` (13.7 s), as it
should.

**What building it found in the model.** The first runs gave false findings, each fixed before the results above:
a bisection square root that overflowed the simulator's 64-bit integers; graduation that was never reached, because no
wallet held enough UNB to sell out a curve (A1 now starts with 12,000 units and U with 9,000); a refund counted as
"after use" when the poster had only paid for a call on its own entry; a dust stake flagged when it was the lister's,
which R6.9 pays the part to anyway; and the lister's bounty grant valued at half the bounty's UNB rather than at what
its coins sell for, which made selling first look like an attack.

## Findings

Each finding is a violation the simulator found, with seed `0x1` at 10,000 samples of 25 steps on `coins_current`
(or `coins_route_key` for F2). The steps given are the ones that make the violation; `quint run` with the seed prints
the full trace. Each ends with the smallest rule change that would fix it, written as a gradient of real use where one
exists. None is applied.

**F1. A near copy launches a second coin for the same route** (`a_near_copy_never_launches_a_second_coin_for_its_route`;
every switch but route key). A3 lists `b1n`, another body for L's route, and P pays for a passed call on it. A3
launches `b1n`'s coin with its own buy, and L launches `b1`'s. The route now has two curves. An exact copy can't do
this, so `coin.per-entry` holds as written. A near copy costs one changed byte, though, and its coin starts with
nothing checked, so `rank.security` ranks it low. F11 shows the near copy can still take a bounty meant for the route.
*Fix:* key the coin by route hash (the route-key switch holds this invariant), or, keeping content keys, accept it,
since a near copy's coin starts at zero security.

**F2. Keyed by route, a near copier launches the coin of a route someone else built**
(`the_routes_first_lister_launches_its_coin`; route key only). L lists `b1` at minute 0 and never launches. At minute
4,382, A1 lists `b1n` for the same route and launches route `r1`'s coin with its own tax-free buy, taking the bottom of
the curve on L's route. Every later holder of `r1`'s coin earns from L's calls, and the cheapest coins are A1's. Keying
by route trades F1 for this. *Fix:* there is no gradient for an ordering. The smallest rule is that a route coin's
own launch is open only to the route's earliest credited lister (R2.18 applied to the route), and the others list onto
its curve.

**F3. Splitting stake raises security, with only one bought record** (`splitting_stake_never_raises_rank`; every
switch). A1 buys a record in two claim batches (`qualify`: 10 counted lines over 3 routes, mostly on its own entries
priced at 1). A1 posts a 3,000-unit bounty for A3's entry `b4`, pays for a call on it, and approves it, so the coins
are staked half for A3 and half for A1, both checked. Three days later A1 counts alone. A3, with no record, counts as
the pooled identity R8.3 makes of everyone without one. The score is `(√a + √a)² = 4a`, twice what the same stake
scores in one identity. It takes one qualified identity, not many, because R8.3's pool is itself an identity. Two
records give 2×, n give about n×, and a record costs about 10 lines at whatever price the attacker sets on its own
routes (`open.coin-identity-cost`). *Fix:* drop the threshold and weight each identity by its paid record. Use
`S = (Σ_i √(s_i·r_i))² / Σ_i r_i`, where `r_i` is the USDC identity `i` paid for counted lines on other listers'
routes over the window. By Cauchy-Schwarz, `S` never exceeds the total stake, so splitting can't raise it, and it peaks
when stake sits with the identities that pay most. This removes the n× bonus for spread, which is the bonus splitting
collects.

**F4. Rank can be bought with no outside user** (`security_needs_a_user_outside_the_listers_control`; every switch).
This is the same trace as F3. `b4` has security from minute 4,380, and nobody outside the attacker ever paid for a call
on it. A bounty the attacker posted for its own entry, approved with its own call, checks both halves of the stake.
Buying rank takes three days of holding plus one self-paid line. *Fix:* the F3 weight. A self-made check then unlocks
rank only as far as its owner has paid for other listers' routes, so rank costs real spend that rises with the stake
it unlocks.

**F5. A check can come from the lister's own wallet** (`a_check_comes_from_another_controller`; every switch). A2 lists
`b4` at a price of 1, and A1 pays 10 lines on it. The line counts, since another identity served it, so A1 and A2 are
both checked. `coin.check` reads "served by another identity", and on chain an identity is a wallet (R1.14), so a
check proves only that two wallets traded a line. *Fix:* no rule on chain can tell one owner's wallets apart. Make
what a check unlocks scale with the checker's paid record (F3's `r_i`, applied to earning as well as rank), so a
self-check unlocks only what its owner has paid for.

**F6. A dust stake takes the whole holders' part** (`dust_stake_never_takes_the_holders_pot`; every switch). S launches
`b3` and P buys 361 coins, worth about 1 UNB unit (10,000 UNB), stakes half, then unstakes half of that. P is checked
from an earlier call. When U pays for a call on `b3`, P's 90 coins are the only staked, checked coins, so P takes all of
the holders' part. Pro rata to stake, the first checked staker of any size takes everything until someone joins, and
the yield on a dust stake has no bound. It is the same shape as the old dust pledge draining a fund. *Fix:* share the
holders' part over the coin's circulating supply, not over the staked coins. Holders get `part × staked ÷ circulating`
pro rata, and the lister keeps the rest. A dust stake then earns dust, and the holders' share grows as more of the
supply is staked and checked.

**F7. A broken route keeps its rank** (`a_broken_route_loses_its_rank`; every switch, including fraud proofs). A3 lists
`b1n`, L pays for a call on it (which checks A3), and A3 launches and stakes 181 coins. At minute 5,762, A3
equivocates and `b1n` stops passing. A3 never pays for a call on its own entry, so its latest call never fails, and
its stake ages into security: `b1n` still has security three days after it broke. `rank.counted-stake` drops a stake
only when that wallet pays again and fails. A payer runs its kept body free (§77), and §91 removed the re-check
(`decide.coins-keep-91`), so a staker who never calls is never dropped. Random runs reach it in about 8% of traces for
site breaks, with or without fraud proofs. *Fix:* scale each entry's security by the pass share of all paid lines on it
over the window (failed refetches and first fetches by anyone), a gradient that falls as users find the route broken.
This brings back a pass-rate input Lewis ruled out on 5 Nov ("no separate pass-rate rule"), so it is his call.

**F8. An insider leaves ahead of a break it knows of** (`no_exit_ahead_of_a_known_break`; every switch, by design). S
launches and stakes `b3`. A1 snipe-buys, learns `b3` will break in two days, and sells while S's stake stays.
`attack.coin-dump` accepts this: nothing forfeits stake (`fraud.none`), and the unstake delay slows only staked coins.
*Fix:* none that keeps `fraud.none`. A gradient delay (unstaking takes longer the larger the stake's share of the
coin's staked total) slows a whale's staked exit but not a sale of unstaked coins.

**F9. A bounty's poster uses the route and takes the bounty back** (`a_bounty_whose_poster_used_the_route_pays_out`;
every switch). A1 posts a bounty for S's site and pays for one counted, passed call on `b3`. A1 never approves, and at
the deadline the bounty returns to it. A1 keeps the body it paid for once (§77). Approval is the poster's choice
(`coin.bounty-launch`), so a bounty pays only a poster who wants to pay. This is the old design's withdrawn pledge,
back again. *Fix:* release by use, with no approval step. Each counted, passed line the poster pays on an entry of the
bounty's site releases the bounty to that entry, or split it across entries in proportion to the poster's counted
lines on each by the deadline.

**F10. A peer gains by ignoring the seeding rule** (`seeding_follows_holding`; every switch). An attacker node seeds
`b3` without holding its coin and serves U's paid line. It earns the server share (R4.3) all the same. R6.11 says
"why a peer follows it: seeding serves the entry, and serving a paid line earns the server share", but the server
share needs no coin. A peer that ignores "stops when it no longer does" earns more, so the rule fails the papers' test
for a client rule (each peer must gain by following it). *Fix:* drop the stop half of R6.11 and let serving pay the
server share on its own (R4.3 already does), or pay part of the server share to the server in proportion to the coins
it holds.

**F11. A bounty's buy on a trading coin can be front-run** (`no_attacker_nets_unb_from_honest_non_traders`; every
switch). S launches `b3` and stakes. U posts a 3,000-unit bounty for `b3`'s site. A1 and A2 buy `b3` inside the snipe
window, paying the tax. At minute 2, U, which had paid for a call on `b3`, approves, and the bounty buys 352,939
coins on the curve above the attacker's, which the attacker can now sell into. The poster's call and the bounty are
public before the buy, so anyone can buy ahead of it, and what they gain the bounty pays. Another run (seed `0x1`
before the model's grant allowance was valued at a sale) found the near copier from F1 doing it as lister: A3 launches
`b1n` low with its own buy, P's bounty for L's site approves `b1n`, and the bounty buys above A3. (The model lets a
poster approve an entry that broke after its call passed, as `coin.bounty-launch` doesn't say otherwise; that played no
part here.) The dev-buy switch makes this the normal case: listing launches the coin, so bounties buy on a trading curve.
In random runs, bounty launches fall from 5.5% of traces to 0.3%, and bounty buys on a trading coin rise from 3.3% to
7.3%. *Fix:* a bounty that finds its coin trading buys in equal slices over `rank.price_window` rather than at once (a
gradient of time), so a front-runner must hold through the window at the average price the bounty pays.

**The switches, compared.** No switch removes any finding except that the route key removes F1 and adds F2.

- *No graduation* holds the same results: no invariant here needs the pool. The pool's invariants (`the_lp_lock_is_never_withdrawn`) hold whenever it exists.
- *Route key* swaps F1 for F2.
- *Dev buy* makes F11's path twice as common and bounty launches rare.
- *Fraud proofs* change no result. A proof is the only way to zero an equivocating route's rank without its holders, but with no bond (`bond.none`) no prover gains from sending one, so a peer has no reason to prove (the papers' client-rule test again).

## Where the sources disagree

The model follows the graph first, then the fork, then #236. What each disagreement is, and what the model does:

**The graph against the fork:**

1. *A bounty for a coin that already trades.* `coin.bounty-launch` says the approval "launches the coin ... or buys on
   the curve if the coin already trades". The fork's R6.3 only has the approval launch it. The model follows the graph,
   and F11 lives on that path.
2. *Sales capped at the real reserve.* `coin.curve` says "a sale never pays out more than the curve's real reserve".
   The fork's R6.4 doesn't, and has the cap only in §102's proposals. The model caps (as #236 does).
3. *A check never lapses.* `coin.check` says so, from `decide.coins-keep-91`; the fork's R6.8 says only "recorded once".
   They agree in effect.
4. *A node trades only when its owner asks.* `coin.stake` adds this client rule; the fork doesn't have it. It isn't
   modelled: every wallet's moves here are its owner's.
5. *The pick.* `rank.pick` adds that the weighted pass rate is reported but doesn't pick and that capacity applies
   after the pick. The pick isn't modelled.

**The graph and the fork against #236** (`src/coins/` at `36a0923a6`):

6. *Expiry.* #236 has a 30-day `GRADUATION_DEADLINE`, `expire` and `redeem`. The graph (`coin.no-expiry`) and the
   fork (§103, R6.7a) have no deadline and no refund. The model has neither.
7. *Earning starts.* R6.7 and `coin.stake` say staked coins earn "from the next epoch close". #236's `CoinStakes`
   earns from the moment of staking, so a stake placed just before a claim batch takes a share of it. The model
   follows R6.7 (a lot earns from the next epoch), and `no_holder_paid_without_checked_stake` holds it.
8. *The token.* `build.oz-erc20` says OpenZeppelin's ERC-20. #236's `RouteCoin` is hand-rolled. The model's coin is
   an abstract ERC-20 with transfers.
9. *Fraud.* `fraud.none` says there are no fraud proofs. #236 keeps `RouteStakes` and its `FraudCourt`
   (`open.coin-fraud`). The model has both as a switch.
10. *Vesting.* `bond.none` says claims are paid whole. #236's `CoinSettlement` vests them 14 epochs, as the lean design
    does, and its README calls that open. The model pays them whole.
11. *The snipe tax's destination.* The graph and R6.6 send it to "the burn buffer (R4.6)", which holds USDC; the tax
    is UNB. #236 burns the UNB directly. The model burns it directly.
12. *Approval and execution.* The graph has the approval launch the coin. In #236, `named` approves on a claimed line
    that names the bounty, and `execute` (by the poster or the lister) buys later. The model does it in one step.
    Under #236, F9 has a second form: a poster who pays without naming the bounty never approves it.
13. *Stake age.* `rank.counted-stake` counts a coin "staked ... for at least" 72 hours. #236 keeps one stake-weighted
    `since` per wallet, so a top-up delays the whole stake's age. The model keeps lots, each aged on its own.
14. *Pool fees with nobody earning.* The graph says they go to staked, checked holders and is silent when there are
    none. #236 burns the UNB and leaves the coins unowned. The model holds them until someone earns.
15. *Who a counted line checks.* R6.8 says the lister is checked when "its live listing served" a line another
    identity paid. #236 checks the contributor on any counted line another identity paid, whoever served it. The
    model follows #236, since the fork's wording doesn't say who must serve.
16. *The record.* R8.3 counts "passed lines" an identity paid. #236's `_addRecord` counts only lines that count (the
    listed price, another identity serving). The model follows #236.
17. *Failed lines.* In #236, a failed line within the free-failure cap reaches the latest-call record only if someone
    submits it (`noteFailed`). The model sees every failed paid line, which makes F7 milder than it would be under #236.
18. *Graduation.* #236 tries it on the buy that fills the curve. R6.5 lets anyone graduate. The model has a separate
    `graduate` that anyone may call.
19. *The time-weighted price.* #236 uses a 3-hour snapshot ring. The model snapshots every trade.

**The fork against itself:** §101 item 3 still says "a launch that can't graduate in time refunds holders"; §103
replaced that sentence, and R6.7a follows §103. The model follows §103.

## How to run it

```sh
npm i -g @informalsystems/quint@0.33.1          # node 22; quint and node must be on PATH for the scripts
cd unbrowse-settlement

quint typecheck spec/coins/coins.qnt
spec/coins/check.sh                              # every result below, with its seed (9 minutes on a 10-core Mac)
SAMPLES=2000 STEPS=20 spec/coins/check.sh        # what CI runs (4.5 minutes on a 10-core Mac)

# one at a time
quint run --main=coins_current --invariant=all_invariants --max-samples=10000 --max-steps=25 spec/coins/coins.qnt
quint run --main=coins_current --invariant=splitting_stake_never_raises_rank --seed=0x1 \
  --max-samples=10000 --max-steps=25 spec/coins/coins.qnt                     # prints the counterexample
quint run ... --out-itf=/tmp/trace.itf.json                                   # and writes it as ITF

spec/coins/traces.sh                             # regenerates test/coins/fixtures/quint/*.json
```

## The bridge to the contracts

There is no Solidity replay yet, because #236's contracts are being rebuilt. `traces.sh` already writes the fixtures
one will run: 12 traces of 4 to 30 steps from `coins_current`, each the counterexample to one reachability witness (a
bounty launch, a bounty buying a trading coin, a snipe, a graduation, a pool trade, holders paid, a holder's claim, a
withdrawn unstake, a failed paid call, a refunded bounty), plus two random runs. Seeds are fixed and the simulator
runs on one thread, so the same Quint writes the same files; CI checks that. `itf-to-steps.mjs` flattens each state into
one step with sorted keys, which is the shape `vm.parseJson` decodes into a struct. Each step carries the action
(`kind`, `who`, `entry`, `key`, `n`, `ok`, `note`), the time in minutes, every wallet's and contract's UNB and USDC, the
touched coin's curve, pool and uncollected fees, each wallet's held, staked, unstaking and owed amounts of it, and each
entry's lister and liveness.

The replay will be #534's harness pointed at #236's contracts. #534 has `test/utils/QuintReplay.sol` and
`test/lean/QuintTraces.t.sol`, which replay `settlement.qnt` against `LeanSettlement`:

1. **A `QuintCoinsReplay` base** next to `QuintReplay.sol`. It declares a `Step` struct whose fields follow the fixture's
   keys in order, reads a fixture with `vm.readFile` and `vm.parseJson`, and maps the model's actors (L, P, U, S, A1 to
   A3, `platform`) to addresses, as `QuintReplay`'s `actor` mapping does.
2. **The deployment** is #236's order (its README, "Deploying"): `Listings`, `Domains`, `CoinStakes`, `CoinBounties`,
   `RouteCoins` with `CoinPools` at its mined hook salt over v4-core's test PoolManager (`FOUNDRY_PROFILE=v4`), then
   `CoinSettlement`. Each wallet gets the model's starting UNB and USDC, and L and S list `b1` and `b3` at price 100.
3. **Units.** The model's coin unit is 1,000 coins and its UNB unit is 10,000 UNB, so a replay at the contracts'
   18-decimal scale would round differently from the model. The rebuilt contracts should take `SUPPLY`, the held-back
   share and `VIRTUAL_UNB` as deployment immutables. The replay can then deploy them at the model's numbers and
   assert equality, as #534 asserted the split at USDC's smallest unit. The time maps as `vm.warp(t0 + 60 · minutes)`,
   and one epoch is 1,440 minutes, a day.
4. **Each step on the chain:** `launch` is `RouteCoins.launch` by the lister; `buy` and `sell` are `RouteCoins.buy` and
   `sell` with the deadline at the current time; `post` is `CoinBounties.post`; `approve` is the poster's claimed line
   naming the bounty followed by `CoinBounties.execute`; `graduate` is `RouteCoins.graduate`; `poolBuy` and `poolSell`
   are `CoinPools.swap`; `collect` is `CoinPools.collect`; `stake`, `unstake`, `withdraw` and `claim` are
   `CoinStakes`' functions; `pay` and `qualify` are vouchers signed by the payer's agent key and claimed in one
   `claimBatch`, or `noteFailed` for a failed line; `list` is a signed listing under a posted root; `transfer` is an
   ERC-20 transfer; `tick` warps. `break`, `scheduleBreak`, `seed` and `equivocate` change nothing on the chain, and only
   make later lines fail.
5. **After each step** it asserts every field of the step against the contracts, then the model's invariants on the
   contracts: UNB and USDC conserved, each coin's supply fixed, the stakes contract holding what it owes.

Where the model and #236 disagree (items 6, 7 and 10 to 14 under [disagreements](#where-the-sources-disagree)), the
replay fails at the first step that crosses one. That shows which side the rebuild moved. To confirm the replay can
fail at all, change one expected field in a fixture by hand, as #534 did.

## Gaps

- **Simulation only.** Each "holds" is 10,000 sampled runs of 25 steps per invariant per switch, not a proof. A
  violation needs a short path to be found: the attacker's `qualify` batch exists so a record of 10 lines is one step,
  and the attacker's moves are weighted in `step`. No Apalache run (no Java 17 on this machine).
- **Scale.** Amounts are a few small integers, in units of 1,000 coins and 10,000 UNB, so the rounding is the
  contracts' formulas at a coarser scale. Witness frequencies are those of a random walk, not of real use.
- **Profit is marked to an immediate sale.** `no_attacker_nets_unb_from_honest_non_traders` stops applying once any
  honest wallet chooses to trade, so it doesn't measure losses that honest traders accept.
- **Left out:** the pick (R8.4), exploration and capacity; the free-failure cap's count (every failed line is free);
  deposits, vouchers, claim windows and Merkle proofs; v4 ticks and hooks (the pool is constant-product); bounty
  matching beyond one site per route; who proves fraud and why (a proof is a free action); the website escrow paying
  out; UNB stakers and the burn's swap.
- **The holders' part is shared once per batch**, not once per line, so a batch of 10 rounds once.
- **No Solidity replay yet** ([the bridge](#the-bridge-to-the-contracts)).
