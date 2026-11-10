# The route-coin contracts, in Quint

An executable spec of the route-coin contracts (spec §101 and §103), written before the contracts are rebuilt, in
[Quint](https://github.com/informalsystems/quint) (`@informalsystems/quint` 0.33.1). It has an attacker with three
identities, and the attacks it tries are the multi-step kind that formula-level proofs miss. Sixteen switches compare
the choices in one spec, across eighteen modules; `coins_current` is the design. Every invariant is named, and each one
that fails is a finding about the rules, kept as an expected violation. No rule was changed to make anything pass.
The design follows what Lewis decided on 10 November 2026 ([below](#the-design-of-10-november)); his decisions of
9 November are kept as a [dated record](#lewiss-decisions-of-9-november).

- [The design of 10 November](#the-design-of-10-november)
- [Bond, slashing and griefing (11 November)](#bond-slashing-and-griefing-11-november)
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
`coins_current` is this design. The sections below it were brought in line with `coins.qnt` on 11 November 2026;
where any part of this README disagrees with `coins.qnt`, the spec is right.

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

`coins_before` is the release candidate before the second round (the 35% lister cut, the opt-in, fixed delays, the 72-hour
average, the weight), and the 21 scenario tests of the first round are stated for it.

**What the scenarios show** (`coins_current`; rank in thousandths of a UNB unit):

| Scenario | Result |
|---|---|
| Three more wallets fetch a route (`use_report`) | each fetch lifts rank 9 to 11% (10.9%, 9.6% and 8.7%; 811,638 to 1,072,224); the lister's coins go from 303 to 337 in value; each later user gets fewer coins for the same fee |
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
entry its draw gives it, in proportion to rank, with a 5% exploration share for entries with no rank yet. Each
action is one pick and one paid line; after a failed call the payer may pick again. `the_pick_follows_rank_outside_its_exploration_share` is an invariant, and three witnesses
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


## Bond, slashing and griefing (11 November)

The owner asked whether the design should have a bond or slashing, or whether griefing is a problem without one. This
section answers from the model. `coins_current` is unchanged as a design. It gained one attacker move (`falseFail`,
below) and a record of each step's holdings for two generic invariants. Four new modules each add one way of
slashing. Every number below comes from a `*_report` val or a run that can be repeated with the command next to it.

**Recommendation: A, plus three narrow rules (D) that are not slashing.** Keep no bond and no slashing. The only fault
the chain can prove is a lister's equivocation, and it already pays nothing. Every way of slashing for what users
actually suffer (a broken route, a lister leaving first) either can't touch the act or lets a rival slash an honest
route for free. The model does find two griefing holes in A, a lock on another wallet's exit and an unbounded false
failure. Each is closed by a targeted rule below, not by a bond.

### What the chain can prove

From the papers' protocol spec (`rewrite-from-graph-2026-11-10/protocol/spec/`) and the graph (`unbrowse-graph/nodes/`):

| Fault | Provable on chain? | From what |
|---|---|---|
| A lister signs two bodies under one version (equivocation) | yes: two signatures by one key | graph `R6.15` (a), superseded by `fraud.none` |
| A server or seeder serves bytes other than the listing names | not needed: the client checks the hash, the body is "a failed try of that provider, never paid, never used" | spec R7.19, R2.5, R3.9; servers post no bond (R7.3, `decide.no-server-bond`) |
| A route returns wrong data, or the site changed | **no**: pass or fail is the payer client's own check, signed into the line as `passed` | R3.17, R3.14 |
| A signed-in route is wrong | **no**: only a structural hash of the response, and nobody else can re-run it | R3.17, `open.signed-in-route` |
| A node goes dark | **no**: "Silence cannot be proved, so going dark forfeits nothing" | R7.13 |
| A payer marks a good fetch failed and keeps the body | **no**: only bounded, by the free-failure cap `f_j ≤ ρ·max(n_j, N)` | R4.20, R4.21, R4.25, `open.fail-keep-body` |
| Who listed a body first | yes, by posted roots (`correctCredit`): a credit question, not a fault | R2.17, R2.18 |

So a bond or a stake slash can be triggered either by a proof of equivocation, which is narrow and checkable, or by
failure reports, which the chain takes on trust. The model has both.

### The modules

| Module | Design | `FRAUD_PROOFS` | `BOND` | `SLASH` | `SLASH_ON_REPORTS` |
|---|---|---|---|---|---|
| `coins_current` | **A**: no bond, no slashing | off | 0 | none | off |
| `coins_lister_bond` | **B**: a lister locks 100 UNB units at listing; a proof of equivocation takes it, half to the prover, half burned | on | 100 | bond | off |
| `coins_stake_slash` | **C**: a proof takes half of every staked and unstaking coin of the entry, half of that to the prover, the rest burned | on | 0 | stake | off |
| `coins_bond_on_reports` | **B′**: B, and failure reports from two wallets also count as a fault | on | 100 | bond | on |
| `coins_stake_slash_on_reports` | **C′**: C, and failure reports from two wallets also count as a fault | on | 0 | stake | on |

New moves, in every module: `falseFail` (an attacker's payer keeps a working body and marks the fetch failed, for
free) and `reportSlash` (a slash on reports, enabled only in B′ and C′). `proveFraud` now names a prover, any wallet.
A bond of 100 is a third of what L and S start with. The slash shares (half to the prover, half of each stake) are
round choices; the directions below don't depend on them.

### Step 1: what each harm costs under A, B and C

The equivocation scenario (`equivocation_report`): A1 lists `b1n`, launches it with 300 and stakes it. P, S and U fetch
it, and a day later ten more lines come. Then A1 equivocates, and the three users' refetches fail. In "exit first",
A1 unstakes, waits its day and sells everything before equivocating. The proof is submitted by L, an honest wallet
that doesn't use `b1n`, or by A1's own A2 ("self"). Value is in UNB units at what the coins would sell for now; the
attacker's net is in USDC units.

| Harm | A (`coins_current`) | B (`coins_lister_bond`) | C (`coins_stake_slash`) | Shown by |
|---|---|---|---|---|
| Fees an equivocator collects once it equivocates | 0. Before it, 63 USDC as a staker over 13 lines; users pay 0 for the failed calls | same | same | `g_an_equivocating_lister_earns_nothing_once_it_equivocates` (all five) |
| Attacker's net, equivocating and staying | 383, the same as serving honestly: equivocation gains nothing | 281 (bond lost); 332 if it proves itself | 176 (half its stake taken); 461 if it proves itself | `equivocation_report.stay`, `.staySelf` |
| Users (P, S, U) when the lister stays | coins kept, worth 720 | 720 | 396 (−45%) | `equivocation_report.stay` |
| Exit ahead, then a break (F8): users' coins | all kept; worth 720 → 585 (−19%), the price A1's sale moved | 585: the bond doesn't touch the exit | 318 (−56%): half their coins are burned or paid to the prover | `g_without_slashing_an_exit_ahead_costs_users_only_the_price_its_sale_moves`, `g_a_stake_slash_lets_a_lister_that_left_first_burn_its_users_coins` |
| Exit ahead: attacker's net | 383 | 281, or 332 self-proving; with no equivocation (just leave and let the route rot) it keeps all 383 and its bond | 383, or **551** self-proving: slashing pays the attacker 168 more than not slashing | `equivocation_report.exit`, `.exitSelf` |
| One ordinary user (P) after the exit | worth 600 → 486 | 486 | 260 (−57%) | `g_a_stake_slash_takes_from_a_user_half_of_what_its_fetch_bought` |
| How fast rank drops after equivocation | stays: 1,387,226 → 824,767 (−41%) as the three users' calls fail, and the stayer's stake keeps the rest (F7). Left first: 0 after those three calls | 0 once a proof lands | 0 once a proof lands | `equivocation_report.*.rank*` |
| Junk listings (every call fails) | explorers pay 0, the lister earns 0, rank 0; listing costs nothing | the same, with 100 UNB locked per listing; junk is never provable, so never slashed | the same as A | `g_junk_costs_its_explorers_nothing` |
| A server serving wrong bytes | rejected by the client's hash check, never paid (R7.19); nothing on chain | same | same | not a separate move: argued from R7.19 |
| Fail and keep the body (`falseFail`) | the attacker gets the body for free; only its own stake stops counting; nobody else's holdings or rank change | same | same | `g_false_failures_move_nothing_without_report_slashing`; `witness_never_a_false_fail` |
| Wash calls | as before: no rank beyond the coins bought, bounty steering capped at 5% (F16) | same | same | `n_a_wash_gets_back_only_its_part_of_the_supply` |

What a bond would have to stop, it can't reach. An equivocator earns nothing from the calls after it equivocates
(R7.19 and R4.20 make them free), so the bond takes money from an act that doesn't pay. The act that does hurt users,
selling ahead of a break (F8), isn't provable: the lister needs no equivocation, just to leave. A stake slash makes
F8 worse. The lister leaves first and loses nothing, the users who stay lose half their coins, and a lister that
proves its own fault through a second wallet is paid for it.

### Step 2: the griefing slashing creates

| Griefing | Attacker's cost | Damage | Module and evidence |
|---|---|---|---|
| A rival's two free false failures slash an honest route (`false_fail_report`) | 0 (it is paid 50 in B′, 114 in C′) | B′: L's bond of 100, and the listing ends (rank 759,795 → 0). C′: 222 of L's, U's and P's coins (half), the listing ends | `g_report_slashing_lets_a_rival_slash_an_honest_route_for_free` on B′, C′. In A, B and C the same false failures change nothing (rank 900,205 stays) |
| The site changes: an honest route is slashed (`site_change_report`) | nobody's act | B′: L's 100 bond, listing ended. C′: half of L's 97,867 coins, and of every user's | `g_a_site_change_slashes_an_honest_route_only_when_reports_count`. Never provable, so B and C never slash it |
| Users slashed for a route they only used (C, C′) | the equivocating lister, who left first, pays 0 | each user loses half of what its fetches bought (P: 600 → 260). With `FETCH_STAKES` every payer is a staker, so every user carries the lister's risk | `g_a_stake_slash_takes_from_a_user_half_of_what_its_fetch_bought` |
| A self-report refunds a slash | — | B: the equivocator gets half its bond back; C: it is paid in its users' coins | `a_fault_proof_never_pays_the_faulty_side` fails on B and C; `no_attacker_profits_from_slashing` fails on C |
| The bond as an entry cost (`bond_cost_report`) | — | At 300 UNB units L and S can bond one listing and have nothing left to launch with; the attacker can bond 42. At 100, L launches with 200 instead of 300, and its route ranks 16% lower (759,795 against 900,205) | `g_a_bond_rations_listing_by_wealth` |
| Locking a rival's bond by dispute | 0 per report (free failures) | the bond, for as long as a dispute window lasts | argued, not modelled: B′ slashes at once, with no window. Any window opened by a failure report is opened for free |

The chain can't tell a route that broke, a site that changed and a payer that lied apart. So slashing on what users
suffer means slashing honest listers whenever a site changes, which is how routes normally die, and whenever a rival
spends nothing. Slashing on proof alone is safe from rivals, but it guards a fault that earns nothing.

### Step 3: the invariants under A, B, C, B′ and C′

Run on 11 Nov 2026, Quint 0.33.1, as `quint run --main=<module> --invariant=<name> --seed=<seed>
--max-samples=<samples> --max-steps=<steps> coins.qnt`. A violation (**v**) gives the shortest step bound that found
it, at 3,000 samples and seed `0x5`: bounds of 6, 10, 15, 20 and 30 were tried in order (6, 8, 10, 12, 15 for A's lock
row). An ok means no violation in that bound's search, then none at seed `0x1` in 10,000 runs of 25 steps (A's first
two ok rows) or 3,000 runs of 25 steps (the rest). That is fewer samples than `check.sh`'s default 10,000, to keep
each run to a few minutes; `check.sh` reruns them at its default size. `all_invariants` holds on all four new modules
(1,000 samples of 20 steps, seed `0x1`).

| Invariant | A `coins_current` | B `coins_lister_bond` | C `coins_stake_slash` | B′ `coins_bond_on_reports` | C′ `coins_stake_slash_on_reports` |
|---|---|---|---|---|---|
| `no_holding_falls_by_anothers_act` | ok (10,000×25) | ok | **v** 30 | **v** 6 | **v** 10 |
| `no_exit_is_lengthened_by_anothers_act` | **v** 15 | **v** 20 | **v** 20 | **v** 15 | **v** 20 |
| `no_honest_wallet_is_slashed` | ok (10,000×25) | ok | **v** 30 | **v** 6 | **v** 10 |
| `slashing_takes_no_more_from_honest_wallets_than_from_the_attacker` | ok | ok | **v** 30 | **v** 6 | **v** 10 |
| `a_fault_proof_never_pays_the_faulty_side` | ok | **v** 6 | **v** 20 | **v** 6 | **v** 15 |
| `no_attacker_profits_from_slashing` | ok | ok | **v** 30 | **v** 6 | **v** 10 |

Only A keeps every holding with its holder. B keeps honest wallets whole, but its proof pays the faulty side. B′, C
and C′ break all of it. The lock row fails everywhere: it is the bounty grant of step 4, and no slashing design
touches it.

The shortest counterexamples:

Ticks, feedback, swaps, picks and trades that don't matter are left out; the full traces come from the same command
with `--out-itf=<file>`.

- **B, `a_fault_proof_never_pays_the_faulty_side`, 6 steps:** A1 lists `b1n` (bonding 100), equivocates, and A1 itself
  submits the proof, taking 50 of its own 100 back. An equivocation costs half the bond.
- **B′, `no_holding_falls_by_anothers_act`, `no_honest_wallet_is_slashed`, the griefing ratio and
  `no_attacker_profits_from_slashing`, 6 steps** (its `a_fault_proof_never_pays_the_faulty_side` is B's self-proof): A2 and A1 each mark a fetch
  of S's working `b3` failed (free), and A2 reports: S's bond of 100 is taken, 50 of it to A2, and S's listing ends.
- **C, `no_honest_wallet_is_slashed` and three more, 30 steps:** A3 lists `b1n`, equivocates and launches it, and
  honest wallets come to hold staked `b1n` coins. A1's proof takes half of their stake and pays A1 half of what it
  takes.
- **C′, the same, 10 steps:** A3 and A2 mark S's working `b3` failed, S launches `b3`, and A2 reports: half of S's
  staked coins are taken, a share of them to A2.
- **A, `no_exit_is_lengthened_by_anothers_act`, 15 steps (and 11 at seed `0x5`, 3,000×30, before the bound search):**
  S launches `b3` and stakes it with an hour's exit; L posts a bounty for r3, fetches `b3` and confirms it. Half the
  bounty's coins are staked for S with a day's delay, so S's next unstake waits a day. The same path reaches B, C, B′
  and C′.

Witnesses (all reached, 10,000 samples of 30 steps, seed `0x5`): `witness_never_a_slash` and
`witness_never_an_attacker_slashed` on B, `witness_never_a_slash` on C, `witness_never_a_report_slash` on B′ and C′,
`witness_never_a_false_fail` on A. `witness_never_a_slash` holds on A, as it should (3,000 samples of 30 steps, seed
`0x7`). So the slashing invariants that hold on A hold because no slash exists there, and the witnesses show the
slashing paths are reached where they do exist.

### Step 4: griefing in A that has nothing to do with slashing

| Griefing | Cost | Damage | Closed by |
|---|---|---|---|
| **A grant lengthens another wallet's exit** (`no_exit_is_lengthened_by_anothers_act` fails on A in 15 steps; `lock_report`, `g_a_dust_bounty_lengthens_a_listers_exit`). L stakes with an hour's exit. A1 posts a bounty of 2 UNB units for r1, pays one line on b1 and confirms it. Half the bounty's coins are staked for L with a day's delay, and an unstake waits for the longest delay in the position | 2 UNB units and one line of 100 USDC units, which buys A1 coins worth 62 back | L's whole stake waits a day instead of an hour (24×), repeatable with each grant. An honest bounty does the same by accident | **contract**: each lot unlocks after its own delay, and coins staked for a wallet by anyone else (a bounty) go into their own lot that never lengthens the holder's existing exit |
| **Free failure, body kept** (`falseFail`) | 0 per line inside the cap | the route's 65% and the site's 30% of each line it didn't pay. Nobody's holdings fall (`no_holding_falls_by_anothers_act` holds on A) | **contract**: the free-failure cap R4.20 (`failFree`) must be built. The model doesn't count it, so the bound is the spec's `f_j·p ≤ ρ·max(n_j, N)·p`, not a model result |
| **A pump that blocks a release by use** (`settle_pump_report`, `g_a_pump_that_blocks_a_release_costs_more_than_it_denies`). A1 buys 8,000 of b1 just before the bounty settles, so the limit order doesn't fill, then sells | 144 UNB units in fees and price impact | L's grant of 5 UNB units; the poster gets its 3,000 back | nothing needed: the cost is about 29 times the damage |
| A server serving wrong bytes, if the client counted it as the route failing | 0 | the user's stake would stop counting, lowering the rank | **client**: a body that fails the hash check is a failed try of that provider (R7.19), never a failed call of the route; it must not touch `latestPassed`. Not a separate move in the model |
| Junk crowding the exploration share | a listing is free | a fix's share of the 5% exploration share falls as junk entries are added; nobody pays for junk | **client**: explore uniformly at random among unranked entries (the model takes the first in set order) |
| Lots growing without bound (each fetch and each grant adds a lot) | a line per lot | gas on the holder's unstake | **contract**: merge lots with the same delay and earning epoch |

The other griefing paths named in the task: blocking graduation, filling a limit order with dust, and wash steering
beyond F16. None of them shows up in the generic quantity invariant. `no_holding_falls_by_anothers_act` holds on A at
10,000 samples of 25 steps: no step one wallet takes lowers what an honest other wallet holds. Prices still move, as
they should.

### What the contracts must and must not implement

1. **No bond at listing, no slashing of bonds or staked coins, no fraud court** (`fraud.none`, `bond.none` stand).
2. **No function takes coins, UNB or USDC from a wallet except at that wallet's own call.** This is
   `no_holding_falls_by_anothers_act`, and it holds only in A.
3. **A failure report (`noteFailed`) changes only the reporter's own counted-stake flag on that entry.** Never anyone
   else's stake, never a bond, never the listing.
4. **No reward for submitting any report or proof.**
5. **Each stake lot unlocks after its own exit delay.** Coins staked for a wallet by another (a bounty's grant) go into
   their own lot and never lengthen the delay of what the holder already staked. Merge lots with the same delay and
   earning epoch.
6. **Build the free-failure cap** (R4.20, `failFree`): it is the only bound on fail-and-keep-the-body.
7. **If `open.coin-fraud` keeps a proof of equivocation**, its only effect may be ending the listing (rank 0), checked
   as two signatures by the lister's key on the same route and version, with no payout and no slash. In the model it
   takes rank to 0 at once instead of as users' calls fail, and it changes no other result. It is optional.

### What the model can't say

- **Simulation, not proof.** Bounded random runs and fixed scenarios; a "holds" is "no sampled run broke it".
- **Coarse integers.** A bond of 100 is a third of a small lister's UNB, and one fetch is about a fifth of a launch. The
  directions stand; the sizes are the model's.
- **The free-failure cap isn't counted**, so `falseFail` is unbounded in the model and bounded in the spec.
- **No dispute window, no bond withdrawal, no delisting.** B′ slashes at once. Locking a rival's bond by dispute and an
  insider withdrawing its bond ahead of a break are argued, not run.
- **Servers aren't told apart by bytes.** A seeder serving wrong bytes isn't a move. It rests on R7.19 and the client
  rule above.
- **One junk body per route** (`b1n`), and exploration takes the first unranked entry, so junk at scale is argued from
  the exploration share, not measured.
- **What would settle the open part:** a model with a dispute window and bond withdrawal, and the free-failure cap
  counted, to price B′ against an insider who leaves ahead of a break.


## Files

| File | What |
|---|---|
| [`coins.qnt`](coins.qnt) | module `coins`: the coins, their curves and pools, UNB's swap pool, staking, checks, paid calls and the fetch that buys, bounties, the rank and the pick, the attacker's moves, every invariant, the `witness_never_*` reachability witnesses, and 54 `run` scenario tests (21 written for `coins_before`, 21 `n_` tests for `coins_current`, 12 `g_` tests of 11 Nov for bond, slashing and griefing), most with a `*_report` val that holds their numbers. Sixteen `const` switches, and eighteen modules at the end that set them ([Switches](#switches), [the modules of 11 Nov](#the-modules)) |
| [`check.sh`](check.sh) | runs every result in [Results](#results) with its seed and prints one line each; exits non-zero on any unexpected result |
| [`traces.sh`](traces.sh), [`itf-to-steps.mjs`](itf-to-steps.mjs) | write the trace fixtures under `test/coins/fixtures/quint/` that a Foundry replay will run. Last committed on 10 Nov 2026 at 16:05, before the fetch paid stakers, before UNB's swap pool and before the 65/30/5 split: they are stale |
| [`violations.sh`](violations.sh), [`violations/`](violations) | the shortest counterexample the simulator finds for each open finding, in the same step format plus a `broken` field. The eight files were written on 10 Nov 2026 at about 14:35, before the second round: they are stale |

## Sources

The model follows, in order:

1. **The graph**, `unbrowse-graph`. The header of `coins.qnt` cites `c10c1ae` (`INDEX.md`), and each action and
   invariant cites its nodes in a comment: `coin.per-entry`, `coin.launch`, `coin.bounty-launch`, `coin.curve`,
   `coin.snipe-tax`, `coin.graduate`, `coin.no-expiry`, `coin.stake`, `coin.check`, `coin.split`, `coin.claims`,
   `coin.seed`, `rank.security`, `rank.counted-stake`, `rank.identity`, `rank.pick`, `build.clank`, `build.oz-erc20`,
   `fraud.none`, `route.replace`, `assume.pay-once`, the `attack.coin-*` nodes and the `open.*` questions. From the
   second round it cites `decide.one-part-to-stake` (the 65/30/5 split) and graph PR 6's `rank.score` (the market cap
   on the fixed supply, as papers' `pump.qnt` has it).
2. **Lewis's decisions** of 9 and 10 November 2026, where the graph has no node for them yet (the
   [10 Nov table](#the-design-of-10-november) and [9 Nov record](#lewiss-decisions-of-9-november)).
3. **The fork**, `unbrowse-route-coins` at `81447c3` (branch `docs/route-coins-design-2026-11-05`):
   `protocol/spec/06-route-coins.md` (R6.1 to R6.11), `08-ranking.md` (R8.1 to R8.4), the `[route_coin]` and `[rank]`
   sections of `protocol/params.toml`, and §101 and §103 of `notes/unb-spec.md`. §102 appears only as the
   no-graduation switch. The exploration share (5%) is the proposed `param.ranking.exploration_share`.
4. **Core #236** (`src/coins/` at `36a0923a6`), read only, for how a rule is built where the others are silent.

Arc's own contracts are modelled abstractly: ERC-8004 identity as one identity per wallet (R1.14), native USDC as a
balance, Permit2 as nothing. A graduated coin's pool is constant-product with a 1% fee (#236's `CoinPools.FEE`). UNB's
own pool against USDC is constant-product with no fee. Each coin is an ERC-20 its holders can transfer.

## What is modelled

This is `coins_current`. The [Switches](#switches) say what each other module changes.

**Actors.** L lists `b1` and S lists `b3` at the start, both at a price of 100. S is also a serving node. P posts
bounties. U uses routes and trades. The attacker controls three wallets, A1, A2 and A3. It can build `b1n` (a near
copy of `b1`, or a fix: another body for the same route), `b2` and `b4`, price its own entries at 1 or 100, and copy any
listed body exactly. Five bodies cover four routes. Every wallet starts with 100,000 USDC units; UNB starts at L 300,
P 3,000, U 9,000, S 300, A1 12,000, A2 300 and A3 300 units.

**Units.** Integers with the contracts' own rounding: outputs and sale proceeds round down, required inputs and fees
round up. One coin unit is 1,000 coins, so `route_coin_supply` is 1,000,000. One UNB unit is 10,000 UNB, so
`route_coin_virtual_unb` is 3,000. Time is in minutes, and an epoch is a day (1,440). Rank is in thousandths of a UNB
unit.

**The chain side:**

- **Launch** (`coin.launch`, `coin.per-entry`). A coin sits at its key, the content identifier, at most one per key.
  Its whole supply goes onto the curve, and the first buy pays no snipe tax. Only the entry's credited lister (R2.18)
  or a bounty launches it. An exact copy is the same entry and keeps its first lister's credit and price (R2.21). A
  near copy or a fix is a new entry with its own coin.
- **Curve** (`coin.curve`, `coin.snipe-tax`, `build.clank`). Constant product against UNB with virtual reserves: 22%
  of the supply held back, and a virtual coin reserve of `HELD² / (CURVE − HELD)`. Each trade pays 1% to the platform.
  A buy inside 5 minutes of launch pays a snipe tax that falls evenly from 50% to zero; the tax is burned. A sale pays
  out at most the curve's real UNB. No deadline and no refund (`coin.no-expiry`).
- **Graduation** (`coin.graduate`). Anyone may graduate a sold-out curve. Its UNB and the held-back coins seed a pool
  whose position nothing can withdraw. Pool swaps pay 1% to the position, and anyone may collect those fees for the
  coin's staked, checked holders.
- **UNB's swap pool.** The "swap" account holds 100,000 UNB units against 100,000 USDC units, so UNB opens at one USDC
  unit per unit (`UNB_PRICE`). `swapOut` and `swapBack` trade at constant product with no fee. Every fetch that buys
  moves it, and honest wallets trade in it (`swapTrade`: 300, 3,000 or 30,000 either way). Attackers don't.
- **Staking** (`coin.stake`, `CHOSEN_EXIT`). Stake is kept in lots. A staker picks its exit delay: an hour, a day or a
  week. A lot earns from the next epoch (R6.7) and counts in rank from the moment it is staked, by
  `delay / (delay + 1,440)`, the second term being the network's median delay, fixed at a day (`BG_DELAY`). Unstaking
  takes coins off the newest lots, stops their earning at once and returns them after the longest delay among the
  position's lots.
- **A paid call** (R4.1, `decide.one-part-to-stake`, `FETCH_BUYS`, `FETCH_PAYS`, `FETCH_STAKES`). A line of price `p`
  pays the route 65%, the site 30% and the burn the remainder (5%); the server and the platform get nothing. Every coin
  of the fixed supply earns the same part of the route's share. Staked, checked coins that earn this epoch are paid
  their part in USDC, owed to their holders, who claim whenever they choose (`coin.claims`). The rest is swapped for UNB
  in the swap pool and buys the entry's coin on the curve (paying any snipe tax) or in the pool, for the payer, staked
  at once with a day's delay. If the coin can't buy (not launched, sold out and waiting to graduate, or a share too
  small to buy a coin), the line falls back to the 9 Nov split of the route's share: 35% to the lister
  (`route_coin_lister_cut`), the rest to staked, checked holders in proportion to circulating supply, and the lister
  keeps what they don't get. A failed line costs nothing and marks the payer's latest call on the entry failed.
- **Checks** (`coin.check`, R4.33). A line *counts* when it passes and another wallet serves it. A counted line checks
  the payer and the entry's lister. A check never lapses.
- **Bounty** (`coin.bounty-launch`, `BOUNTY_LIMIT`). Anyone posts UNB for a site, with the most it pays per coin, fees
  and tax included (in the random runs: no limit, or two or eight times the curve's opening price). The poster may
  release it early by confirming an entry after its own passed, paid call on that entry; a confirmation checks the
  lister and the poster. At the three-day deadline it is released by use: each listed entry of the site gets a share by
  the USDC its counted lines paid since posting, at most 5% of that USDC in UNB at the swap pool's price (`USE_MATCH`).
  A share launches the coin or buys on the curve or in the pool, filling the largest of the whole, a half, a quarter, an
  eighth or a sixteenth whose average price is within the limit, or nothing. Half the coins are staked for the lister
  and half for the poster. The poster takes back what didn't fill.

**The client side:**

- **Paying once** (`assume.pay-once`). An honest client pays an entry once and pays again only to refetch after a
  break, which then fails. The attacker runs many agent keys and pays as often as it likes, one line or ten at a time.
- **The pick** (`rank.pick`, R3.4, `pickPay`). An honest payer new to a route, or whose every call on it failed, draws
  a number from 0 to 99. With 5% (`EXPLORE_PCT`) it calls an entry with no rank yet, if there is one; otherwise an
  entry in proportion to rank. It skips entries it has already paid. The scenarios read the pick as its expected
  value.
- **The rank** (`rank.security`, `rank.counted-stake`, `NO_WEIGHT`). `S = √(Q · M)`.
  - `Q` is the counted stake valued at the lower of the time-weighted price and its last-out value: what it would
    sell for after every unstaked coin had been sold first. Counted stake is staked, checked, weighted by its exit
    delay, and its wallet's own latest paid call on the entry passed.
  - `M` is the fixed supply at the time-weighted price over `RANK_WINDOW`, one day.
  - An entry whose listing has ended ranks nothing. There is no identity weight, payout factor or clock.
- **Reputation** (Arc's ReputationRegistry) is still modelled: any wallet rates another 0 to 100, worth its writer's
  paid record split over everyone it rated. Only the modules with `NO_WEIGHT` off read it.
- **Seeding** is ordinary client behaviour with no rule (Lewis, 9 Nov: "is just natural not enforced"). Anyone who
  listed a body, and its seeders, can serve it.

**The attacker's moves:** dust buys (2 UNB units), dust launches and dust bounties; posting a bounty and listing the
entry it approves; exact and near copies; wash trades and wash calls; moving coins and UNB between its wallets;
`qualify`, a paid record of 10 lines over 3 routes in one batch; Sybil feedback; buying and staking a rival's coin;
pumping a coin's price; buying inside the snipe window; `scheduleBreak` and then selling or unstaking before the break;
`equivocate`, serving bytes other than its listing names; `falseFail`, keeping a working body and marking the fetch
failed (11 Nov); launching ahead of a bounty; and seeding without holding.

**Abstracted away:**

- Merkle roots, vouchers and signatures are taken as valid. A paid call is one claimed batch with no deposit or claim
  window. Claims are paid whole (`bond.none`). Every failed line is free: the free-failure cap's count isn't modelled.
- The coin's pool is constant-product on the position's real reserves, with no v4 ticks. The time-weighted price comes
  from a snapshot after every trade.
- One site is one route, so a bounty for a site matches the entries of one route.
- The rest of the network is `NET` background wallets with a paid record of 100 each, which only the modules with
  `NO_WEIGHT` off read. The network's median exit delay is fixed at a day (`BG_DELAY`).
- A staker chooses from three exit delays.
- In the random runs, an exploration pick takes the first unranked entry in Quint's set order. Capacity after the pick
  isn't modelled.
- The holders' part is shared once per batch, so a batch of 10 rounds once.

## Switches

`·` is the same as `coins_current`. `NET` is the number of background entries and wallets; `RANK_WINDOW` is in
minutes.

| Module | `GRADUATION` | `KEY_BY_ROUTE` | `DEV_BUY_DEFAULT` | `FRAUD_PROOFS` | `BOUNTY_DEV_BUY` | `NET` | `FETCH_BUYS` | `FETCH_STAKES` | `FETCH_PAYS` | `BOUNTY_LIMIT` | `CHOSEN_EXIT` | `RANK_WINDOW` | `NO_WEIGHT` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `coins_current` | on | off | off | off | off | 1,000 | on | on | on | on | on | 1,440 | on |
| `coins_no_graduation` | off | · | · | · | · | · | · | · | · | · | · | · | · |
| `coins_route_key` | · | on | · | · | · | · | · | · | · | · | · | · | · |
| `coins_dev_buy` | · | · | on | · | · | · | · | · | · | · | · | · | · |
| `coins_fraud_proofs` | · | · | · | on | · | · | · | · | · | · | · | · | · |
| `coins_bounty_dev_buy` | · | · | · | · | on | · | · | · | · | · | · | · | · |
| `coins_small_net` | · | · | · | · | · | 10 | · | · | · | · | · | · | · |
| `coins_alone` | · | · | · | · | · | 0 | · | · | · | · | · | · | · |
| `coins_fetch_unstaked` | · | · | · | · | · | · | · | off | · | · | · | · | · |
| `coins_all_buy` | · | · | · | · | · | · | · | · | off | · | · | · | · |
| `coins_weighted` | · | · | · | · | · | · | · | · | · | · | · | · | off |
| `coins_weighted_small` | · | · | · | · | · | 10 | · | · | · | · | · | · | off |
| `coins_before` | · | · | · | · | · | · | off | off | off | off | off | 4,320 | off |
| `coins_before_small` | · | · | · | · | · | 10 | off | off | off | off | off | 4,320 | off |

The four modules of 11 November that add a bond or slashing (`BOND`, `SLASH`, `SLASH_ON_REPORTS`; off everywhere
above) are in [their own table](#the-modules).

What each switch stands for:

- `GRADUATION` off is the fork's §102 item 1: the curve is the permanent market, with no holdback and no pool (Lewis,
  6 Nov: "what if we remove graduations ... simulate it").
- `KEY_BY_ROUTE` on is `open.coin-key`: one coin per route hash (Lewis, 8 Nov: "it should be the hash that the curve is
  for"). Off is a coin per body, which Lewis kept on 10 Nov so a fix competes with the broken route.
- `DEV_BUY_DEFAULT` on is `open.coin-dev-buy-default`: listing launches the coin with 1% of the lister's UNB, staked.
- `FRAUD_PROOFS` on is `open.coin-fraud`: a proof of equivocation ends the listing. Off is `fraud.none`.
- `BOUNTY_DEV_BUY` on is Lewis's 9 Nov proposal ("can bounty be dev buy level? -sorta like a credit based"): while an
  open bounty names a site, its entries' coins launch only through it, as a tax-free first buy at the curve's floor.
- `NET` sizes the background network. `coins_alone` has none and isn't run by `check.sh`.
- `FETCH_BUYS`, `FETCH_STAKES`, `FETCH_PAYS`, `BOUNTY_LIMIT`, `CHOSEN_EXIT`, `RANK_WINDOW` and `NO_WEIGHT` are the
  decisions of 10 November ([the table](#the-design-of-10-november)). With all of them off and a 72-hour window,
  `coins_before` is the release candidate before the second round: the 35% lister cut and USDC to holders, the opt-in
  and locked launch coins, a fixed 24-hour unstake, a 72-hour stake age and the identity weight. Its fee split is
  the current 65/30/5, because the split is a constant.

## The invariants

Each invariant cites its graph nodes in `coins.qnt`. The twenty in `all_invariants` hold on every module `check.sh`
samples. The rest are findings: each holds or fails as stated, and a failure is kept as an expected violation. No
rule was changed to make anything pass.

| `all_invariants` | What it says |
|---|---|
| `unb_is_conserved` | UNB in wallets, the platform, the burn, the bounties, the stakes contract, the swap pool, the curves, the coins' pools and their uncollected fees sums to the start; the stakes contract and the bounties hold exactly what they owe |
| `usdc_is_conserved` | USDC sums to the start, none is negative, and the stakes contract holds what it owes plus its rounding dust |
| `the_swap_pool_never_loses` | UNB's pool's reserve product never falls below its opening, and neither reserve empties |
| `the_pick_follows_rank_outside_its_exploration_share` | outside the 5%, the pick never sends a payer to an unranked entry while a ranked one is open to it |
| `coin_supply_is_fixed` | a launched coin's supply is `route_coin_supply` wherever its coins are; an unlaunched coin has none |
| `no_holder_paid_without_checked_stake` | no holder is paid unless it checked the entry and staked before the epoch |
| `the_split_adds_up_to_the_fee` | a line's shares sum to its price with a burn of at least 1; payouts plus dust sum to the holders' part |
| `the_lp_lock_is_never_withdrawn` | a graduated pool keeps both sides, and its reserve product never falls below graduation's |
| `an_exact_copy_never_launches_a_second_coin` | every coin sits at its entry's key and was launched by its credited lister or a bounty |
| `a_snipe_pays_its_tax` | a buy inside the window pays at least its tax |
| `every_curve_can_pay_its_holders` | selling every circulating coin at once returns no more than the curve's real UNB |
| `no_attacker_nets_usdc_beyond_honest_calls` | the attacker's USDC gain never exceeds what honest payers' lines paid it |
| `security_never_exceeds_its_backing` | `S² ≤ collateral × M` |
| `sybil_feedback_never_beats_paying` | no writer hands out more reputation than its own paid record |
| `a_sale_never_raises_rank` | a sale never raises the market cap, and raises collateral by at most rounding plus, in a pool, the fee coins it leaves |
| `splitting_stake_never_raises_rank` | an entry scores no more with the attacker's stake split across its wallets than in one (F3) |
| `a_stake_earns_in_proportion_to_its_size` | a stake earns from a line at most its share of the circulating supply, plus a unit (F6's fix) |
| `a_near_copy_outranks_only_with_more_backing` | a near copy outranks its original only with more collateral, a bigger market cap, or more weight (F1, accepted) |
| `a_stake_never_lowers_rank` | the attacker's stake never lowers an entry's weighted collateral by more than 3 thousandths of a UNB unit (F12's fix) |
| `a_bounty_never_pays_a_lister_above_market` | a bounty never pays a lister above market for its launch coins, and a limit order never fills above its limit (F17's fix) |

| Finding invariant | What it says | Result |
|---|---|---|
| `the_routes_first_lister_launches_its_coin` | a route's coin is launched for the entry listed first for that route | **fails** in `coins_route_key` only (F2) |
| `security_needs_a_user_outside_the_listers_control` | an entry with rank has a paying user its lister doesn't control | **fails** (F4) |
| `a_check_comes_from_another_controller` | every check comes from wallets of different owners | **fails** (F5) |
| `a_broken_route_loses_its_rank` | a day after a route breaks, its rank is zero | **fails**, accepted (F7) |
| `a_broken_route_loses_its_rank_within_the_window` | 72 hours after a break, its rank is zero | **fails**, accepted (F7) |
| `no_exit_ahead_of_a_known_break` | nobody sells or unstakes ahead of a break it knows of while honest holders stay staked | **fails**, by design (F8) |
| `a_bounty_whose_poster_used_the_route_pays_out` | a bounty whose poster's owner made a counted call on another owner's entry of its site isn't refunded whole | holds (F9's fix) |
| `a_bounty_its_poster_called_is_never_withdrawn` | the same, for the poster's own wallet | holds (F9's fix) |
| `no_attacker_nets_unb_from_honest_non_traders` | until an honest wallet trades, the attacker's UNB marked to market is at most its start plus its grants | **fails** (F11) |
| `wash_calls_never_steer_a_bounty` | no bounty share goes to an entry for lines its lister's owner paid | **fails** (F16) |
| `a_stayer_cant_keep_a_broken_route_on_top` | 72 hours after a break, a broken entry doesn't outrank a working one for the same route | holds in sampling; **fails** in a scenario (F13). Not in `check.sh` |

The witnesses each say a path is never taken, and each is violated, so each path is reached: a launch, a bounty launch,
a bounty buying a trading coin, a snipe, a sale, a graduation, a pool trade, pool fees collected, an unstake withdrawn,
a failed paid call, a known break landing, a fetch that buys, a pick by rank, an exploration pick, a pick after a failed
call, counted rank, one and two weighted attacker wallets, Sybil feedback that counts, a sale lowering a broken route's
rank, a broken route ranked beside a working one, an exact copy, a near copy outranking its original, a near copy's
coin, a refunded bounty and a bounty released by use, all in `coins_current`. Holders paid, a holder's claim and a
bounty buying locked launch coins are 9 Nov paths and are reached in `coins_before`; a dev buy in `coins_dev_buy`; a
fraud proof in `coins_fraud_proofs`. Two stay unreached, as they should: no graduation in `coins_no_graduation`, and no
fraud proof in `coins_current`.

Sampling now reaches a broken entry ranked beside a working one for the same route, since the pick became an action.
It still doesn't break `a_stayer_cant_keep_a_broken_route_on_top`: 10,000 samples of 30 steps on `coins_current` with
seeds `0x7`, `0x1` and `0x5` found no violation (run on 11 Nov 2026), because the break has to stay ranked for 72
hours. The scenario under F13 breaks it.

## Results

`check.sh` on 11 Nov 2026, Quint 0.33.1, simulator backend rust. Its defaults are 10,000 samples of 25 steps for
`all_invariants` and for each finding expected to hold; this run was started with `SAMPLES=2000 STEPS=20`, so those
rows are at 2,000 samples of 20 steps, seed `0x1`. An expected violation is searched for at 10,000 samples of 30 steps
under up to ten seeds, stopping at the first that finds it; every one here was found at seed `0x5`.

**`all_invariants`:** ok on `coins_current`, `coins_no_graduation`, `coins_route_key`, `coins_dev_buy`,
`coins_fraud_proofs`, `coins_bounty_dev_buy`, `coins_small_net`, `coins_before`, `coins_weighted` and `coins_all_buy`.

| Finding invariant | current | no graduation | route key | dev buy | fraud proofs | bounty dev buy |
|---|---|---|---|---|---|---|
| `the_routes_first_lister_launches_its_coin` | ok | ok | **violation** | ok | ok | ok |
| `security_needs_a_user_outside_the_listers_control` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `a_broken_route_loses_its_rank` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `a_broken_route_loses_its_rank_within_the_window` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `a_check_comes_from_another_controller` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `a_bounty_whose_poster_used_the_route_pays_out` | ok | ok | ok | ok | ok | ok |
| `a_bounty_its_poster_called_is_never_withdrawn` | ok | ok | ok | ok | ok | ok |
| `wash_calls_never_steer_a_bounty` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `no_exit_ahead_of_a_known_break` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |
| `no_attacker_nets_unb_from_honest_non_traders` | **violation** | **violation** | **violation** | **violation** | **violation** | **violation** |

**Witnesses:** all 31 that should be reached are, at 10,000 samples of 30 steps. Two lines of the run were marked
UNEXPECTED, and neither is a finding. `witness_never_an_exploration_pick` ended in an error with no verdict once, under load; re-run
with seeds `0x5` and `0x1` it is a violation (reached). `witness_never_a_broken_route_ranked_beside_a_working_one` was
expected to hold when the run started and is a violation (reached, seed `0x7`); `check.sh` now expects that.
`witness_never_a_graduation` holds in `coins_no_graduation` and `witness_never_a_fraud_proof` in `coins_current`, as
expected.

**Scenario tests:** all 42 pass. The 21 of the first round pass on `coins_before` and `coins_before_small`; the 21
`n_` tests pass on `coins_current`, `coins_small_net`, `coins_weighted`, `coins_bounty_dev_buy` and `coins_all_buy`.

Each `quint run` took 3 to 36 seconds in this run. At the default size, `check.sh` takes hours on a laptop.

## Lewis's decisions of 9 November

*A dated record. The 10 Nov design dropped the identity weight and reputation from the rank; the collateralised stake,
the market cap, release on the poster's confirmation and seeding stand. See
[The design of 10 November](#the-design-of-10-november).*

Lewis decided findings 3 to 5, 7, 9 and 10 on 9 November 2026 and asked for one proposal.

- **The rank** (findings 3 to 5 and 7): "weigh it also against erc 8004 reputation for the wallet", "broken route loses
  its rank because collateral for staking drops as with market cap", then "rank weight + market cap and collaterized
  stake". The model took `S = √(Q·M)` with `Q` built from each identity's weight (USDC paid for counted lines on other
  wallets' entries over 30 days, plus ERC-8004 reputation) and its collateralised stake (counted coins at the lower of
  the time-weighted price and what selling them returns, `open.rank-twap-cap`). R8.3's threshold went.
- **Reputation's weight.** Each rating was weighted by its writer's paid record, split evenly over everyone that
  writer rated, so a writer hands out at most its own record (`sybil_feedback_never_beats_paying`).
- **Bounty release** (finding 9): "make it require own paid call release it only upon confirmation to buy it". Only the
  poster's confirmation released a bounty early, after its own passed, paid call. Release by use at the deadline
  followed as F9's fix.
- **The bounty as the dev buy** (a proposal): `coins_bounty_dev_buy`.
- **Seeding** (finding 10): "is just natural not enforced". R6.11's rule is out of the model.

## Findings

Each finding is a sampled violation (see [Results](#results)) or a scenario test's numbers, on `coins_current` unless
a module is named. Rank is in thousandths of a UNB unit and UNB in units of 10,000. Every figure here was re-derived
on 11 Nov 2026 from the `*_report` vals, for example `echo whale_report | quint -r coins.qnt::coins_current`.

| Finding | Status in `coins_current` |
|---|---|
| F1. A near copy launches a second coin for its route | stands, accepted: a coin per body is the design |
| F2. Keyed by route, a near copier launches the coin of a route someone else built | only in `coins_route_key`, which is off |
| F3. Splitting stake raised rank | fixed: `splitting_stake_never_raises_rank` holds |
| F4. Rank can be backed by the lister's own wallets | stands |
| F5. A check can come from the lister's own wallet | stands |
| F6. A dust stake took a line's whole holders' part | fixed: `a_stake_earns_in_proportion_to_its_size` holds |
| F7. A broken route keeps its rank while nobody sells | stands, accepted |
| F8. An insider leaves ahead of a break it knows of | stands, by design |
| F9. A bounty's poster uses the route and takes the bounty back | fixed by release by use |
| F10. Seeding as a rule | gone: seeding isn't a rule |
| F11. A lister front-runs a bounty's buy | stands for a bounty with no limit |
| F12. A heavy-weight dust stake drags a rival down | fixed: `a_stake_never_lowers_rank` holds, and there is no weight |
| F13. One big holder buys rank, and a stayer keeps a broken route on top | stands, accepted |
| F14. A pump lifts rank while its capital sits in the coin | stands through the market cap; the collateral part is fixed |
| F15. A weightless stake seemed to lower rank | the scenario's baseline was at fault |
| F16. Wash lines steer a bounty released by use | stands, capped at 5% of what the lines paid |
| F17. An opted-in lister was paid above market | gone with the opt-in |
| F18. A copy with far more capital beats backing the original | stands, accepted |

**F1.** A3 lists `b1n` for L's route and launches its own coin, so the route has two curves. Lewis kept a coin per
body on 10 Nov so a fix competes with the broken route. A fresh near copy launched with 30 and unstaked ranks 0
(`copy_report`), and `a_near_copy_outranks_only_with_more_backing` holds.

**F2.** With `KEY_BY_ROUTE`, a near copier lists `b1n` and launches route `r1`'s coin before `b1`'s builder does. No
gradient fixes an ordering. The smallest rule is that only the route's earliest credited lister may launch a route
coin.

**F4 and F5.** A lister's second wallet pays for a call and checks the entry, and a bounty the attacker posts for its
own entry checks both halves of the stake. A contract sees only wallets. What a self-backed entry gets is
bounded by `security_never_exceeds_its_backing`: rank from money the attacker holds in the coin. Since there is no
identity weight, a check from the lister's own wallet is worth what any check is.

**F7.** A broken route keeps the rank of holders who neither call nor sell (Lewis, 10 Nov: "we dont need to recheck the
verifiers job implicitly is to do that"). In `selection_report`, `b1` with L's stake and four users breaks. Each
user's refetch fails, which takes its stake out of the count: the rank falls from 1,072,224 to 832,945 (−22%) with
nobody selling. L's stake keeps the rest. In `coins_fetch_unstaked`, where users hold their coins unstaked, the same
failures move it only from 857,294 to 789,654 (−8%). `a_sale_never_raises_rank` holds, and sales lower a broken
route's rank (`witness_never_a_sale_lowers_a_broken_routes_rank` is reached).

**F8.** Nothing forfeits stake, so an insider who knows of a break sells or unstakes first. A chosen exit delay only
delays it.

**F9.** Release by use closed it: at the deadline each entry's counted lines release a share, so a poster who uses
the route and never confirms can't take the whole bounty back. Both bounty invariants hold on every module. What
release by use releases is small (at most 5% of the USDC the lines paid), and a poster's confirmation releases the
rest. `coins_bounty_lock` is gone.

**F11.** A1 launches `b1n` with 3,000 of its own ahead of P's bounty of 3,000, and sells into the bounty's buy
(`limit_report`). With no limit A1 nets 2,337 UNB units. With a limit of twice the curve's opening price, nothing
fills, P keeps its 3,000, and A1 loses 14. A limit of eight times fills and A1 nets 2,337 again. A limit protects only a
poster who sets one, so the random runs, which post with no limit too, still break
`no_attacker_nets_unb_from_honest_non_traders` on every module.

**F13.** Rank is linear in counted stake, so one holder scores as two holders with the same capital. In `whale_report`,
A1 launches `b1n` with 3,000 (ten times L's stake) and stakes it, and S's fetch checks it: `b1n` ranks 4,756,180 against
`b1`'s 811,638. Then `b1n` breaks, and ten calls each from P and S fail. A day later `b1n` still ranks 4,739,609. The
callers lose nothing, A1 earns nothing, and its 3,000 sells for 2,986. Seventy-two hours after the break (the same steps
in the REPL, then `scTick(w, rank_price_window)`), `b1n` still ranks 4,739,609 and the working `b1` 811,638, which
breaks `a_stayer_cant_keep_a_broken_route_on_top`. Lewis accepted this on 10 Nov. Rank is what is locked, and a broken
route pays its stayer nothing.

**F14.** Collateral is the last-out value (F14's fix), so unstaked capital adds no collateral to anyone. It still
lifts the market cap while it is held (`day_pump_report`): A1 buys 3,000 of `b1` unstaked and holds a day. Rank goes
from 811,638 to 1,529,071 (+88%), is 811,880 a day after A1 sells, and the round trip costs A1 61 in fees.

**F15.** In the first round a stake with no weight looked as if it lowered rank. The invariant's baseline was at fault,
and `a_weightless_stake_raises_rank` (on `coins_before`) shows a weightless stake raises it.

**F16.** Lines from any wallet release a bounty's shares, so a lister's wash calls through a second wallet pull a bounty
toward its entry, and `wash_calls_never_steer_a_bounty` fails on every module. Shares follow the USDC the lines paid,
capped at the burn's 5% of it, which is what a washer that owns the site and the stake can't get back.
`washing_a_bounty_released_by_use_loses_money` passes on `coins_before`.

**F17.** An opted-in lister could be paid above market for its launch coins; locking them fixed it. `BOUNTY_LIMIT`
removed the opt-in and the locked coins on 10 Nov, and `a_bounty_never_pays_a_lister_above_market` now also checks
that a limit order never fills above its limit.

**F18.** See [the pick, and buying rank on a working copy](#the-pick-and-buying-rank-on-a-working-copy-finding-f18).
Accepted as competition on 10 Nov.

**The switches, compared.** Every finding holds alike on every module, except that the route key trades F1 for F2.

## The attacks, step by step

`violations.sh` writes the shortest counterexample the simulator finds for each finding to `violations/`. It tries
runs of 6, 8, … 30 steps with a fixed seed on one thread and keeps the first bound that breaks the invariant. The
format is the fixtures' (`test/coins/fixtures/quint/`), plus a `broken` field that is "" on every step but the last,
where it names the invariant.

**These files are stale.** They were written on 10 Nov 2026 before the fetch bought the coin, before the fetch paid
stakers, before UNB's swap pool and before the 65/30/5 split, and `violations.sh` hasn't been run since. Run it again
before reading them as the current model's attacks.

| File | Module | Invariant |
|---|---|---|
| `F02_route_coin_taken_from_builder.json` | `coins_route_key` | `the_routes_first_lister_launches_its_coin` |
| `F04_rank_without_outside_user.json` | `coins_current` | `security_needs_a_user_outside_the_listers_control` |
| `F05_self_check.json` | `coins_current` | `a_check_comes_from_another_controller` |
| `F07_broken_route_keeps_rank.json` | `coins_current` | `a_broken_route_loses_its_rank_within_the_window` |
| `F08_exit_ahead_of_break.json` | `coins_current` | `no_exit_ahead_of_a_known_break` |
| `F11_bounty_front_run.json` | `coins_current` | `no_attacker_nets_unb_from_honest_non_traders` |
| `F11_bounty_front_run_dev_buy.json` | `coins_bounty_dev_buy` | `no_attacker_nets_unb_from_honest_non_traders` |
| `F16_wash_calls_steer_a_bounty.json` | `coins_current` | `wash_calls_never_steer_a_bounty` |

F13 and F18 come from scenario tests, so their numbers are under [findings](#findings) and in the top section.

## Where the sources disagree

The model follows the graph first, then Lewis's decisions, then the fork, then #236.

**The graph against the fork:**

1. *A bounty for a coin that already trades.* `coin.bounty-launch` lets the approval buy on the curve when the coin
   trades; the fork's R6.3 only has it launch. The model follows the graph, and F11 lives on that path.
2. *Sales capped at the real reserve.* `coin.curve` says so; the fork's R6.4 doesn't. The model caps, as #236 does.
3. *A check never lapses.* `coin.check` says so; R6.8 says only "recorded once". They agree in effect.
4. *A node trades only when its owner asks.* `coin.stake` adds this client rule. It isn't modelled.
5. *The pick.* `rank.pick` adds that the weighted pass rate is reported but doesn't pick, and that capacity applies
   after the pick. The model picks by rank with a 5% exploration share and has no capacity.

**Lewis's decisions against the graph at `c10c1ae`, the fork and #236:**

6. *The fee split.* R4.1's split in the fork is 55/30/5/5/5 (the one the deployed contracts pay), and the fork's `[route_coin]` takes a lister cut and a platform
   cut from the contributor share. The model follows `decide.one-part-to-stake`: 65/30/5, nothing to the server or
   the platform, no lister cut.
7. *What a paid line does with the route's share.* The fork and #236 pay it to holders and the lister in USDC. The
   model pays earlier stake its part of the fixed supply and buys the coin for the payer with the rest.
8. *The rank.* The fork's R8.1 and R8.3, the graph's `rank.security` and `rank.identity` at `c10c1ae`, and #236's
   `CoinStakes.security` read `(Σ_i √s_i)²` with a record threshold. The model has `S = √(Q · M)` with no weight, and
   `M` on the fixed supply as graph PR 6's `rank.score` has it.
9. *Stake age and the unstake delay.* `rank.counted-stake` counts a coin staked for at least 72 hours, and the fork's
   unstake delay is 24 hours. The model weights each lot by the exit delay its staker chose, from the moment it is
   staked. #236 keeps one stake-weighted `since` per wallet.
10. *Bounties.* #236 approves on any claimed line that names the bounty (`named`), then executes. The model releases
    by the poster's confirmation after its own paid call, or by use at the deadline, and fills only within the
    poster's limit.

**The graph and the fork against #236** (`src/coins/` at `36a0923a6`):

11. *Expiry.* #236 has a 30-day `GRADUATION_DEADLINE`, `expire` and `redeem`. The graph and the fork (§103, R6.7a)
    have no deadline and no refund. The model has neither.
12. *Earning starts.* R6.7 says staked coins earn from the next epoch close. #236's `CoinStakes` earns from the moment
    of staking. The model follows R6.7.
13. *The token.* `build.oz-erc20` says OpenZeppelin's ERC-20; #236's `RouteCoin` is hand-rolled. The model's coin is
    an abstract ERC-20.
14. *Fraud.* `fraud.none` says there are no fraud proofs; #236 keeps `RouteStakes` and its `FraudCourt`. The model
    has both as a switch.
15. *Vesting.* `bond.none` says claims are paid whole; #236's `CoinSettlement` vests them 14 epochs. The model pays
    them whole.
16. *The snipe tax's destination.* The graph and R6.6 send it to the burn buffer, which holds USDC; the tax is UNB.
    #236 burns the UNB. The model burns it.
17. *Pool fees with nobody earning.* The graph is silent. #236 burns the UNB and leaves the coins unowned. The model
    holds them until someone earns.
18. *Who a counted line checks.* R6.8 checks the lister when its live listing served the line. #236 checks the
    contributor on any counted line, whoever served it. The model follows #236.
19. *Failed lines.* In #236 a failed line reaches the latest-call record only if someone submits it (`noteFailed`).
    The model sees every failed paid line, which makes F7 milder than it would be under #236.
20. *Graduation.* #236 tries it on the buy that fills the curve; R6.5 lets anyone graduate. The model has a separate
    `graduate`.
21. *The time-weighted price.* #236 uses a 3-hour snapshot ring. The model snapshots every trade.

**The fork against itself:** §101 item 3 still says "a launch that can't graduate in time refunds holders"; §103
replaced that sentence, and R6.7a follows §103. The model follows §103.

## How to run it

```sh
npm i -g @informalsystems/quint@0.33.1          # node 22; quint and node must be on PATH for the scripts
cd unbrowse-settlement/spec/coins

quint typecheck coins.qnt
./check.sh                                       # every result, with its seed: hours on a laptop
SAMPLES=2000 STEPS=20 ./check.sh                 # smaller samples for the rows expected to hold

# one at a time, as check.sh runs them
quint run --main=coins_current --invariant=all_invariants --seed=0x1 --max-samples=10000 --max-steps=25 coins.qnt
quint run --main=coins_current --invariant=no_exit_ahead_of_a_known_break --seed=0x5 \
  --max-samples=10000 --max-steps=30 coins.qnt          # prints the counterexample; --out-itf=<file> writes it as ITF
quint test --main=coins_current --match '^n_' coins.qnt                          # the 21 scenarios of 10 Nov
quint test --main=coins_current --match '^n_the_fix_overtakes_the_broken_route$' coins.qnt   # one scenario
echo selection_report | quint -r coins.qnt::coins_current                         # its numbers

./traces.sh                                      # regenerates test/coins/fixtures/quint/*.json (stale since 10 Nov)
./violations.sh                                  # regenerates violations/*.json (stale since 10 Nov)
```

## The bridge to the contracts

There is no Solidity replay yet, because #236's contracts are being rebuilt. `traces.sh` writes the fixtures one will
run: 13 traces of up to 30 steps, each the counterexample to one reachability witness (a bounty launch, a bounty buying
a trading coin, a snipe, a graduation, a pool trade, a fetch that buys, a withdrawn unstake, a failed paid call, a
refunded bounty from `coins_current`; holders paid and a holder's claim from `coins_before`), plus two random runs.
Seeds are fixed and the simulator runs on one thread, so the same Quint writes the same files. The fixtures in the
repository predate the fetch paying stakers, UNB's swap pool and the 65/30/5 split; run `traces.sh` before relying on
them. `itf-to-steps.mjs` flattens each state into one step with sorted keys, the shape `vm.parseJson` decodes into a
struct. Each step carries the action (`kind`, `who`, `entry`, `key`, `n`, `ok`, `note`), the time, every wallet's and
contract's UNB and USDC, the touched coin's curve, pool and fees, each wallet's held, staked, unstaking and owed
amounts of it, and each entry's lister and liveness.

The replay will be #534's harness (`test/utils/QuintReplay.sol`, `test/lean/QuintTraces.t.sol`) pointed at the
rebuilt contracts:

1. **A `QuintCoinsReplay` base** next to `QuintReplay.sol` declares a `Step` struct whose fields follow the fixture's
   keys in order, reads a fixture with `vm.readFile` and `vm.parseJson`, and maps the model's actors (L, P, U, S, A1
   to A3, `platform`, `swap`) to addresses.
2. **The deployment** is #236's order (`Listings`, `Domains`, `CoinStakes`, `CoinBounties`, `RouteCoins` with
   `CoinPools` over v4-core's test PoolManager, then `CoinSettlement`), plus a UNB/USDC pool at the model's opening
   reserves. Each wallet gets the model's starting UNB and USDC, and L and S list `b1` and `b3` at price 100.
3. **Units.** The model's coin unit is 1,000 coins and its UNB unit 10,000 UNB. The rebuilt contracts should take
   `SUPPLY`, the held-back share and `VIRTUAL_UNB` as deployment immutables, so the replay can deploy them at the
   model's numbers and assert equality. Time maps as `vm.warp(t0 + 60 · minutes)`.
4. **Each step on the chain:** `launch`, `buy`, `sell` and `graduate` are `RouteCoins`' functions; `poolBuy`,
   `poolSell` and `collect` are `CoinPools`'; `stake` (with its exit delay), `unstake`, `withdraw` and `claim` are
   `CoinStakes`'; `post` (with its limit), `approve` and `settle` are `CoinBounties`'; `pay`, `pick` and `qualify` are
   vouchers claimed in one batch, each fetch swapping its share through the UNB pool and buying the coin, or
   `noteFailed` for a failed line; `swap` is a trade in the UNB pool; `feedback` is Arc's
   `ReputationRegistry.giveFeedback`; `list` is a signed listing; `transfer` is an ERC-20 transfer; `tick` warps.
   `break`, `scheduleBreak`, `seed` and `equivocate` change nothing on the chain and only make later lines fail.
5. **After each step** it asserts every field of the step against the contracts, then the model's invariants: UNB and
   USDC conserved, each coin's supply fixed, the stakes contract holding what it owes, the UNB pool never losing.

Where the model and #236 disagree (items 6 to 12 and 15 to 17 under [disagreements](#where-the-sources-disagree)), the
replay fails at the first step that crosses one, which shows which side the rebuild moved. To confirm the replay can
fail at all, change one expected field in a fixture by hand, as #534 did.

## Gaps

- **Simulation only.** A "holds" means no sampled run broke it: in the 11 Nov run, 2,000 runs of 20 steps.
  Nothing is proved.
  A violation needs a short path to be found. Longer paths (a broken route ranked three days beside a working one, a
  big holder alone, a fix overtaking a broken route) are covered by scenario tests. No Apalache run.
- **The background network is fixed.** `NET` wallets with a paid record of 100 each, and a median exit delay of a
  day that the rank reads as a constant.
- **Scale.** Amounts are a few small integers, and one model fetch is about a fifth of the lister's launch buy, so
  read the directions of the scenarios and leave the sizes. Witness frequencies are a random walk's.
- **UNB's pool has no fee, and attackers don't trade in it**, so the profit invariants can count UNB and USDC apart.
- **A line on a coin that can't buy** (not launched, or sold out and waiting to graduate) falls back to the 9 Nov
  split. With no coin at all, the lister takes the whole route share (65%) in USDC. The 10 Nov decisions don't say
  what such a line pays.
- **Profit is marked to an immediate sale.** `no_attacker_nets_unb_from_honest_non_traders` stops applying once any
  honest wallet trades, and every fetch that buys counts as a trade, so it doesn't measure losses honest users accept.
- **The pick in the random runs** explores to the first unranked entry in set order, and has no capacity.
- **Exit delays** are one of three; the stake age and the fixed unstake delay are only in `coins_before`.
- **Reputation** is a sum of writer-weighted scores with no ERC-8004 tags, revocation or responses, and only the
  weighted modules read it.
- **Left out:** the free-failure cap's count (every failed line is free); deposits, vouchers, claim windows and Merkle
  proofs; v4 ticks and hooks; bounty matching beyond one site per route; who proves fraud and why; the website escrow
  paying out; UNB stakers and the burn's swap.
- **Not run by `check.sh`:** `coins_alone`, `coins_weighted_small` and `coins_fetch_unstaked` are not sampled, and
  `a_stayer_cant_keep_a_broken_route_on_top` isn't checked.
- **Stale outputs.** The fixtures and `violations/` predate the second round of 10 Nov.
- **No Solidity replay yet** ([the bridge](#the-bridge-to-the-contracts)).
