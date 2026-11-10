# The route-coin contracts, in Quint

An executable spec of the route-coin contracts (spec §101 and §103), written before the contracts are rebuilt, in
[Quint](https://github.com/informalsystems/quint) (`@informalsystems/quint` 0.33.1). It has an attacker with three
identities, and the attacks it tries are the multi-step kind that formula-level proofs miss. Four switches compare the
open choices in one spec, and one more module tries Lewis's bounty-as-dev-buy proposal. Every invariant is named, and each one
that fails is a finding about the §101 rules, kept as an expected violation. No rule was changed to make anything
pass. The rank, the bounties and seeding follow what Lewis decided on 9 November 2026 about the findings
([his decisions](#lewiss-decisions-of-9-november)).

- [The design of 10 November](#the-design-of-10-november)
- [Files](#files)
- [Sources](#sources)
- [What is modelled](#what-is-modelled)
- [Switches](#switches)
- [The invariants](#the-invariants)
- [Results](#results)
- [Lewis's decisions of 9 November](#lewiss-decisions-of-9-november)
- [Findings](#findings)
- [The attacks, step by step](#the-attacks-step-by-step)
- [Where the sources disagree](#where-the-sources-disagree)
- [How to run it](#how-to-run-it)
- [The bridge to the contracts](#the-bridge-to-the-contracts)
- [Gaps](#gaps)

## The design of 10 November

Lewis decided a run of changes on 10 November 2026, each after a Quint result. This section is the current state, and
`coins_current` is this design. The sections from [The invariants](#the-invariants) to
[The attacks, step by step](#the-attacks-step-by-step) still describe the first round of 9 November and have not been
rewritten: where they disagree with this section or with `coins.qnt`, this section and the spec are right.

| Decision | Lewis's words | In the spec |
|---|---|---|
| The first fetch buys the coin | "yes first fetch buys the coin. lets do that" | `FETCH_BUYS`: the contributor share of a paid line is swapped to UNB and buys the entry's coin for the payer, on the curve or in the pool. The lister cut and the platform's cut of that share are gone |
| A fetch pays the stake before it, then buys | "pay stakers in usdc AND buy the coin? whats a clean design", then "i loike the design yes" | `FETCH_PAYS`: every coin of the fixed supply earns the same part of the contributor share. Staked, checked coins staked before this epoch are paid their part in USDC; the part of every other coin buys the coin for the payer. No lister cut: the lister earns as a staker |
| What a fetch buys is staked for the payer | "okay lets go with that" (the session's proposal that every user be a staker) | `FETCH_STAKES`: staked at once with a day's exit delay. Its stake counts while its own latest call passed (`rank.counted-stake`) and stops the moment one fails |
| No identity weight | the same answer | `NO_WEIGHT`: `Q` is the last-out value of the counted stake, whoever holds it. `coins_weighted` keeps the 9 Nov weight for comparison |
| A bounty is a limit order | "3 is good" | `BOUNTY_LIMIT`: the poster names the most it pays per coin; a buy above that doesn't fill. The opt-in and the locked launch coins go |
| Stakers choose their exit delay | "3 is good" | `CHOSEN_EXIT`: a lot counts in rank by delay/(delay + the median delay), from the moment it is staked. The fixed 24-hour unstake and the 72-hour stake age go |
| A one-day price average | "3 is good" | `RANK_WINDOW` is 1,440 minutes |
| The market cap stays, with no payout factor and no clock | "market cap allows us to know if a route is still preferred and alive"; "we dont need to recheck the verifiers job implicitly is to do that" | `S = √(Q · M)`, `M` the fixed supply at the time-weighted price |
| A coin per body | "we do need coin to follow the hash so that the self repairing bit works by natural selection" | `KEY_BY_ROUTE` stays off: a fix is a new entry with its own coin, and the two compete |
| The bounty's release by use is capped at 5% | "lets do 15.5" on the 55/30/5/5/5 split, then "ok drop it" once 65/30/5 left only the burn unrecoverable | shares follow the USDC the lines paid, at most the burn's part of it (`USE_MATCH`) |
| Small networks | "small network is fine" | no longer needed for the rank: nothing reads the network's median record |

`coins_before` is the release candidate before the second round (the 9 Nov split, the opt-in, fixed delays, the 72-hour
average, the weight), and the 21 scenario tests of the first round are stated for it.

**What the scenarios show** (`coins_current`; rank in thousandths of a UNB unit):

| Scenario | Result |
|---|---|
| Three more wallets fetch a route (`use_report`) | each fetch lifts rank 9 to 11% (811,638 to 1,072,224); the lister's coins go from 303 to 337 in value; each later user gets fewer coins for the same fee |
| A quiet working route | rank unchanged a day and three more days later |
| A route breaks and its four users' calls fail, nobody sells (`selection_report`) | −22% (1,072,224 to 832,945): the users' stake stops counting; the lister who stays keeps the rest |
| A fix is listed with 30 staked and the same four users fetch it | 0, then 370,079, 492,579, 598,695 and 696,260, against the broken route's 832,945. Two more fetches cross it (below) |
| The same with fetched coins left unstaked (`coins_fetch_unstaked`) | the broken route loses 8%, and the fix stalls: 206,710 after one fetch, 219,345 after four |
| A lister launches ahead of a 3,000 bounty (`limit_report`) | with no limit it nets 2,337; with a limit of twice the opening price nothing fills, the poster keeps 3,000 and the lister loses 14 |
| The same stake with an exit of an hour, a day, a week (`exit_report`) | 394,994, 811,638, 1,018,403 |
| An unstaked buy of 3,000, held a day (`day_pump_report`) | +88% while held, back to where it was a day after it sells, for 61 in fees |
| 100 wash lines against buying and staking the same coins (`wash_or_buy_report`) | the wash ranks 8% lower; it spends 10,000 USDC units for coins worth 5,965, the buy 6,500 UNB units for coins worth 6,369 |
| A rival's 900 wash lines in a network of 10 | no effect (with the weight on, `coins_weighted_small`: −95%) |

What this accepts, and what is still open:

- **Rank is capital that users and backers have staked.** With no weight, a lister's own stake counts like anyone's
  once one of its wallets has fetched the entry (F4 and F5 stand).
- **A broken route keeps the rank of holders who neither call nor sell.** Its users' share goes as their calls fail.
- **Money held in the coin lifts rank for as long as it is held**, staked or not, through the market cap.
- **A limit protects only a poster who sets one.**
- **Release by use releases little** (5% of what the lines paid); a poster's confirmation releases the rest.
- **The fee split** is the graph's (`decide.one-part-to-stake`, Lewis, 10 November): the route 65%, the site 30%, the
  burn 5%, nothing to a server or the platform. The route's 65% is paid to earlier stake and buys the coin
  (`FETCH_PAYS`). This spec ran the earlier 55/30/5/5/5 until late on 10 November; every figure below is on 65/30/5.
- **UNB's price is a pool's.** The "swap" account is a constant-product UNB/USDC pool that opens at one USDC unit per
  UNB unit. A fetch's buy moves it, honest wallets trade in it in the random runs, and `the_swap_pool_never_loses` is an
  invariant. One model fetch is still about a fifth of the lister's launch buy: read the directions, not the sizes.
- **The release cap is 5%.** It was 15.5%, the platform's and the burn's part of the old split. Under 65/30/5 a washer
  that owns the site and the stake loses only the burn's 5%, so Lewis dropped the cap to match ("ok drop it").
- **`a_stake_never_lowers_rank`** holds to within 3 thousandths of a UNB unit, the rounding of two floored quotes.
- **`a_sale_never_raises_rank`** holds to a stated bound: a sale to the curve lifts collateral by no more than rounding
  (one unit the curve keeps from the floored payout), and a sale in the pool by no more than that plus the worth of
  the fee coins it leaves with the position. The market cap never rises on a sale.

`all_invariants` is twenty invariants. There are 42 scenario tests: the 21 of the first round on `coins_before`, and
21 (`n_`) on `coins_current`, `coins_small_net`, `coins_weighted`, `coins_bounty_dev_buy` and `coins_all_buy` (the
design with the whole share buying).

### The fix overtakes the broken route

`n_the_fix_overtakes_the_broken_route`: b1 is backed by its lister's 300 and four users, and breaks. The users' calls
fail and nobody sells. A fix launches with 30 and is fetched by the four users in turn (with no identity weight a fifth
user's fetch counts as the first user's second does, so four wallets stand for any number).

| Fetches of the fix | 0 | 4 | 5 | 6 | 7 | 8 | 16 |
|---|---|---|---|---|---|---|---|
| Fix's rank as a share of the broken route's | 0% | 84% | 95% | 105% | 116% | 126% | 206% |

The sixth fetch crosses, and the eighth is ahead with the fetches a day apart. The count is this scenario's: it moves
with how much the stayer holds against the size of a fetch.

### A fetch pays the stake before it, then buys (`FETCH_PAYS`)

Lewis asked on 10 November for a clean way to pay stakers in USDC and buy the coin, and took this one ("i loike the
design yes"). `coins_current` has it on; `coins_all_buy` is the design with the whole share buying. Every coin of the
fixed supply earns the same part of the route's share of a paid line. Staked, checked coins that were staked before
this epoch are paid their part in USDC. The part of every other coin (unsold on the curve, held unstaked, staked too
recently) buys the coin for the payer, staked as before. It sets no new number: the split is the staked part of the
supply.

| Fetches so far, one a day | 1 | 4 | 16 | 48 |
|---|---|---|---|---|
| Supply staked | 3% | 9% | 25% | 45% |
| Of the next fetch's share of 65: paid to stakers in USDC | 2 | 5 | 16 | 29 |
| Coins the next fetch buys | 20,393 | 17,349 | 9,757 | 4,043 |

| Test | What it shows |
|---|---|
| `n_a_fetch_pays_those_before_it_and_not_its_payer` | Of a ten-line fetch's share of 650, the lister's stake is paid 63 and the payer nothing; the next fetch pays that payer 90 and 165 in all |
| `n_a_broken_route_pays_its_stakers_nothing` | After the break ten failed lines pay no staker and cost the caller nothing |
| `n_a_wash_gets_back_only_its_part_of_the_supply` | A washer holding 11% of the supply staked pays 10,000 and gets 755 back as a staker and coins worth 5,308: it loses 3,937, the site's and the burn's shares and the price it moved |
| `n_a_majority_holder_buys_rank_and_nothing_else` | A holder staking 3,000 on a rival route (ten times the lister's stake) outranks it about six to one. When its route breaks, the callers it draws lose nothing, it earns nothing, and its 3,000 sells for 2,986 |
| `n_use_lifts_unb_and_a_dearer_unb_buys_less_coin` | 100 paid lines (6,500 into a pool of 100,000) lift UNB's price 13%. With UNB at 2.25 the same lines buy 30% fewer coins and leave the rank at 42% |

The majority holder is the accepted cost of a rank with no identity weight: rank is what is locked. What the model
shows is that the rank is all it buys.

### The pick, and buying rank on a working copy (finding F18)

The pick (`rank.pick`, R3.4) is an action in the random runs (`pickPay`): an honest payer new to a route calls the
entry its draw gives it, in proportion to rank, with a 5% exploration share for entries with no rank yet, and picks
again after a failed call. `the_pick_follows_rank_outside_its_exploration_share` is an invariant, and three witnesses
show the rank pick, the exploration pick and the retry are reached. Honest payers pay an entry once, as before.

The scenarios read the pick as its expected value: of ten paid lines a day for the route, each entry gets its share by
rank that day. b1 is the base case (the lister's 300 staked, one user). A1 has `x` UNB and either lists a working near
copy b1n, launches it with `x` and stakes (one line from S checks it), or pays one line on b1, buys `x` of b1's coin
and stakes that. After 16 days (160 lines), worth gained over doing nothing (A1's idle UNB gains 1,249 as use lifts
UNB's price), in USDC units:

| A1's `x` | A1 copying | A1 backing b1 | Lister, A1 copying | Lister, A1 backing | Copy's lines of 160 |
|---|---|---|---|---|---|
| nothing | | | 2,447 | 2,447 | 0 |
| 30 (a tenth of the lister's stake) | 386 | 664 | 1,779 | 2,455 | 49 |
| 300 | 1,336 | 2,213 | 1,528 | 2,490 | 66 |
| 1,000 | 3,537 | 4,539 | 1,083 | 2,591 | 95 |
| 10,000 | 7,998 | 4,422 | 315 | 6,619 | 141 |

Up to about three times the lister's stake, backing the original pays its backer more than copying, and the lister
gains (`n_backing_a_working_route_pays_more_than_copying_it`). Far above it copying wins
(`n_open_a_copy_with_thirty_times_the_stake_beats_backing`; with ten times the stake, over 48 days, copying earns
18,087 against 15,914): buying that much of the original climbs its curve, while a copy starts a curve of its own from
the bottom. Users are served either way and lose nothing; the loser is the first lister, who keeps about an eighth of
its income against the largest copier. A copy and a fix are the same act (a new body with its own coin), so a rule
against one is a rule against the other. Lewis accepted it as competition on 10 November (graph
`decide.capital-copy-accepted`): nothing in the design stops it. The test keeps its `n_open_` name.

## Files

| File | What |
|---|---|
| [`coins.qnt`](coins.qnt) | module `coins`: the coins, their curves and pools, staking, checks, paid calls and their split, bounties, the rank, seeding, the attacker's moves, every invariant and the `witness_never_*` reachability witnesses. Variant modules at the end, one per switch: `coins_current`, `coins_no_graduation`, `coins_route_key`, `coins_dev_buy`, `coins_fraud_proofs`, and the proposal `coins_bounty_dev_buy`. Ten `run` scenario tests (`quint test`) with the `*_report` vals that hold their numbers |
| [`check.sh`](check.sh) | runs every result below with its seed and prints one line each; exits non-zero on any unexpected result |
| [`traces.sh`](traces.sh), [`itf-to-steps.mjs`](itf-to-steps.mjs) | write the trace fixtures under `test/coins/fixtures/quint/` that a Foundry replay will run |
| [`violations.sh`](violations.sh), [`violations/`](violations) | the shortest counterexample the simulator finds for each finding, in the same step format plus a `broken` field naming the invariant on the step where it fails |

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
- **Bounty** (`coin.bounty-launch`, as Lewis set it on 9 Nov). Anyone posts UNB for a site.
  - The poster may release it early by confirming an entry, after its own passed, paid call on that entry.
  - At the deadline it is released by use: each counted paid line on a listed entry of the site since posting, from
    any wallet, releases its share to that entry, and the poster takes back only what nobody used.
  - A release first buys the lister's own launch coins at the lister's cost, if the lister opted in to bounties at
    launch. Then it launches the coin with the rest as its first buy, or buys on the curve or in the pool.
  - Half the coins are staked for the lister and half for the poster. A confirmation also counts both as checked.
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
- **The rank** (`rank.security`, `rank.counted-stake`, as Lewis set it on 9 Nov):
  `S = √(Q·M) · p/(p + m_p)` with `Q = (Σ_i √(v_i · w_i/(w_i + m)))²`.
  - `v_i` is identity `i`'s share of the counted stake's collateral. Counted stake is staked, checked, at least 72
    hours old, and its wallet's latest paid call on the entry passed. The collateral is valued at the lower of the
    time-weighted price and the last-out value.
  - `w_i` is the identity's weight: the USDC it paid for counted lines on entries other wallets list over 30 days,
    plus its ERC-8004 reputation. `m` is the network's mean paid record.
  - `M` is the time-weighted market cap.
  - `p` is what the entry paid its holders over the window, and `m_p` the mean of that over the entries for its
    route.
  - An entry whose listing has ended has no security.
- **Reputation** (Arc's ReputationRegistry). Any wallet rates another 0 to 100. A rating is worth its writer's paid
  record split evenly over everyone the writer rated.
- **Seeding** (Lewis, 9 Nov: "is just natural not enforced"). Ordinary client behaviour, not a rule: any client seeds
  what it likes. Anyone who listed a body, and its seeders, can serve it.

**The attacker's moves:** dust buys (2 UNB units), dust launches and dust bounties; posting a bounty and listing the
entry it approves; exact and near copies; buy and sell round trips (wash trades) and calls on its own entries (wash
calls); moving coins and UNB between its wallets (Sybil splits); `qualify`, which buys a paid record in one claim
batch of 10 lines over 3 routes; Sybil feedback, its wallets rating each other; buying and staking a rival's coin
(buying rank); pumping a coin's price; buying inside the snipe window; `scheduleBreak` followed by selling or
unstaking before the break; `equivocate`, serving bytes other than its listing names; launching ahead of a bounty; and
seeding without holding.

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

One more module has a proposal on (`BOUNTY_DEV_BUY`) and the rest as in `coins_current`:

| Module | Proposal |
|---|---|
| `coins_bounty_dev_buy` | Lewis, 9 Nov: "can bounty be dev buy level? -sorta like a credit based". While an open bounty names a site, its entries' coins launch only through it, as a tax-free first buy at the curve's floor, split 50/50 between lister and poster; a lister with no bounty launches itself as now. A bounty for a coin that already trades buys at market (the slicing is dropped) |

## The invariants

Each invariant cites its graph nodes in `coins.qnt`. The fourteen in `all_invariants` hold on every module. The rest
are findings: each fails as stated, kept as an expected violation, or holds only in the module named.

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
| `splitting_stake_never_raises_rank` | `rank.security` | an entry scores no more with the attacker's stake split across its wallets than with the same stake and those wallets' weights in one | holds (was F3) |
| `security_never_exceeds_its_backing` | `rank.security`, `open.rank-twap-cap` | `S² ≤ collateral × market cap`: no weight, reputation or split buys rank past the money behind it | holds |
| `sybil_feedback_never_beats_paying` | ERC-8004 reputation | no writer hands out more weight than its own paid record, and the attacker's wallets give each other at most what they paid | holds |
| `a_sale_never_raises_rank` | `rank.security` | no sale raises any entry's security | holds |
| `a_near_copy_never_launches_a_second_coin_for_its_route` | `attack.coin-copy`, `open.coin-key` | at most one coin per route | **fails** unless keyed by route (F1) |
| `the_routes_first_lister_launches_its_coin` | `attack.coin-front-run`, R2.18 | a route's coin is launched for the entry listed first for that route | **fails** when keyed by route (F2) |
| `security_needs_a_user_outside_the_listers_control` | `coin.check`, `attack.coin-bought-rank` | an entry with security has a paying user its lister doesn't control | **fails** (F4) |
| `a_check_comes_from_another_controller` | `coin.check` | every check comes from a payer and a server or lister of different owners | **fails** (F5) |
| `dust_stake_never_takes_the_holders_pot` | `coin.split` | a stake worth at most 20,000 UNB, not the lister's, never takes half or more of a line's holders' part | **fails** (F6) |
| `a_broken_route_loses_its_rank` | `rank.counted-stake`, `attack.coin-stale` | an epoch after a route breaks, its security is zero, whether or not anyone sells | **fails** (F7; no longer the design's claim) |
| `a_stake_never_lowers_rank` | `rank.security` | an entry scores at least what its honest stakers alone would | **fails** (F12) |
| `a_stayer_cant_keep_a_broken_route_on_top` | `rank.security` | three days after a break, a broken entry doesn't outrank a working one for the same route | unreached by sampling; **fails** in the scenario (F13) |
| `no_exit_ahead_of_a_known_break` | `attack.coin-dump` | nobody sells or unstakes ahead of a break it knows of while honest holders stay staked | **fails**, by design (F8) |
| `a_bounty_whose_poster_used_the_route_pays_out` | `coin.bounty-launch`, `assume.pay-once` | a bounty whose poster's owner made a counted call on another owner's entry of its site after posting isn't refunded | **fails** on every module, the lock too (F9) |
| `a_bounty_its_poster_called_is_never_withdrawn` | `coin.bounty-launch` | the same, for the poster's own wallet | **fails**; holds in `coins_bounty_lock` (F9) |
| `no_attacker_nets_unb_from_honest_non_traders` | `coin.bounty-launch`, `coin.curve` | until an honest wallet chooses to trade, the attacker's UNB, marked to what it could sell for, is at most its start plus the lister's half of honest bounties it was granted | **fails** on every module (F11) |

The `witness_never_*` vals each say a path is never taken, and `check.sh` shows each is violated, so each path is
reached:

- launching: a launch, a bounty launch, a bounty buying a trading coin, a bounty slice (in `coins_bounty_dev_buy`), a
  dev buy (in `coins_dev_buy`);
- trading: a snipe, a sale, a graduation, a pool trade, pool fees collected;
- earning: holders paid, a holder's claim, a withdrawn unstake, a failed paid call;
- rank: counted security, one and two attacker wallets with weight, Sybil feedback that counts, a sale lowering a
  broken route's rank;
- copies and bounties: an exact copy, a near copy's coin, a refunded bounty, a used bounty past its deadline (in
  `coins_bounty_lock`);
- breaks and fraud: a fraud proof (in `coins_fraud_proofs`), a known break landing.

Three stay unreached by design or by limit. There is no graduation in `coins_no_graduation` and no fraud proof in
`coins_current`. Sampling also never reaches a broken entry ranked beside a working one for the same route within 30
steps, so `a_stayer_cant_keep_a_broken_route_on_top` holds there for nothing, and its scenario test is the evidence.

## Results

`check.sh` on a 10-core Mac, simulator backend rust, Quint 0.33.1: every result below in 33 minutes (1,983 s), with no
unexpected result. Times are wall-clock per `quint run`, including start-up, while other work shared the machine, so
they are slower than the first round's. `all_invariants` is the fourteen invariants that hold, together, at 10,000
samples of 25 steps (seed `0x1`). Each other row is one run per module at the same size; a violation stops its run.

| Invariant | current | no graduation | route key | dev buy | fraud proofs | bounty lock | bounty dev buy |
|---|---|---|---|---|---|---|---|
| `all_invariants` | ok (102 s) | ok (93 s) | ok (97 s) | ok (106 s) | ok (91 s) | ok (114 s) | ok (184 s) |
| `a_near_copy_never_launches_a_second_coin_for_its_route` | **violation** (6 s) | **violation** (5 s) | ok (40 s) | **violation** (10 s) | **violation** (9 s) | **violation** (7 s) | **violation** (24 s) |
| `the_routes_first_lister_launches_its_coin` | ok (47 s) | ok (32 s) | **violation** (6 s) | ok (59 s) | ok (49 s) | ok (60 s) | ok (69 s) |
| `security_needs_a_user_outside_the_listers_control` | **violation** (8 s) | **violation** (8 s) | **violation** (9 s) | **violation** (6 s) | **violation** (7 s) | **violation** (14 s) | **violation** (13 s) |
| `a_check_comes_from_another_controller` | **violation** (8 s) | **violation** (8 s) | **violation** (8 s) | **violation** (8 s) | **violation** (7 s) | **violation** (7 s) | **violation** (6 s) |
| `dust_stake_never_takes_the_holders_pot` | **violation** (16 s) | **violation** (20 s) | **violation** (6 s) | **violation** (6 s) | **violation** (4 s) | **violation** (10 s) | **violation** (7 s) |
| `a_broken_route_loses_its_rank` | **violation** (4 s) | **violation** (4 s) | **violation** (5 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) |
| `a_stake_never_lowers_rank` | **violation** (12 s) | **violation** (13 s) | **violation** (26 s) | **violation** (29 s) | **violation** (43 s) | **violation** (12 s) | **violation** (14 s) |
| `no_exit_ahead_of_a_known_break` | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) | **violation** (4 s) |
| `a_bounty_whose_poster_used_the_route_pays_out` | **violation** (4 s) | **violation** (5 s) | **violation** (4 s) | **violation** (4 s) | **violation** (5 s) | **violation** (4 s) | **violation** (5 s) |
| `a_bounty_its_poster_called_is_never_withdrawn` | **violation** (5 s) | **violation** (4 s) | **violation** (5 s) | **violation** (7 s) | **violation** (6 s) | ok (25 s) | **violation** (5 s) |
| `no_attacker_nets_unb_from_honest_non_traders` | **violation** (30 s) | **violation** (8 s) | **violation** (4 s) | **violation** (5 s) | **violation** (4 s) | **violation** (29 s) | **violation** (10 s) |

The witnesses: all 25 that should be reached are, at 10,000 samples of 30 steps (seed `0x7`, 3 to 10 s each), each in
the module that has its path. `witness_never_a_graduation` holds in `coins_no_graduation`, `witness_never_a_fraud_proof`
in `coins_current`, and `witness_never_a_broken_route_ranked_beside_a_working_one` everywhere (see F13).

The scenario tests: all seven pass in `coins_current` and in `coins_bounty_dev_buy` (`quint test`, 5 s). Their numbers
are under [findings](#findings).

**What building it found in the model.** The first round's runs gave false findings, each fixed before any result
here:

- a bisection square root that overflowed the simulator's 64-bit integers;
- graduation was never reached, because no wallet held enough UNB to sell out a curve (A1 now starts with 12,000 units
  and U with 9,000);
- a refund was counted as "after use" when the poster had only paid for a call on its own entry;
- a dust stake was flagged when it was the lister's, which R6.9 pays the part to anyway;
- the lister's bounty grant was valued at half the bounty's UNB rather than at what its coins sell for, which made
  selling first look like an attack.

In this round, `splitting_stake_never_raises_rank` first failed because the merged identity carried the weight of
attacker wallets with no stake on the entry. The comparison now adds only the weights of wallets that hold counted
stake, which is what splitting stake means. Moving weight onto a stakeless wallet is F12.

## Lewis's decisions of 9 November

Lewis decided findings 3 to 5, 7, 9 and 10 on 9 November 2026 and asked for one proposal. The spec carries his
decisions; findings 1, 6, 8 and 11 are unchanged.

- **The rank** (findings 3 to 5 and 7): "weigh it also against erc 8004 reputation for the wallet", "broken route loses
  its rank because collateral for staking drops as with market cap", then "rank weight + market cap and collaterized
  stake". R8.3's threshold and its pool of unrecorded identities are gone. The rank combines three things:
  - the identity weight `w_i`: USDC paid for counted lines on other wallets' entries over 30 days, plus ERC-8004
    reputation;
  - collateralised stake `v_i`: counted coins at the lower of the time-weighted price and what selling them now
    returns (the cap in `open.rank-twap-cap`);
  - the time-weighted market cap `M`.

  The model takes `S = √(Q·M)`, with `Q = (Σ_i √(v_i·w_i))² / Σ_i w_i`. The geometric mean is the simplest gradient
  that needs all three: no weight, no collateral or no market means no rank. It is of degree 1 in capital, so
  doubling every holding doubles `S` instead of squaring it, as a plain product would. And it keeps `Q`'s guarantees,
  because `M` doesn't depend on who holds what: by Cauchy-Schwarz, `Q` is at most the collateral, so splitting stake or
  moving weight can't raise it. No pass-rate input is added.
- **Reputation's weight.** Of the two versions the brief allowed, the model weights each rating by its writer's paid
  record, split evenly over everyone that writer has rated. It doesn't count only feedback from wallets with a
  record, because that is a threshold, and a wallet that paid once could then rate a thousand Sybils at full weight.
  With the split, a writer hands out at most its own record however many wallets it rates, and a wallet that paid
  nothing gives nothing (`sybil_feedback_never_beats_paying`). One paid USDC can count twice, once for its payer and
  once for whoever the payer rates, and `security_never_exceeds_its_backing` caps what that buys.
- **Bounty release** (finding 9): "make it require own paid call release it only upon confirmation to buy it". The
  model already worked this way: only the poster's confirmation releases a bounty, and confirming needs its own
  passed, paid call on that entry. The proposed lock is `coins_bounty_lock`.
- **The bounty as the dev buy** (a proposal): `coins_bounty_dev_buy`.
- **Seeding** (finding 10): "is just natural not enforced". R6.11's rule is out of the model, and
  `seeding_follows_holding` is dropped.

## Findings

Each finding is a violation the simulator found, with seed `0x1` at 10,000 samples of 25 steps on `coins_current`
(or the module named), or a scenario test's numbers. `quint run` with the seed prints the full trace. Each ends with
the smallest rule change that would fix it, written as a gradient of real use where one exists. None is applied.

Scenario numbers are security in thousandths of a UNB unit (1 = 10 UNB) and UNB in units of 10,000. The baseline
`scBase` is L's `b1`, launched with 300 and staked, plus U's 3,000 bought and staked; U pays for a call and rates L
100. Its security is 4,424,554, about 44M UNB.

**F1. A near copy launches a second coin for the same route** (`a_near_copy_never_launches_a_second_coin_for_its_route`;
every module but route key). A3 lists `b1n`, another body for L's route, and P pays for a passed call on it. A3
launches `b1n`'s coin with its own buy, and L launches `b1`'s, so the route now has two curves. An exact copy can't do
this. A near copy costs one changed byte. *Fix:* key the coin by route hash (the route-key switch holds this), or
accept it, since a near copy's coin starts with nothing counted.

**F2. Keyed by route, a near copier launches the coin of a route someone else built**
(`the_routes_first_lister_launches_its_coin`; route key only). L lists `b1` at minute 0 and never launches. A1 lists
`b1n` for the same route at minute 4,382 and launches route `r1`'s coin with its own tax-free buy. *Fix:* no gradient
fixes an ordering. The smallest rule is that only the route's earliest credited lister (R2.18 applied to the route) may
launch a route coin.

**F3 now holds.** `splitting_stake_never_raises_rank` holds on every module: by Cauchy-Schwarz, stake split across
identities can't score more than the same stake and weight in one.

**F4. Rank can be backed by the lister's own identities** (`security_needs_a_user_outside_the_listers_control`; every
module; still fails). A bounty the attacker posts for its own entry, confirmed with its own call, checks both halves of
the stake. Nothing about checks changed. What this buys is now bounded by `security_never_exceeds_its_backing`: a
self-backed entry ranks at most at the geometric mean of its stakers' collateral and its coin's market cap, which is
money the attacker holds in the coin. *Fix:* as F12's, so weight from self-paid records counts against a network-wide
mean.

**F5. A check can come from the lister's own wallet** (`a_check_comes_from_another_controller`; every module; still
fails). "Another identity" is another wallet (R1.14), so two wallets of one owner check each other. It no longer buys a
rank bonus. It still unlocks earning on the owner's own entry, which pays the owner anyway. *Fix:* none on chain can
tell one owner's wallets apart; F12's fix keeps what a check unlocks tied to paid use.

**F6. A dust stake takes the whole holders' part** (`dust_stake_never_takes_the_holders_pot`; every module; undecided).
The first staked, checked wallet of any size takes all of a line's holders' part. *Fix:* share the holders' part over
circulating supply, so holders get `part × staked ÷ circulating` and the lister keeps the rest.

**F7 under collateral.** The strict `a_broken_route_loses_its_rank` (no security an epoch after a break, sold or not)
still fails, and it is no longer the design's claim. Lewis's claim holds. `a_sale_never_raises_rank` holds on every
module, and in the scenario `broken_route_rank_falls_once_holders_sell`:

| Step | `b1`'s security | Change |
|---|---|---|
| before the break | 4,424,554 | |
| just after the break | 4,424,554 | unchanged |
| U unstakes, waits the day and sells | 591,851 | −87%, at once (the collateral cap falls with the curve's UNB) |
| three days later | 311,413 | −93% (the market cap's time-weighted price follows) |

What is left is L, who never sold and still has 297,088 of collateral at risk.

**F8. An insider leaves ahead of a break it knows of** (`no_exit_ahead_of_a_known_break`; by design, undecided).
Nothing fixes it while nothing forfeits stake.

**F9. A bounty's poster uses the route and takes the bounty back** (`a_bounty_whose_poster_used_the_route_pays_out`;
every module). Lewis's rule is that only the poster's confirmation, after its own passed paid call, releases a bounty.
The model already worked this way, and the hole is still there: the poster calls the route, never confirms, and takes
the bounty back at the deadline.

The proposed lock (`coins_bounty_lock`) closes it for the poster's own wallet: once that wallet's paid call on another
wallet's listed entry of the site passes, the bounty can't be withdrawn, only confirmed or left. Leaving it costs the
poster the whole bounty, so confirming is its better move. `a_bounty_its_poster_called_is_never_withdrawn` holds there
(12 s, 10,000 samples).

It doesn't close it for an owner with two wallets, and that is a new finding. A2 posts a bounty for S's site, A1 (the
same owner) calls S's route, and A2 withdraws at the deadline, because the contract sees no call from A2.
*Fix, a gradient of real use:* release the bounty by use, not by the poster's choice. Every counted paid line on an
entry of the site, from any wallet after posting, releases a share of the bounty to that entry, in proportion to the
lines by the deadline. The poster can then take back only what nobody used.

**F10 is gone:** seeding is no longer a rule.

**F11. A bounty's buy on a trading coin can be front-run** (`no_attacker_nets_unb_from_honest_non_traders`; every
module, the dev-buy proposal too). In the scenario `a_lister_launching_ahead_of_a_bounty_sells_into_it`, A1 lists
`b1n` and launches it with 3,000 of its own. P then posts 3,000 for the site, pays for a call and confirms. Once the
bounty has bought, A1 sells everything and nets 2,284 units (about 22.8M UNB, 76% on its 3,000). The profit is the same
whether the bounty buys at once (as chosen) or in six slices over three days (the dev-buy proposal). Slicing spreads the
bounty's price impact over time but not its size, and a front-runner only has to hold through the slices.

**The bounty as the dev buy** (`coins_bounty_dev_buy`, Lewis's proposal):

- *First launches: the front-run is gone.* While an open bounty names the site, the lister can't launch (the test
  `an_open_bounty_holds_the_launch`). The bounty's confirmation is the launch, at the curve's floor and tax-free, so no
  coin exists for anyone to buy ahead of it. The lister gets 270,242 staked coins from the bounty, against 90,685 when
  the bounty buys an already-trading coin.
- *A coin that already trades:* the bounty buys at market in six slices over 72 hours (`witness_never_a_bounty_slice`
  is reached). As above, slicing doesn't stop a front-runner who holds through it.
- *The dodge works.* The rule binds only while a bounty is open, so a lister that launches before the bounty is posted
  (by watching for it, or by launching at listing) leaves the bounty to buy a trading coin, and sells into it: the
  76% above. The random runs find the same (`no_attacker_nets_unb_from_honest_non_traders` fails in
  `coins_bounty_dev_buy`).

*Fix:* a bounty confirmed for a coin its lister launched first buys the lister's own launch coins first, at the
lister's cost, and only then the curve. The lister then can't profit from the bounty's price impact, so launching first
gains it nothing over waiting. This is a rule, not a gradient. No gradient found removes a front-run on a known buy.

**F12. A heavy-weight dust stake drags a rival's rank down** (`a_stake_never_lowers_rank`; every module). `Q` divides by
the stakers' total weight, so an identity with a big weight and a small stake pulls the entry down toward its own
collateral. In `a_heavy_dust_stake_drags_a_rival_down`, A1 pays for 20 lines on S's `b3` (a 2,100-USDC-unit record,
about 20 times an honest payer's), pays for one call on `b1` to be checked, and stakes 2 UNB units of `b1`. Three days
later, `b1`'s security has fallen from 4,424,554 to 1,359,407, down 69%, under a stake whose collateral is 988.
*Fix:* make each identity's term grow with its own weight without shrinking anyone else's:
`Q = Σ_i v_i · w_i / (w_i + m)`, where `m` is the mean paid record of every wallet that has one over the window, a
network-wide figure. Adding stake then only adds a non-negative term, splitting still can't raise `Q`, `Q` stays below
the collateral, and the weight stays a gradient.

**F13. One big holder buys rank alone, and a stayer keeps a broken route on top** (`one_big_holder_buys_rank_alone`,
`a_stayer_keeps_a_broken_route_on_top`; `a_stayer_cant_keep_a_broken_route_on_top` fails in the scenario).

- *The big holder.* A1 lists `b1n` for `b1`'s route, launches it with 3,300 UNB units, the same capital L and U hold
  between them, and stakes it all. A2 pays 100 USDC units for one call and rates A1 100. Three days on, A1 alone scores
  4,721,694 against the broad route's 4,424,554. One identity's weight cancels out of `Q`
  (`(√(v·w))² / w = v`), so one holder with any weight at all counts its whole collateral, and with `M` from its own
  coins it does better than two independent holders.
- *The stayer.* `b1n` then breaks and A1 never sells. Three days later it still scores 4,721,694, above the working
  `b1`. Collateral is what the stake would sell for, and a holder who doesn't sell keeps it all. A1 gives up only the
  yield, since a broken route pays nothing.

*Fix:* F12's `Q` makes weight count for a lone holder too (it scores `v·w/(w + m)`, not `v`). To make breadth beat
one holder, restore R8.1's concentration term on that weighted collateral: `Q = (Σ_i √(v_i · w_i/(w_i + m)))²`. Each
extra identity's bonus then costs a paid record comparable to the network mean. For the stayer, multiply `S` by
`p/(p + m_p)`, where `p` is what the entry paid its holders over the window and `m_p` the same mean over entries for
the intent. A broken route earns nothing, so its rank falls within one window whether or not anyone sells. This brings
use back into the rank, though not as a pass rate, so it is Lewis's call.

**F14. A market-cap pump buys rank while its capital sits in the coin** (`a_pump_buys_rank_only_while_its_capital_is_held`).
A1 stakes nothing and buys 3,000 of `b1`:

| Step | `b1`'s security | Change |
|---|---|---|
| before | 4,424,554 | |
| at the buy | 6,646,168 | +50% at once (the collateral cap rises with the pumper's UNB in the curve) |
| held an hour | 6,700,060 | +51% |
| held three days | 9,795,856 | +121% (the market cap's time-weighted price catches up: 6.8M to 19.2M) |
| just after selling | 6,521,941 | |
| three days later | 4,425,277 | back to the start |

The round trip costs A1 61 units, its two 1% fees, however long it holds. Wash trading does nothing: five instant round
trips cost 303 and move the rank 0.03%, because the time-weighted price never sees them. A pump has to hold its
capital to lift rank, which is what the market-cap term means to reward. The collateral cap is the part that moves at
once, because it counts the pumper's UNB as money the stakers could sell into. *Fix:* value staked coins as the last
out: their sale value is computed after every unstaked coin has been sold back to the curve, so capital that isn't
staked adds no collateral to anyone. The market cap's time-weighted lift stays, as intended.

**The switches, compared.** Every finding holds on every module except where noted:

- the route key trades F1 for F2;
- the lock fixes F9 for one wallet only;
- the dev-buy proposal removes F11 for first launches only.

## The attacks, step by step

`violations.sh` writes the shortest counterexample the simulator finds for each finding to `violations/`. It tries
runs of 6, 8, … 30 steps with a fixed seed on one thread and keeps the first bound that breaks the invariant. The
format is the fixtures' (`test/coins/fixtures/quint/`), plus a `broken` field that is "" on every step but the last,
where it names the invariant that fails there. F3 and F10 are gone. F13 and F14 come from scenario tests, not sampled
runs, so their numbers are under [findings](#findings) rather than here.

| File | Steps | Module | What happens |
|---|---|---|---|
| `F01_near_copy_second_coin.json` | 7 | current | a near copy's lister launches a second coin on L's route |
| `F02_route_coin_taken_from_builder.json` | 4 | route key | a near copier launches the route coin before its builder |
| `F04_rank_without_outside_user.json` | 11 | current | an entry gains security with no user outside its lister's control |
| `F05_self_check.json` | 6 | current | one owner's wallets check each other |
| `F06_dust_stake_takes_the_pot.json` | 12 | current | a dust stake takes a line's whole holders' part |
| `F07_broken_route_keeps_rank.json` | 11 | current | a route keeps its security an epoch after breaking, with nobody selling |
| `F08_exit_ahead_of_break.json` | 11 | current | the attacker sells ahead of a break it knows of |
| `F09_bounty_taken_back.json` | 7 | current | a poster uses the route and takes its bounty back |
| `F09_bounty_taken_back_own_wallet.json` | 7 | current | the same, from the poster's own wallet |
| `F09_lock_bypassed_by_second_wallet.json` | 8 | bounty lock | A1 posts, A2 uses the route, A1 takes the bounty back past the lock |
| `F11_bounty_front_run.json` | 15 | current | the attacker nets UNB from an honest bounty's buy |
| `F11_bounty_front_run_dev_buy.json` | 19 | bounty dev buy | the same under the dev-buy proposal |
| `F12_stake_lowers_rank.json` | 15 | current | a heavy-weight dust stake lowers an entry's security |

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
20. *The rank.* The fork's R8.1 and R8.3 and the graph's `rank.security` and `rank.identity` still read
    `(Σ_i √s_i)²` with a record threshold; #236's `CoinStakes.security` computes that. Lewis replaced it on 9 Nov
    2026 with the weighted collateral and market cap above. The graph has no node for that yet, so the model follows
    Lewis's word, and the graph and #236 both need it.
21. *Bounty release.* #236 approves on any claimed line that names the bounty (`named`), then executes. Lewis's rule
    of 9 Nov is release only on the poster's confirmation, after its own paid call. The model follows Lewis.

**The fork against itself:** §101 item 3 still says "a launch that can't graduate in time refunds holders"; §103
replaced that sentence, and R6.7a follows §103. The model follows §103.

## How to run it

```sh
npm i -g @informalsystems/quint@0.33.1          # node 22; quint and node must be on PATH for the scripts
cd unbrowse-settlement

quint typecheck spec/coins/coins.qnt
spec/coins/check.sh                              # every result below, with its seed (33 minutes on a 10-core Mac)
SAMPLES=2000 STEPS=20 spec/coins/check.sh        # what CI runs

# one at a time
quint run --main=coins_current --invariant=all_invariants --max-samples=10000 --max-steps=25 spec/coins/coins.qnt
quint run --main=coins_current --invariant=splitting_stake_never_raises_rank --seed=0x1 \
  --max-samples=10000 --max-steps=25 spec/coins/coins.qnt                     # prints the counterexample
quint run ... --out-itf=/tmp/trace.itf.json                                   # and writes it as ITF

spec/coins/traces.sh                             # regenerates test/coins/fixtures/quint/*.json
spec/coins/violations.sh                         # regenerates spec/coins/violations/*.json
quint test --main=coins_current --match '^(one_big_holder_buys_rank_alone)$' spec/coins/coins.qnt   # a scenario
echo pump_report | quint -r spec/coins/coins.qnt::coins_current                                    # its numbers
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
   naming the bounty followed by `CoinBounties.execute` (under the dev-buy proposal, `slice` is a later buy of the
   same bounty); `feedback` is Arc's `ReputationRegistry.giveFeedback`; `graduate` is `RouteCoins.graduate`; `poolBuy` and `poolSell`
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

- **Simulation only.** Each "holds" is 10,000 sampled runs of 25 steps, not a proof. A violation needs a short path
  to be found: the attacker's `qualify` batch exists so a record of 10 lines is one step, and the attacker's moves are
  weighted in `step`. Paths longer than that (a broken entry beside a working one, a big holder alone) are covered by
  the scenario tests, not by sampling. No Apalache run (no Java 17 on this machine).
- **Reputation** is a sum of writer-weighted scores, not ERC-8004's tags, revocation or responses.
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
