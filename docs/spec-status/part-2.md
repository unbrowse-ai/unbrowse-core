# Spec status, part 2: §6 to §11, Annex A and Annex C

> **Status, 11 November 2026.** This page describes the contracts and node as they are built and deployed: the
> five-way fee split, the entry bond and the route pool. A route-coin design is proposed to replace that economy
> (unbrowse-papers PR 105; modelled in Quint in [`unbrowse-settlement/spec/coins/`](../../unbrowse-settlement/spec/coins/README.md)).
> It is not adopted and nothing here implements it. `papers/` in this repository is a copy of the papers as merged, so
> it changes only when that PR merges.

Where the code on unbrowse-core main stands against the protocol specification, [`papers/protocol.md`](../../papers/protocol.md) (draft of
29 October 2026, which predates route coins; the current design is `protocol/spec/` in unbrowse-papers and has no
entry bond), for the entry bond, serving, bounties, supply, the constitution and launch, and for every parameter
in Annex A and every open item in Annex C. Part 1 covers §0 to §5.

Each requirement has the side the spec says it binds (*contract*, *client*, or none marked), a status, and evidence.
Statuses:

| Status | Meaning |
|---|---|
| **built** | a code path does what the rule says; the evidence is that path or a test of it |
| **partly** | some of the rule is built; the gap is in one line |
| **differs** | built another way; how is in one line |
| **not built** | nothing in the code does it |
| **n/a** | launch, governance, disclosure or off-chain process the code can't hold, or a rule the spec marks removed |
| **unknown** | the code that would decide it isn't in this repository; what would decide it is said |

The checks were first made on commit `e8f59f82` (Merge #85) by reading the code, not the docs, and the rows were
re-checked against `main` at `f30d4264` on 3 November 2026. Rules the papers have since retired (spec §79: no relayer,
no pay on fetch; §80: no reserve builders part) are **n/a**, and say so. Rule texts follow the papers' staging at faa967d. Settlement is deployed on Arc testnet
(`unbrowse-node/app/networks/arc-testnet.json`); mainnet's network file has `"deployment": null`.

## Summary

| Section | built | partly | differs | not built | n/a | unknown | Rules |
|---|---|---|---|---|---|---|---|
| §6 The entry bond, capacity and forfeit | 26 | 1 | 1 | 2 | 6 | 0 | 36 |
| §7 Serving | 15 | 7 | 0 | 0 | 7 | 0 | 29 |
| §8 Bounties (spec §80, §84, §88) | 20 | 0 | 0 | 0 | 15 | 0 | 35 |
| §9 Supply, allocation and distribution | 2 | 2 | 0 | 5 | 23 | 1 | 33 |
| §10 What no version may change | 10 | 1 | 0 | 2 | 3 | 1 | 17 |
| §11 Launch | 0 | 0 | 0 | 1 | 13 | 0 | 14 |
| **All** | **74** | **11** | **1** | **10** | **66** | **2** | **164** |

Of the 67 n/a, 46 are rules the spec marks removed or retired (R6.18, R6.19, R6.22, R6.30, R7.2, R7.7, R7.8, R7.10, R7.14,
R8.7, R8.8, R8.13 to R8.25, R9.5 to R9.11, R9.12a, R9.13, R9.17 to R9.26, R10.8, R11.2). The other 21 are launch,
governance, disclosure or owner decisions.

Annex A, against the papers' `protocol/params.toml` at staging faa967d: of 132 parameters, 84 match the code, 10
match in part, 1 has another value in the code, 19 have nothing in the code yet, 16 are launch or owner decisions or
left open, and 2 are unknown; 12 more keys the papers retired are kept as **retired**. Annex C: of the 19 open
parameters, the code has already settled 10 (`fees.suggested_detail` at §77.1's interim 0.01 USDC, `escrow.wait` at
14 epochs, `fraud.detector`, `fraud.proof_system`, in effect `liveness.reports`, `privacy.relay` and
`escrow.unclaimed`, and as client defaults `rating.payer_weight`, `rating.decay`, `rating.canary_penalty`).

### What matters most to an owner

1. **The bond is stake on routes, from zero, with no price** (spec §85, R6.24). Half of every claim of a listing
   wallet is staked on the claim's routes; stake taken off a route cools 30 epochs and then comes back with no second
   wait. Settlement is immutable (core #94), so this is a new deployment peers move to.
2. **The contracts have no privileged role** (R10.3, R1.10). No contract has an owner or admin. The pool and every
   other address are fixed at construction, and a site's wallet is proven by DNSSEC or bound by HTTP witnesses.
3. **A failed call is free within the free-failure cap** (R4.20, R10.4). A payer fails for free up to 25% of its lines
   over 30 epochs, 5 times while it has fewer than 20; past that a failed line pays in full. The false-fail gate
   (R4.26, R4.27) isn't built.
4. **Fraud proofs forfeit the bond** (R6.15, R6.16): two conflicting listings, a leaked credential or a skill that
   calls a site. There is no join price for a conviction to raise (R6.6 retired by spec §85). The bond is keyed by the node key's address, not by
   its ERC-8004 identity (R6.2), and Settlement doesn't notice an identity changing owner (R6.21).
5. **Bounties are built and ship in every deployment** (§8, R8.11 decided 4 November 2026). `Bounties.sol` holds bounty
   stakes, released by the poster's named call as its line is claimed (spec §84). **Nothing else of the token's side is in this
   repository** (§9): there is no rewards reserve, genesis allocation, team or treasury locks or trade tax. The mainnet UNB's source isn't here, so its supply
   and mint can't be checked (R9.1, R10.2).
6. **Capacity isn't enforced** (R6.12). `Bond.capacity` is written and fuzzed; nothing calls it.
7. **Every write is its writer's** (spec §76, §79). There is no relayer and no write fee: each node pays its own gas
   in USDC on Arc, and a payee with no gas is paid by the payer's backstop claim (R3.22).
8. **Liveness is each node's own** (R7.11, R7.21). A caller sets an entry aside from its own failed tries, at once,
   and keeps the count across restarts. It takes a site's listings from one source when only one answers. Per-peer
   budgets bound what a node answers (R7.18, R7.26).

## Where the evidence lives

| Short name | File |
|---|---|
| `LeanSettlement` | [`unbrowse-settlement/src/lean/LeanSettlement.sol`](../../unbrowse-settlement/src/lean/LeanSettlement.sol) |
| `Bond` | [`unbrowse-settlement/src/lean/Bond.sol`](../../unbrowse-settlement/src/lean/Bond.sol) |
| `FailureCap`, `Listings`, `FraudCourt`, `RouteStakes`, `RoutePool` | [`unbrowse-settlement/src/lean/`](../../unbrowse-settlement/src/lean/) `<name>.sol` |
| `UnbPool` | [`unbrowse-settlement/src/lean/Pool.sol`](../../unbrowse-settlement/src/lean/Pool.sol) |
| `UNB` | [`unbrowse-settlement/src/lean/UNB.sol`](../../unbrowse-settlement/src/lean/UNB.sol) |
| contract tests | [`unbrowse-settlement/test/lean/Settlement.t.sol`](../../unbrowse-settlement/test/lean/Settlement.t.sol), [`Bond.t.sol`](../../unbrowse-settlement/test/lean/Bond.t.sol) |
| `chain::`, `share::`, `api::`, `network::`, `listing::`, `peers::`, `recipe::`, `autolist::`, `store::` | [`unbrowse-node/app/src/`](../../unbrowse-node/app/src) `<name>.rs` |
| `node.rs`, `admission::`, `position::`, `providers::`, `site::`, `body::` | [`unbrowse-node/crates/net/src/`](../../unbrowse-node/crates/net/src) `<name>.rs` |

---

## §6. The entry bond, capacity and forfeit

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R6.1 | One refundable bond per listing wallet, covering its keys, nodes, entries and serving; callers and sites bond nothing | contract | **built** | `LeanSettlement._bond` holds one `BondState` per address; a wallet joins only when an entry is credited to it (`creditEntry`, `relistEntry` → `_join`). A server that never listed has base 0, so nothing is withheld; `test_holding_needsNoBond`. The bond is refundable: `leave` returns it whole after `unbondEpochs` (R6.14). Keyed by address, not `agentId` (R6.2) |
| R6.2 | The bond is UNB in Settlement keyed by the ERC-8004 `agentId`; no price feed, no rescaling | contract | **differs** | Keyed by the address that lists (`_bond[msg.sender]`), not by `agentId`; Settlement never reads the identity registry. UNB, no feed, no rescaling: as the spec says |
| R6.3 | No per-route listing or holding pledges | contract | **built** | Listing writes nothing to the chain (R2.15); `holdRoute` locks nothing; `test_listing_needsNoBondUpFront`, `test_delist_unbondsNothing`. The `Released` event left from pledges is never emitted |
| R6.4 | Retired (spec §85): the bond price, its opening price, floor and join-rate rule | contract | **removed** | `bondPrice`, `bondOpen`, `bondFloor`, `_accrue`, the join window and `Bond.next`/`closePrice` are gone; the constructor takes no bond price |
| R6.5 | Retired (spec §85): the join price | contract | **removed** | `Bond.joinPrice` and `joinPriceNow` are gone; `_join` records a join and prices nothing (`test_leave_listingAgainJoinsAgainForNothing`) |
| R6.6 | Retired (spec §85): fraud in the join pressure | contract | **removed** | `_fraudsThisEpoch` and `Bond.joinPressure` are gone; a fraud proof still forfeits the bond (R6.16) |
| R6.7 | Retired (spec §85): the price rule's integer computation | contract | **removed** | `ALPHA_BPS`, `FALL_BPS`, `FRAUD_WEIGHT`, `MIN_MEAN_JOINS`, `JOIN_WINDOW`, `MAX_CATCHUP` are gone |
| R6.20 | Retired (spec §85): re-sizing the opening price and floor | owner | **removed** | `chain::BOND_FLOOR` and the deploys' bond arguments are gone. `chain::BOND_OPEN` and the test-only `post_bond` are gone too. `Domains` prices nothing off the floor since §85 item 6: answer deposits are `STAKE_BPS` of a witness's pledged own counted stake, and the request deposit and witness fee are USDC constructor values |
| R6.8 | No bond to list; it fills only as stake: the bounty builder's part on the bounty's route, 50% of every claim staked on the claim's routes pro rata, top-ups the wallet signs; no target; unstake any time | contract | **built** | Listing posts nothing (R2.15); `Bounties._payOut` stakes the builder's part through `LeanSettlement.bounty(…, builder)` and `RouteStakes.stakeFor` (R8.10); `_withhold` swaps `⌊s·c⌋` through `poolBuy` and stakes it per route (`Owed` carries each line's route; `Bond.routePart`); `RouteStakes.stakeOn` tops up; `test_withholdingAppliesToEveryClaimWhateverTheBond`, `test_withheldUnbSplitsAcrossTheClaimsRoutesProRata`. When the swap can't be made the half waits as USDC for `stakeHeld` (R6.9), never paid out. |
| R6.9 | `w = ⌊s·c⌋` of every claim; the UNB bought is the wallet's stake on the claim's routes, from the next close; only unstaking returns it | contract | **built** | `_withhold` (`Bond.withheld`), `RouteStakes.stakeFor`; `testFuzz_withholdingPaysExactlyTheRestOfHalf`, `test_zeroStart_withholdsHalfAndStakesItOnTheClaimsRoute`, `test_aBatchStakesAtLeastAsMuchAsLineByLineClaims`, `testFuzz_withholdConserves`. A claim is never paid in full because its swap failed (spec §92 item D9): the half waits as USDC per wallet and route (`heldOn`), is staked by the wallet's `stakeHeld` at most 0.5% of the pool a swap, and is forfeited by a fraud proof; `test_batchingPastTheImpactLimitStillWithholdsExactlyHalf`, `test_aFraudProofForfeitsTheHeldUsdc`, `invariant_heldBufferIsEveryWalletsHeld`. "A wallet that lists" is read at the line's epoch (`_lists`, `BondState.leftAt`), so leaving for the length of a claim withholds the same; `test_leavingForTheLengthOfAClaimWithholdsTheSameHalf`. Only a deployment with no pool withholds nothing |
| R6.10 | Retired (spec §85): the join epoch and base price | contract | **removed** | `_foldBase`, `Bond.basePrice`, `BondState.base/baseEpoch/atBase/counted/joinedEpoch` are gone |
| R6.11 | No role needs the bond in full; a short wallet has at stake only what it filled | contract | **built** | Listing at zero (`test_listing_needsNoBondUpFront`); serving paid by `_payHolders` with no bond or hold record (`test_servingShare_aReleasedHoldStillPaysTheNamedServer`). What is at stake is moot while nothing forfeits (R6.16) |
| R6.22 | Retired by spec §71: the fee-share target | contract | **removed** | `Bond.target`, `fillWeight`, `refFees`, the φ ring and aggregates and `phiBar` are gone; since §85 there is no base either, and `requestUnbond` is gone |
| R6.23 | A top-up is the wallet's own `stakeOn` naming a route, its UNB from any address; no backer is recorded | contract | **built** | `RouteStakes.stakeOn` takes what the wallet's free UNB doesn't cover from `msg.sender` (`LeanSettlement.topUp`) and stores no backer; `test_pool_aTopUpSendsOnlyWhatTheStakeNeeds` |
| R6.24 | The bond is the wallet's stake on routes, all its own, cooling included; `stakeOn`/`unstakeFrom`; stake taken off cools `claims.unbond`, then leaves the bond, the wallet's to withdraw or stake again; a conviction zeroes every route stake | contract | **built** | Stake a proof froze and gives back cools too (`RoutePool.coolBack`, `test_unfrozen_stake_cools_before_it_leaves_the_bond`). `RouteStakes.stakeOn`/`unstakeFrom`/`release` over `RoutePool`; `LeanSettlement.bondOf` reads `S_a` from `assigned` and returns `(bond, filled, cooling, joined, left)`, and `unbond(amount)` pays UNB out of the bond with no second wait; `filled − bond` is free to withdraw; `test_unstakedUnbIsWithdrawableAfterCoolingWithNoBaseKept`, `test_unstakedUnbStakesAgainWithoutATopUp`, `test_pool_stakeStaysUntilTakenOffAndCooled`, `invariant_stakeStaysWithinTheBond`. All of the bond is the wallet's own stake (spec §89). Whether a listing wallet may unstake below some amount is OPEN (owner) |
| R6.25 | Each paying line's contributor share `c`: `⌊0.7c⌋` to the serving entry, the rest to its route's pool; all of `c` to the entry with no counted stake | contract | **built** | `_claim`, `Bond.entryPart`/`poolPart`, `RouteStakes.line`; a route is `keccak256("unbrowse/entry/" ‖ routeId)` (`Listings.routeKeyOf`); `testFuzz_pool_theSplitConservesTheContributorShare`, `test_pool_noCountedStakeAllToTheEntry`, `testFuzz_poolSplitConserves`. A failed line past the free-failure cap splits the same way and is never a check (`test_freeFailure_aChargedFailureIsNeverACheck`); one within it pays neither (R4.22) |
| R6.26 | The pool is paid pro rata to counted weight through one running sum per route; dust stays; earnings are claims that vest and forfeit; not detail fees | contract | **built** | `RoutePool` (`acc`, `debt`, `owed`, `held`, scale 10³⁶); `LeanSettlement.collectPool` pays through `_withhold` and emits no `Claimed`; `testFuzz_checksAndLapsesMatchTheModel`, `test_twoStakersShareTheRoutesPoolProRata`, `invariant_routePoolsPayWithinThePool`. A convicted wallet's uncollected earnings are burned (`clearVoid`, `due`) |
| R6.38 | Earned stake (the withheld part of a claim, a builder's part of a bounty) weighs `a·earlyMult(U_r)/B`, fixed when staked: 12x on an unpaid route, the extra halving every 693 USDC of the route's paid use `U_r` (counting lines, R4.33); top-ups and a poster's stake weigh their UNB; unstaking keeps the weight per UNB; everything but the pool reads UNB (spec §93) | contract | **built** | `RoutePool.earlyMult`/`earnedWeight`/`weightOf`, `Route.paid`, `Stake.wAmount`/`wWarm`; `RouteStakes.stakeFor`, `weightOf`, `earlyHalflife`; `EarlyWeight.t.sol`, `test_withheldStakeIsEarnedAndWeighsEarlyWhileATopUpWeighsItsUnb`. Narrower than the spec (10 November 2026, owner-tunable): earned stake weighs early only when its source added paid use, read per contributor from the transaction's own lines (`RouteStakes._source`); a bounty's builder part, a server's share, a skill's or non-counting line's withheld half and withheld USDC staked later weigh their UNB (`test_earned_stake_from_a_line_that_added_no_paid_use_weighs_at_par`, `test_withheld_usdc_that_waited_is_staked_at_par`, `test_a_bounty_from_a_wallet_the_chain_cannot_link_builds_at_par`) |
| R6.27 | Stake counts once the wallet has checked the route, and keeps counting until it is taken off, forfeited or its identity moves (spec §91): its entry served a claimed passed line another identity paid, or it paid another identity's entry at its price, and it counts from the next epoch's close. No timer, no refresh | contract | **built** | `RoutePool.line`/`check`/`_check`, the warm-up (`warmAcc`), each entry's first-check epoch (`checkedAt`, `RouteStakes.checkedAtOf`); `testFuzz_checksAndLapsesMatchTheModel`, `test_aCheckMakesStakeCountUntilItIsTakenOff`, `test_aRecheckKeepsCountingAndStakeStakedBeforeTheCheckCountsFromItsClose`, `test_aRouteIdleForAThousandEpochsClaimsInBoundedGas`, `test_aCheckThroughTheEntryAfterTheFraudIsNotReached` |
| R6.28 | A wallet takes back at most `c` on a line, as server and staker together | contract | **built** | Follows from R6.25 and R6.26; asserted in `testFuzz_pool_theSplitConservesTheContributorShare` and `test_twoStakersShareTheRoutesPoolProRata` |
| R6.29 | A payer may claim its own check, carrying the entry's signed listing, and it counts only at the listed price; a check may come from a fresh payer wallet the staker signs for | contract | **built** | `FraudCourt.check` and `Listings.showAndClaim` carry the listing and its terms in full; `FraudCourt.listedPrice`/`priceOf` read the price from the canonical terms the node signs (`listing.rs`); `RouteStakes.payerDigest` (`test_check_aWalletWithNoEntryStakesChecksAndEarns`, `test_check_fromAFreshPayerWallet`, `test_check_aDustPricedCopyDoesntCountAgainstTheListedPrice`, `test_check_theListedPriceIsReadFromCanonicalTerms`). A fresh payer wallet must send the check itself |
| R6.30 | Retired by spec §89 (4 Nov 2026): delegation to a wallet, vault shares, the commission κ | | **removed** | No code: `delegate`, `undelegate`, `withdrawExit`, `setCommission`, `split` and the vaults are gone from `RouteStakes`; `test_noDelegationEntrypointExists`, `invariant_theRouteStakesHoldNoUnb`. A holder that wants pool earnings stakes on a route itself (R6.27) |
| R6.31 | A proof takes the stake of backers whose checks went through the fraudulent entry, as of the fraud, cooling included, up to `backing_cap` × the fraudster's own bond pro rata; no submitter exemption | contract | **built** | `RoutePool.check` keeps the epoch of each wallet's first check through an entry (`checkedAt`), and a proof reaches stake whose wallet checked through its entry at or before the fraud (spec §91 item 3). Differs (10 November 2026, owner-tunable): the cap is `BACKING_CAP_BPS` 7,500 of the fraudster's bond, not 10x, held earnings burn in the stake's share, and a bond under `MIN_BACKING_BOND` (1,000 UNB) opens no proof (`test_a_self_conviction_costs_backers_no_more_than_the_fraudster_loses`, `test_fraud_aDustBondSelfConvictionReachesNoBacker`) |
| R6.32 | The reporter's share is of the fraudster's own bond only (all of the bond is its own since spec §89); self-reporting never pays | contract | **built** | Settlement pays 25% of the whole bond to the court; `FraudCourt.close` pays the earliest commitment revealed or burns it; `testFuzz_fraud_selfReportNeverProfits`, `test_fraud_theFirstValidCommitmentWinsTheShare`, `test_fraud_aRevealWithNoCommitmentConvictsAndBurnsTheShare` |
| R6.33 | Backers whose stake is taken are marked for `mark_epochs`; while marked, pool earnings are burned when collected, all of them | contract | **built** | `RouteStakes._mark`, `marked`, `collect`; `test_fraud_aMarkedBackersEarningsAreBurned`; a backer is marked for the share of its frozen stake the proof burned, of `mark_epochs` (10 November 2026); Gap: `convict` also marks the fraudster, and R6.33 says only backers whose stake was taken are marked |
| R6.34 | The accident vote: frozen for `vote_epochs`, earnings held, committed and revealed juror votes, a quorum majority spares backers; a juror's own counted stake is at least `fraud.juror_stake` in every epoch of the last 90 | contract | **partly** | `FraudCourt.commitVote(pair, c, routes)`/`isJuror`, `RoutePool` `run`/`runStake` (stake counted without a lapse, lowered on unstake, additions credited from the next run, which taking all of it off and checking again starts), `RouteStakes.heldOn`, Settlement's `entriesOn`; `ListingsVoteTest`, `test_juror_ownStakeCountsOnlyOnceItHasCountedThroughout`, `test_juror_theClockCreditsOnlyStakeThatWasThereThroughout`. Gap: `fraud.juror_stake` is OPEN (owner), a constructor value deployments pass as 0 until it is set; a juror's counted stake is all its own (spec §89) |
| R6.35 | A node MAY verify by use: stake `agent.auto_stake` across the routes its agents pay for, one check for stake that isn't counting, self-submit check lines, let the agent pick routes within `agent.check_budget`, and show the risk | client | **built** | `autostake.rs` (`targets`, `moves`, `submit_now`, `net_per_unb`, `pass`, `candidates`, `verify`, `backing`), the verifier's `check_due`; `auto-stake` CLI, `setAutoStake`/`set_auto_stake`, the window's Earn from routes I use; turning it on needs a budget above 0, which the node never picks (`earn_from_use`, spec §76.1 item 3); agent tools `unbrowse_verify_candidates` and `unbrowse_verify`; tests `stake_follows_paid_use`, `rebalancing_takes_off_unused_routes_and_ignores_drift`, `a_counted_stake_leaves_todays_lines_to_the_batched_claim`, `candidates_rank_by_take_per_unb_less_checks`, `picks_share_the_budget_and_checks_keep_to_the_check_budget` |
| R6.36 | A leaked credential is prevented, detected, proven and taken down | contract, client | **built** | Prevent: `recipe::of_route` runs the pinned detector (`unbrowse_detector`) on the exact bytes a listing publishes, and `list_route` refuses a recipe it flags. Detect: every fetched body is scanned before it runs or is kept (`share::fetch`), a flagged one set aside and recorded (`leak::found`). Prove: the SP1 leak prover, committed and revealed to `FraudCourt.revealLeak` (`leak::pass`), the leaker's bond alone forfeited (`RouteStakes.forfeitLeak`). Take down: on `Leaked` the node stops serving and seeding the body and never pays for it again (`leak::take_down`, `leak::taken_down` in `share::release`); the event names the domain hash. `test/lean/Leak.t.sol`, `LeakGroth16.t.sol`. The detector's per-pattern false-positive rates are a release matter, not code |
| R6.12 | Capacity `K_a = $2.00 + 0.2·V_a` a day; clients skip a wallet over it | client | **not built** | `Bond.capacity` exists and is fuzzed (`testFuzz_capacityIgnoresStake`); nothing calls it, and `api::network_goal` checks no capacity. When built, `V_a` counts the full contributor share of the lines a wallet's entries served, whatever the route pool took (R6.26): the `Claimed` amount, not net of `Pooled` |
| R6.13 | Capacity reads no price and no stake; the audit and an on-chain refusal are OPEN | client | **not built** | Follows R6.12. `Bond.capacity` takes no stake input |
| R6.14 | A claim is withdrawable 14 epochs after; vested claims never clawed back; a leaving wallet unstakes its whole bond, back after 30 epochs; unbond exceeds vest | contract | **built** | `_vest`, `withdrawVested`, `VEST_EPOCHS` 14; the constructor refuses `unbondEpochs <= VEST_EPOCHS`; `leave` needs its stake off its routes, where it cools; `test_leave_needsItsStakeOffItsRoutesAndCoolsItThere`, `testFuzz_aWalletGetsBackExactlyItsOwnUnb` |
| R6.15 | Provable fraud: two conflicting signed statements, a body holding a credential, or a skill that calls a website; anyone submits; a node MUST scan a body for secrets before publishing | contract | **built** | (a) `FraudCourt.reveal` takes two listings of one route and version with different bodies, signed by the identity's wallet itself, never a key it granted (`_evidence`; the owner decided issue #184, so a stolen payment key can't forfeit the bond: `test_aStolenPaymentKeyCantForfeitTheBond`), about an entry of the wallet's on the route. (b) `FraudCourt.revealLeak` takes a zero-knowledge proof of the pinned detector's run over the body a signed listing names (`crates/detector`, the SP1 prover). (c) `FraudCourt.revealSkill` takes a skill's body (its SHA-256 is the listing's content id) and the byte where it holds a request's address (spec §76.2 item 7). (b) and (c) share one commitment, reveal and penalty: the contributor's own bond forfeited, its entries on the route taken down (`RouteStakes.forfeitLeak`, R6.36), skills' lines included, and no backer reached (`test/lean/Leak.t.sol`, `test/lean/Granted.t.sol`). The node's part is built: `recipe::of_route` refuses a recording that still carries a credential. A domain witness's false answer is no fraud kind: a re-check takes only its answer deposit, held by `Domains` apart from its bond (R4.15) |
| R6.16 | A committed, revealed fraud proof forfeits the whole bond and every vesting claim; 25% of the whole bond, all of it the fraudster's own (spec §89), to the earliest commitment revealed within `claims.vest`, paid once no earlier one can be revealed | contract | **built** | An expired commitment may be made again, and an earlier commitment revealed after an uncommitted reveal moves the proof's fraud epoch back to its own (10 November 2026; `test_fraud_anExpiredCommitmentCanBeMadeAgain`, `test_fraud_anEarlierCommitmentMovesAFrontRunProofsEpochBack`). `FraudCourt.commit`/`reveal` (a commitment older than `VEST_EPOCHS` is void), `close` (decides at `VOTE_EPOCHS`, pays after `VEST_EPOCHS`), `RouteStakes.convict`, `LeanSettlement.forfeit`; `test_fraud_forfeitsTheWholeBondAndPaysTheCommittedReporter`, `test_fraud_aCommitmentNotRevealedWithinTheVestIsVoid`, `test_fraud_anEarlierCommitmentRevealedAfterTheVoteStillTakesTheShare`. Audit 2026-11-02 (R-1, R-3, R-7): the commitment binds the evidence; a smart account's signature can be pinned; and since issue #184 no granted key counts as evidence |
| R6.17 | Only a fraud proof forfeits; a vote only releases what a proof froze; forfeits are burned | contract | **built** | `LeanSettlement.forfeit` answers the route stakes alone, which act on a court conviction; `decide` only spares |
| R6.18 | Removed (spec §79): no relayed writes | | **n/a** | Retired by spec §79. Each write is sent by the node's own key, and several calls go as one transaction through Arc's Multicall3From where the chain runs it (`rpc::batch`) |
| R6.19 | Removed (spec §79): no write fees from a payout | | **n/a** | Retired by spec §79. The claimant pays gas itself; the node waits until a batch's gas is at most 10% of what it pays (`chain::CLAIM_GAS_SHARE`, `ClaimWhen`). A payee with no gas is paid by the payer's backstop claim (R3.22) |
| R6.21 | Settlement records `ownerOf(agentId)` and treats a change of owner as leaving; nothing of the record passes; clients check the owner before ranking | contract, client | **partly** | Client: `listing::verify` reads the identity's current owner (`identity_key`, `erc8004::owner_of`) and requires it to have signed the listing and be the entry's contributor, so a moved identity's listings stop checking. Contract: not built (Settlement reads no registry; `unbrowse-settlement/README.md` §12) |

## §7. Serving

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R7.1 | Any node holding a body MAY serve it: the contributor's nodes from its metadata, a host it names, or a seeder | client | **partly** | `share::held` (own listings and kept bodies); `share::fetch` asks the contributor's nodes from `registry.identity` first, then the table's providers. A host the contributor names: not built |
| R7.2 | Removed (no ring) | | **n/a** | Removed |
| R7.3 | A host or seeder needs no bond or record; paid as a server; a silent provider is dropped | client | **built** | `_payHolders` pays a named server with no hold or bond (`test_servingShare_aReleasedHoldStillPaysTheNamedServer`); `Providers::failed` |
| R7.4 | The server sees which body; a client MAY fetch through a relay; how is OPEN | client | **n/a** | Open (`privacy.relay`). Bodies are fetched straight from the provider (`Net::fetch_body`) |
| R7.5 | A body is released only on payment: a voucher covering the fee, after checking the deposit, pending withdrawals, the agent key and the free-failure cap | client | **built** | `share::release` → `network::verify_body_voucher` (`check_body_voucher`, `chain::check_agent`, `chain::spendable`, epoch, nonce), then `chain::fail_free`: the server notes whether a failure would be free, and serves either way (R4.24) |
| R7.6 | The server of a passed line gets 5%; a failed line within the cap pays nobody, past it pays as passed; no cost floor | contract | **built** | `HOLDERS_PCT` 5, `_payHolders`, an unserved share burns with the remainder; `test_servingSharePaysTheNodeThatServed`, `test_claim_noHolders_theirShareBurns`. A failed line within its payer's free-failure cap pays nobody when claimed, and one past it pays its server like a passed one (R4.22). No cost floor |
| R7.7 | Removed (no holder sets) | | **n/a** | Removed |
| R7.8 | Removed | | **n/a** | Removed |
| R7.9 | Find listings in the table and providers from metadata and the table; ask the fastest; no body is a failed use and the next entry is tried; none serving falls back to the browser | client | **partly** | `api::network_goal` (listings via `peers::find_signed`, candidates in fee order, each tried); `api::call_entry` writes a failed line (`network_line(entry, None, false)`); with none left the browser learns. Gap: providers are asked in a fixed order (contributor's nodes, then the table's), not the fastest first |
| R7.10 | Removed (no holder lookup) | | **n/a** | Removed |
| R7.11 | A try with no body is a failed use naming the request; clients detect dark entries from receipts and drop them 1 epoch later; reports OPEN | client | **partly** | A try no provider served writes a failed line (`api/call.rs` `call_entry`), and the entry is dark for that epoch: each caller counts it from its own tries (`share::Dark::served_nothing`, `share::tried`), kept across restarts (`Dark::open`). Gap: the entry is off at once for the rest of the epoch, not one epoch later; a caller judges from its own tries, not others' receipts; and the failed line names no server or request |
| R7.12 | On its `k`-th dark epoch an entry is off for `min(2^(k−1), 32)` epochs | client | **built** | `share::Dark::off_until` with `unbrowse_net::exclusion` (`providers::MAX_EXCLUSION` 32); counted per entry, cleared by a served body, kept across restarts (`Dark::open`, `Share::kept`); test `an_entry_that_serves_nothing_is_skipped_on_the_doubling_schedule` |
| R7.13 | Going dark never forfeits; it costs picks and fees | client | **built** | Nothing forfeits; `network_goal` and `call_entry` skip an entry while `off_until` is set. The pass-rate cost waits on R5.16 |
| R7.16 | A dark default entry loses the default through its pass rate | client | **partly** | A default is kept per route (R5.16, R5.17), and while it is dark callers skip it for the next entry (`share::Dark::off_until`, read in `api::network_goal` and `api::call_entry`). A failed line claimed past the free-failure cap now counts as a non-pass (`Claimed.passed`). Gap: a try that gets no body, or fails within the cap, never reaches the chain, so it isn't a non-pass in the shared pass rate |
| R7.14 | Removed (no genesis seats) | | **n/a** | Removed |
| R7.15 | No secrecy promised; a copy is a later listing and loses ties | | **n/a** | A statement. Bodies are kept in plain (`recipe::save_body`); a copy is a later listing of the same entry, and the earliest is credited (R2.18) |
| R7.17 | Redundancy from competing entries and relearning; a fallback to the browser is relearned and listed again | client | **built** | `network_goal` tries every matching entry before the browser; a learned route is listed by `autolist` once it has earned it (`DAYS_EARNED` 3 or `RUNS_EARNED` 5 in `used` mode) |
| R7.18 | Seed with a signed provider record; valid 1 hour, refreshed every 20 minutes; at most 20 providers; per-peer query limits; unregistered nodes ignored; light mode doesn't seed; a clean stop withdraws its records with a signed leaving notice | client | **built** | `Net::provide_body`, `share::provide` and `share::keep` (only after a passed use); `Config::new` (`provider_ttl` 1 hour, `provider_refresh` 20 minutes); `MAX_BODY_PROVIDERS` 20; `StoreInserts::FilterBoth` with admission; light mode skips; only bodies it would serve are announced (on disk, not set aside), and the body store is bounded by `storage_gb`, pinning its own and lately used bodies and withdrawing each one it lets go (`share::trim`, the informative note); `Net::stop` (`leave`, `goodbye_from`, `said_goodbye`) from `peers::leave` on SIGTERM, SIGINT, SIGHUP and an update's hand-over; tests in `crates/net/tests/offline.rs`. Differs: records are libp2p's own, authenticated by the connection, not signed records. Per-peer limits: a token bucket per peer for the Kademlia streams it opens, closed unread past it (`budget::Gated`, `KAD_RATE` 512 then 32 a second, strangers sharing 1,024 then 64), test `a_peer_flooding_table_queries_is_refused_at_once_and_others_are_answered` |
| R7.19 | A client MUST check every body against the listing's content id; a mismatch is a failed try, never paid or used | client | **built** | `share::fetch` → `recipe::verify_body`; a mismatch sets the provider aside and asks the next; if all fail the line written is a failed one |
| R7.20 | A provider that answers nothing or serves a wrong body is dropped on the doubling schedule up to 32; an entry is dark only when none serves | client | **built** | `unbrowse_net::Providers` (`failed`, `usable`, `served`), kept across restarts (`Providers::open`); `NoBody { dark: true }` when no provider serves the body: every one asked failed, every one known is set aside, or the lookups found none (`share::no_provider_left`); a lookup that errored is the caller's own failure; tests in `providers.rs`, `entry_dark_only_when_providers_served_nothing`, `an_entry_whose_providers_are_all_set_aside_is_dark` |
| R7.21 | Site key `/unbrowse/site/<registrable domain>` from the public suffix list; R7.18's limits; listings from at least 2 distinct identities, each checked, merged and ranked locally | client | **partly** | `site::site_of` (psl), `site::site_key`; `Net::find` (one node per identity, up to 8); `peers::find_signed` → `listing::verify`; merged in `network_goal`. Gaps: listings from one identity are used too (`Found.checked` is reported, never required); a site lookup takes up to 32 providers (`MAX_PROVIDERS`), not 20 |
| R7.22 | A peer is a node; one identity MAY run 16, each in its metadata, sharing its record | client | **partly** | Admission refuses an index of 16 or more (`Rules.nodes_per_identity`, `admission::admit`); one identity counts once (`Net::find`). The node always runs as index 0 (`peers::INDEX`). Nodes of one wallet share its deposit through its agent-key grants (`owner_nodes.rs`), not its identity |
| R7.23 | Kademlia `/unbrowse/kad/1.0.0`, k 20, α 3, disjoint paths; client mode when light or unreachable; relays and hole punching | client | **built** | `KAD_PROTOCOL`; `kad::Config` in `Net::start_with_bodies` (replication k, parallelism α, `disjoint_query_paths(true)`); `serve_as` (`Serve::Client`, `Serve::Auto`); relay client and DCUtR |
| R7.24 | Join by saved peers, then registered nodes from metadata; no bootstrap list; look up own position | client | **built** | `node.rs` `first_contact` (saved table, then `Registry::seeds`), `Cmd::Bootstrap`; `Erc8004Registry::seeds` |
| R7.25 | Position is `SHA-256(peer ID)`, its first 16 bits fixed by `H(agentId ‖ registration block hash ‖ i)` | client | **built** | `position::position`, `position::target` (with a `unbrowse/position/v1` prefix), `position::placed`, `position::grind`; the anchor is read in `Erc8004Registry::read`. A forkless devnet anchors on the address alone |
| R7.26 | Admission: key proof, `agentId`, metadata lists the peer ID, position; cached an epoch; a failing peer may still query, rate-limited, never enters a table; no bond | client | **built** | `admission::admit` (`Unregistered`, `NotItsNode`, `IndexTooHigh`, `Misplaced`) after Noise; `admission_ttl` 1 day; `BucketInserts::Manual`. Limits (`budget.rs`): a token bucket per peer and protocol, listings (`LISTINGS_RATE` 32, then 1 a second), bodies (`BODY_RATE` 20, then 1 a second) and Kademlia streams (`KAD_RATE`), with peers that fail sharing one more bucket per protocol; a refusal at once past it; 16 serving slots, payers first and one kept for a newcomer (`Slots`). Tests in `crates/net/tests/budgets.rs` |
| R7.27 | No provider or no checked listing falls back to an index node, then the browser | client | **partly** | `network_goal` goes from the table (and listings read before, `share::known_on`) straight to the browser. The chain search that does an index node's work (`network::search_network`) answers `unbrowse_search` only |
| R7.28 | A contributor's delist or reprice goes out as a signed change notice on the site's gossip topic; keepers, holders and listers subscribe; a notice only makes a node read the chain again; only signed notices from admitted sources are read; gossipsub peer scoring | client | **built** | `unbrowse_net::changes` (`Change`, `topic`, `score`, `topic_score`), `Net::watch`, `Net::publish_change`, `Net::changes`; `share::announce` from `delist_route`, `set_pricing` and `reprice`; `share::on_change` (re-reads, drops a delisted kept copy, releases or re-prices a held route; for an entry the chain doesn't hold yet, drops a kept copy on its contributor's signed withdrawal, `share::announce_delist`, `listing::sign_withdrawal`); tests `crates/net/tests/changes.rs` and the five-node test. The rule itself is missing from `papers/protocol.md` since 7681ba38 |
| R7.29 | Per-peer budgets: token buckets for listings, bodies and hash-table streams, a shared bucket for strangers, refusal at once with a reason, fixed slots, payers first and a newcomer's slot | client | **built** | `crates/net/src/budget.rs`: `LISTINGS_RATE`, `BODY_RATE`, `KAD_RATE`, `STRANGERS_LISTINGS`, `STRANGERS_BODIES`, `STRANGERS_KAD`, `SLOTS` 16 with one for a newcomer, `SLOTS_PER_PEER` 4, `SLOT_WAIT` 2 s, a free slot to the peer that paid for the most bodies within `PAID_FOR` (an hour), counted from each payment's time (`Payers`, `a_payer_ranks_by_bodies_paid_for_within_the_hour_only`); tests in `crates/net/tests/budgets.rs` (`a_paying_peer_is_served_ahead_of_a_non_paying_one_when_slots_are_full`, `a_newcomer_still_gets_served`) |

## §8. Bounties

Checked against the bounty chapter on the papers' staging (`protocol/spec/08-bounties.md` with spec §84 and §88,
`protocol/params.toml` [bounty], `formal/UnbEconomy.lean` §12, `sim/bounty-2026-11-02/results.md`). The code is
`unbrowse-settlement/src/lean/Bounties.sol`, with three hooks:
- `LeanSettlement.bounty` fills a wallet's bond with UNB the bounties pay in and assigns it to a route. On a failed
  route, it takes the poster's bounty stake back out to the bounty.
- `RouteStakes.bounty` / `bountyOn` hold the poster's stake on the route. It is taken off on failure and spared by fraud
  proofs.
- `LeanSettlement._claim` tells the bounties of each claimed line whose `bounty` field is set (`Bounties.named`). This is
  how a named call releases a stake.

Tests: `test/lean/Bounties.t.sol` (47 unit and fuzz tests, 2 invariants) and `test/lean/BountiesAttacks.t.sol` (10, one
for each audit finding's walk under §84). Every deployment ships the bounties: `DeployLean`, `chain deploy` and the
devnet (R8.11, decided 4 November 2026).

The owner posts, reports, names, declines, withdraws and reads stakes without writing calldata. It does this through
`unbrowse-node bounty …`, the owner commands `bounty_*` (`app/src/bounty.rs`, `app/src/chain/bounty.rs`) and the SDKs'
`bountyPost` … `bountyShow`. The node signs with its own key and refuses an amount that isn't whole thousands before
signing. Nothing on the node calls `reopen` or `burnSilent` yet.

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R8.1 | Any UNB holder posts a bounty stake on an intent, locked in the contract; it never expires | contract | **built** | `Bounties.post`; no deadline anywhere (`test_aStakeNeverExpires`) |
| R8.2 | Stakes on one intent stack, each with its own poster | contract | **built** | One id per post, released or withdrawn on its own (`test_stakesStackEachKeepingItsPoster`) |
| R8.3 | A multiple of `bounty.minimum`; no fee, no deposit | contract | **built** | `UNIT` 1,000 UNB, `BadAmount` (`test_aStakeIsAWholeNumberOfThousands`, `testFuzz_anyMultipleOfAThousandPosts`) |
| R8.4 | A builder reports its route against one stake, one live report per stake; nobody judges it | contract | **built** | `Bounties.report(id, entryId)`: the caller's own live entry, against one open stake (`test_onlyAnEntrysOwnLiveBuilderReportsIt`, `test_onlyAnOpenStakeTakesAReport`, `test_aReportIsFiledAgainstOneStake`). A second report on a stake is refused while the first is live (`LiveReport`, `test_aBuilderHoldsOneLiveReportPerStake`, `test_aBuilderHasOneLiveReportPerStake`). Several stakes on one intent take one report each |
| R8.5 | A failed route's remaining stake moves back to the bounty and on to the next route the poster verifies; the failed pair is barred and earlier reports are void | contract | **built** | Narrower than the spec (10 November 2026): only the poster reopens, so nobody else can put its stake back under the respond window (`test_only_the_poster_reopens_a_released_stake`). `failureOf` covers an entry that is dark, moved to an earlier lister, taken down or convicted. `reopen` takes the poster's bounty stake off the failed route uncooled, out of its bond, back to the bounty as an open stake. It also bars the (builder, route) pair on the stake (`report` refuses it with `Failed`) and voids every earlier report (`firstN`). The next named call releases what remains as any release (`test_aFailedRoutesStakeIsReleasedAgainToTheNextRouteThePosterVerifies`, `test_rereleasesMatchSimTable4`, `test_aBuilderWhoseRouteFailedIsNeverPaidAgainOnThatStake`, `test_aReopenedStakeBurnsOnSilence`). Spared bounty stays bounty through a freeze, so `reopen` can take it (R-5) |
| R8.6 | Withdrawal waits the unstake period; a release due inside it still pays; a report filed after the ask neither blocks it nor burns the stake | contract | **built** | `requestWithdraw` / `withdraw` after `unbondEpochs` (30) (`test_withdrawWaitsTheUnstakePeriod`, `test_aReleaseDueInsideTheWithdrawWindowStillPays`, `test_aLateReportMayStillBeReleasedBeforeTheWithdrawal`). `withdraw` waits only on reports filed before the ask, and one `declineThrough` answers them all (`test_aBatchDeclineLetsTheWithdrawalThrough`, `test_aReportAfterTheAskDoesntHoldTheWithdrawal`). A late report can't burn the stake (`test_aLateReportNeverBurns`); an earlier one still can (`test_silenceOnAReportBeforeTheAskBurnsAStakeBeingWithdrawn`) |
| R8.7 | Retired: no posting fee | | **n/a** | Retired |
| R8.8 | Retired: no USDC bounty and no swap | | **n/a** | Retired. Bounties hold and pay UNB only |
| R8.9 | β of the stake to the builder, 5% burned and 5% platform out of it; the rest stays staked in the poster's name | contract | **built** | `split`, `BUILDER_SHARE_BPS` 5,000, `BURN_BPS` and `PLATFORM_BPS` 500, out of the builder's part (`test_releaseStakesTheBuildersWholePartOnTheReportedRoute`, `test_theAdoptedParameters`) |
| R8.10 | The builder's part is staked on the reported route in its name: its bond, ordinary route stake | contract | **built** | `_payOut` calls `LeanSettlement.bounty(builder, toBuilder, 0, route, true)`, which stakes it through `RouteStakes.stakeFor` (not `bountyOn`, so a backing proof doesn't spare it); `test_releaseStakesTheBuildersWholePartOnTheReportedRoute` |
| R8.11 | Bounty UNB a builder receives is stake: it leaves only by unstaking after `claims.unbond`, and a fraud proof forfeits it with the bond | contract | **built** | There is no grant or vesting path (`Grant` and `collect` are gone): `test_theBuildersPartLeavesOnlyByUnstakingAfterTheUnbondDelay`, `test_aFraudProofForfeitsTheBuildersPartWithItsBond`. Whether bounties ship in the first deployment was decided by the owner on 4 November 2026: they do. `DeployLean`, `chain deploy` and the devnet always deploy them, and the network file records `bounties` |
| R8.12 | The founder posts as any holder; no reserve pool, no founder path | contract | **built** | No owner, admin, reserve or founder role in `Bounties` |
| R8.13 to R8.25 | Retired: reserve bounties, phases, daily budget, matches, submissions, review, reviewers | | **n/a** | Retired (13 rules); none of it was ever built |
| R8.26 | Released only by the poster's named call: a counting call to the reported entry, in or after the report's epoch, whose signed line names the stake and the report; it takes effect when the line is claimed | contract | **built** | The line's `bounty` field is covered by `lineLeaf`, so by the voucher's signature. A stripped, changed or added naming fails the proof (`test_aStrippedOrChangedNamingFailsTheSignature`, `test_onlyThePostersSignedLineNamesItsStake`). `_claim` calls `Bounties.named` under `try` with a fixed `BOUNTY_GAS` (1,000,000) and checks the claim has that gas first, so the claim never reverts for the naming and a starved claim reverts whole (`test_aNamedClaimStarvedOfGasRevertsWhole`; a release costs about 512k gas on cold storage, `test_theReleaseFitsItsGas`). Any other line releases nothing and is paid as an ordinary call: an unnamed one, another payer's, one to another entry, one before the report, one that doesn't count, or one naming a declined or void report (`testFuzz_anUnnamedPaidCallReleasesNothing`, `test_othersNamedCallsNeverRelease`, `test_theNamedCallMustBeToTheReportedEntry`, `test_aCallSignedBeforeTheReportReleasesNothing`, `test_aFailedLineNeverReleases`, `test_aNamedLineIsPaidAsAnOrdinaryCall`, `test_aPaidCallAloneReleasesNothing`). `release`, `releaseFor` and `Verify` are gone |
| R8.27 | The rest is the poster's ordinary route stake, in its bond; taken back with `unstakeFrom` | contract | **built** | `LeanSettlement.bounty` fills the bond, `RouteStakes.bounty` stakes it (`test_thePostersStakeIsOrdinaryRouteStake`) |
| R8.28 | After a report, 30 epochs to release it by a named call or decline it (free, public); a batch decline answers every report on the stake up to one; silence on a report filed before any withdrawal request burns the whole stake | contract | **built** | `RESPOND_WINDOW` 30. `decline(rid)` answers one report and `declineThrough(id, rid)` is the batch, per stake (`test_declineIsFreePublicAndStopsTheBurn`, `test_oneDeclineAnswersEveryReportBeforeIt`, `test_aBatchDeclineOnOneStakeLeavesOtherStakesAlone`, `test_eachStakeAnswersOnItsOwn`). `burnSilent(rid)` burns only for a live, pre-ask report (`test_silenceBurnsTheWholeStakeAfter30Epochs`, `test_aReportBeforeAnotherStakeAsksNothingOfIt`). A claimed named call answers the report: the stake is released, so a later decline or burn is refused (`test_aDeclineAfterAClaimedNamingIsRefused`). If the entry is no longer its builder's live entry, the call answers the report as `Called` and pays nothing (`test_aNamedCallToADelistedEntryAnswersButReleasesNothing`). The invariant handler reports, declines, names and burns |
| R8.29 | Self-dealing never profits | contract | **built** | `testFuzz_selfDealingNeverProfits` (exactly `Unb.bountySelfBack`), `invariant_selfDealingNeverProfits` |
| R8.30 | A verified builder's fraud burns none of the poster's bounty stake | contract | **built** | `RouteStakes.unfreeze` spares the `bountyOn` part; unstaking ends it first (`test_aConvictedBuilderBurnsNoneOfThePostersBountyStake`, `test_restakedOwnUnbIsntShelteredAsBounty`) |
| R8.31 | A declined report can never be named; a decline is final; a released report can't be declined | contract | **built** | A decline sets the report's own answer, and `named` acts only on a live report (`test_aDeclinedReportIsNeverReleased`, `test_aDeclineAfterAClaimedNamingIsRefused`, `test_aBuilderHoldsOneLiveReportPerStake`) |
| R8.32 | The node reports a listed route its agent says does an open intent on its site; skips posters with mostly declines | client | **built** | `autobounty::plan` (`a_listed_route_is_put_to_the_agent_and_reported_on_its_yes`, `an_intent_held_only_by_decliners_goes_unreported`, `each_stake_is_reported_once_while_its_report_is_live`, `a_poster_whose_record_is_mostly_declines_is_skipped_at_its_boundaries`, Anvil `bounty_steps_report_release_and_decline_before_the_burn`). The agent is asked in a passed call's `result.bounties.judge` and answers with `unbrowse_judge` `intent`. The node then files one report on each open stake on the intent. The decline record is each report's status (`statusOf`). A batch decline read before a reopen is cached as declined; one first read after shows as void |
| R8.33 | On the agent's yes after a passed paid call to a reported entry, make the call the named call and release once its line is claimed; on no, decline | client | **built** | `result.bounties.release` and `unbrowse_judge` `bounty`/`report` keep a naming. The owner's next passed paid line to the entry carries the naming (`autobounty::write_use`, `a_naming_rides_the_owners_next_line_to_its_entry`). The judged call was already billed and signed, so the next call carries it, and a kept body is paid for again to make that call (`api/call.rs` `named_call_due`). The pass claims the named line itself (`a_named_line_is_claimed_then_forgotten`). A no declines that report alone (`decline(rid)`). `bounty verify` keeps the same naming from the owner |
| R8.34 | Tell the agent with `bounty.answer_lead` left; batch-decline at the window's last epoch | client | **built** | `autobounty::due` (`a_report_is_told_with_the_lead_left_and_declined_at_its_last_epoch`), `result.bounties.owed` and the activity log. At the window's last epoch the node sends `declineThrough` through the last report that is due, after claiming any named line, and leaves later reports their own windows. Reports filed after a withdrawal request are never declined for silence (`a_late_report_is_never_declined_for_silence`). In the Anvil test, `burnSilent` then reverts |
| R8.35 | One owner setting, on by default, turns R8.32 to R8.34 off | client | **departs** | Off by default since the external security review round 3, 2026-11-04: with it on, one agent's verdict released the owner's stake. Off, the node sends nothing for the owner and tells it of a report within `bounty.answer_lead` of burning the stake (`autobounty::silent`, `with_the_steps_off_the_owner_hears_of_a_stake_nearing_its_burn`). A release or decline (R8.33) also waits on the owner's yes in the node's own question, and only the agent a reply asked may answer it. `Settings.bounty_auto`, `unbrowse-node bounty auto [on\|off]`, owner command `bounty_auto`, a Settings toggle in the window (`switched_off_the_node_asks_and_does_nothing`) |
| R8.36 | (Proposed, §96) A break report is the reporter's exit (no stake on the route, `break.min_exit` cooling, checked through the entry) with its own failed counting line | contract | **built** | `Breaks.reportBreak` (`test_aReportRecordsTheFirstProverAndItsExit`, `test_aStakerStillOnTheRouteCannotReport`, `test_aDustExitCannotReport`, `test_oneOpenReportPerEntry`). Values OPEN (spec §96.4). Beyond the spec: the report puts `FALSE_REPORT_SLASH_BPS` (1%, default) of its exit at risk at filing, burned on a void (`test_false_break_report_has_at_risk_bond`, `test_a_reporter_cannot_release_its_risk_before_a_void`, `test_an_unvoided_report_gets_its_risk_back`), and its line is spent (`test_break_evidence_can_only_change_standing_once`) |
| R8.37 | (Proposed, §96) A later passed counting line by a non-contributor within `break.void_window` voids a report | contract | **differs** | `Breaks.voidBreak` (`test_aLaterPassByAnotherIdentityVoidsTheReport`, `test_theContributorsOwnPassVoidsNothing`). Past the window the same line lifts the report (`BreakLifted`): it stops standing, so clients stop demoting the entry and it can be reported again, but it isn't void, so the reporter stays first prover and a confirmation made before still releases a repair (`test_aPassAfterTheVoidWindowLiftsTheReportWithoutVoidingIt`, `test_aRepairStillReleasesAfterALatePassLiftsItsReport`). The window bounds only what a pass costs the reporter (CHAIN-14). Beyond the spec: the voiding line must be a claimed, paid call at no less than the entry's fee when the report was filed (`test_a_void_must_be_a_paid_call`, `test_a_fee_cut_after_a_report_does_not_cheapen_its_void`), and a void burns as much of its caller's own UNB as of the reporter's risk (`VOID_MATCH_BPS`, owner-tunable default 100%; `test_a_void_costs_its_caller_what_it_burns_of_the_reporter`) |
| R8.38 | (Proposed, §96) A repair bounty releases only after its poster confirms with its own failed line, never on the broken entry | contract | **built** | `Bounties.postRepair`, `named`, `Breaks.confirm` (`test_aRepairReleasesOnlyAfterItsPosterConfirmsAndPaysTheProver`, `test_aRepairNeverReleasesOnTheBrokenEntry`, `test_onlyThePostersOwnConfirmationCounts`) |
| R8.39 | (Proposed, §96) `break.prover_share` of a released repair bounty to the first prover, from the poster's part, once | contract | **built** | `Bounties.PROVER_SHARE_BPS` 1,000 proposed (`test_aReopenedRepairPaysNoSecondProversShare`, both wash tests) |
| R8.40 | (Proposed, §96) Break events; the route's counted stake on every stake change | contract | **built** | `BreakReported`, `BreakVoided`, `BreakConfirmed`; `RouteStakes.RouteStake` (`test_aStakeChangeEmitsTheRoutesCountedStake`) |
| R8.41 | (Proposed, §96) The bounty budget's node checks, voids or confirms, and posts the repair | client | **not built** | No node code yet: the node neither reports, voids nor confirms breaks |

## §9. Supply, allocation and distribution

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R9.1 | 1,000,000,000 UNB minted once on Arc; nothing mints after | contract | **unknown** | The mainnet UNB's source isn't in this repo; the operator names it with `UNBROWSE_ARC_MAINNET_UNB` (`unbrowse-settlement/README.md` §6). The test `UNB` mints on demand (`faucet`, owner only). Decided by the mainnet token's source and deployed bytecode |
| R9.2 | UNB's decimals are 18 | | **built** | `chain::UNB_DECIMALS` 18 (`chain/amounts.rs`), and `chain::named` refuses a UNB of other decimals |
| R9.3 | Genesis allocates all supply: reserve 10%, treasury 5% and 10%, team 8%, airdrop 0, public pool 67% | contract | **not built** | No distribution contract |
| R9.4 | The public launch pool on Argus; its LP lock and Unbrowse's own pool OPEN; no airdrop | | **n/a** | Launch |
| R9.4a | The team buys up to 7% at launch, disclosed, never shown as outside demand | | **n/a** | Launch and disclosure |
| R9.5 | Retired (spec §80): the reserve's builders part | | **n/a** | Retired by spec §80. Bounties are bounty stakes any holder posts (§8) |
| R9.6 | Removed | | **n/a** | Removed |
| R9.7 | Removed | | **n/a** | Removed |
| R9.8 | Retired (spec §80): builders releases per UNB of reserve bounty reward | | **n/a** | Retired by spec §80 |
| R9.9 | Retired (spec §80) | | **n/a** | Retired by spec §80. Indexer seeding from the reserve is OPEN (owner) |
| R9.10 | Removed | | **n/a** | Removed |
| R9.11 | Removed | | **n/a** | Removed |
| R9.12 | Team and treasury lines unlock by locks of 3, 3 and 6 months | contract | **not built** | |
| R9.12a | Removed | | **n/a** | Removed |
| R9.13 | Removed | | **n/a** | Removed |
| R9.14 | The reserve pays only bounty rewards, the late match and its roots; never earnings or a liquid airdrop | contract | **not built** | No reserve |
| R9.15 | The reserve pays out at most its allocation | contract | **not built** | |
| R9.16 | The reserve has no time limit; the pilot uses a test token | | **n/a** | Launch. The test token exists (`UNB`); the reserve doesn't |
| R9.17 | Retired (spec §76: no sponsor and no faucet) | | **n/a** | Retired. Every write is paid by its writer in USDC on Arc |
| R9.18 | Retired (spec §76) | | **n/a** | Retired |
| R9.19 | Retired (spec §76) | | **n/a** | Retired |
| R9.20 | Retired (spec §76: no sponsored first writes) | | **n/a** | Retired. The node pays its own writes (`rpc::send_write`); a node that only earns needs a few cents of USDC once for its identity (`link::IDENTITY_USDC`), which the sign-in page offers the owner to send (`fund=`) |
| R9.21 | Removed (trial credit removed by the owner, 2026-10-31) | | **n/a** | Removed. Settlement has no `grantCredit` or `creditOf` |
| R9.22 | Removed (trial credit removed by the owner, 2026-10-31) | | **n/a** | Removed |
| R9.23 | Removed (trial credit removed by the owner, 2026-10-31) | | **n/a** | Removed. No deposit is asked before anything; the node deposits by itself when its owner sends it USDC |
| R9.24 | Retired by spec §73: partner bonds | | **removed** | Delegation, which first replaced it, was retired by spec §89 (R6.30) |
| R9.25 | Retired by spec §73 | | **removed** | |
| R9.26 | Retired by spec §73 | | **removed** | |
| R9.27 | The pool is UNB's existing public pool, named in Settlement; a deploy seeds none; every protocol swap goes through it; call payments never do | contract | **partly** | `pool` (immutable, named at construction), `_checkPool`, `poolBuy` and `_tryBuy` for withholding and `burnBatch`; payments stay USDC (`_claim`). Over UNB's own v4 pool the adapter is `V4UnbPool` (`chain/deploy.rs`). Gap: a deploy whose network file names no pool deploys and seeds a stand-in `UnbPool` (`chain::deploy_as`); no bond buys (wallets post UNB they hold). Bounties swap nothing, as R8.8 says |
| R9.28 | The public pool charges its own 4% fee to liquidity providers, not a protocol rule; D-fee3 OPEN | contract | **built** | The stand-in `UnbPool.FEE_BPS` 400 stays in the reserves for liquidity providers; over UNB's own v4 pool, `V4UnbPool` swaps at the pool key's fee and sets none |
| R9.28a | A 4% trade tax to Unbrowse, PROPOSED | | **not built** | |
| R9.29 | Burned: 5% of detail fees and of skill and execute prices, bounty burn shares, forfeits, rejected submissions, lost escalation bonds | contract | **partly** | The detail-fee burn share (5% with the unserved serving share and dust) fills the burn buffer and is bought and burned once an epoch (`burnBatch`, `IBurnable.burn`; `test_burnBatchSwapsTheBufferForUnbAndBurnsIt`); a batch that can't swap reverts and the buffer waits. Bounties burn their 5% share and silenced stakes themselves (`Bounties._burn`). Not built: the other sources |
| R9.30 | Unburned supply only shrinks; the burn share is disclosed as a buyback | | **n/a** | Disclosure. `docs/MONEY.md` says the share buys UNB and burns it, without the word buyback |

## §10. What no version may change

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R10.1 | A deployment breaking R10.2–R10.10 is a fork; the reference client MUST NOT move to it | client | **n/a** | Release policy. The node does refuse a Settlement deployed from other code than its own (`chain::usable`) |
| R10.2 | No UNB minted after genesis | contract | **unknown** | As R9.1 |
| R10.3 | No owner, no admin keys; nobody changes a split, the site-escrow rules or a contract | contract | **built** | No contract in `unbrowse-settlement/src/lean/` has an owner or admin: splits are constants, every address is fixed at construction (the pool too, `pool`), there is no upgrade or pause, and a domain's wallet is proven by DNSSEC or bound by HTTP witnesses (`Domains.sol`), never by an admin. Only the devnet test tokens (`UNB`, `USDC`) are `Ownable` |
| R10.4 | A failed call is free within the free-failure cap; nobody is paid for one; past the cap it pays as passed | contract | **built** | As R4.20 to R4.22: within the cap a claimed failed line is recorded, so the payer pays nothing and nobody is paid; past it the line pays as a passed one (`test_freeFailure_withinTheCapPaysNobody`, `test_freeFailure_pastTheCapPaysAsAPassedLine`) |
| R10.5 | The website has a share of every detail fee, escrowed until it claims | contract | **built** | `SITE_PCT` 30 into `escrow[domainHash]`, released by `Domains.releaseEscrow` after a DNSSEC proof or an HTTP binding (`test_escrow_*`, `test_http_aloneNeverReleasesTheBacklog`) |
| R10.6 | Stake never decides what a node is paid or which entry is picked | contract, client | **built** | `_claim` pays fixed shares whatever the bond (`test_earningsAreTheWalletsWhateverTheBond`); `network_goal` and `rank.rs` read no stake |
| R10.7 | Team and treasury unlock by time only | contract | **not built** | |
| R10.8 | Retired (spec §80): the builders part | | **n/a** | Retired by spec §80. There is no builders part |
| R10.9 | The reserve never matches earnings | contract | **not built** | No reserve. Nothing in the code matches earnings |
| R10.10 | A bond is forfeited only for provable fraud, and burned | contract | **built** | As R6.17 |
| R10.11 | Splits, withdrawal delay, bond rule, withheld share, route pool, fraud terms, bounty values, escrow wait, the HTTP domain proof's terms, vesting and unbonding, the free-failure cap and the batch margin change only by redeploy | contract | **partly** | Constants or constructor immutables: the split, `WITHDRAW_DELAY`, `Bond.WITHHOLD_BPS`, `Bond.ENTRY_SHARE_BPS`, `RoutePool.CHECK_EVERY`, the `FraudCourt` and `RouteStakes` terms, `escrowWait`, the `Domains` constants (`WITNESSES`, `MAJORITY`, `SEASONING`, `STAKE_BPS`, `RECHECK`, `SEED_DELAY`, `MAX_PROBES`, and the immutables `deposit` and `witnessFee`), `VEST_EPOCHS`, `unbondEpochs`, `FailureCap`'s `FAIL_RATE_BPS`, `FAIL_MIN_LINES` and `FAIL_WINDOW`, `BATCH_MARGIN_BPS`, and the `Bounties` values. Gap: the bounty values hold only where a deployment names `Bounties`, and none does by default (R8.11) |
| R10.12 | Launch and proposed values are fixed at mainnet; open ones set before | | **n/a** | Launch |
| R10.13 | Everything else, prices included, is set by the market or each client | | **built** | `setFee` per contributor; `peers::market_fee` repricing; `max_fetch_usdc` per owner |
| R10.14 | No council, no vote; UNB carries no vote | | **built** | The lean contracts have no governance; UNB is a plain ERC-20. The Phase 1 `Settlement.sol` has a council (`approveEpoch`), and the node never deploys it |
| R10.15 | The node and contracts are open source | | **built** | `LICENSE` (Apache-2.0) |
| R10.16 | Stake neither ranks nor votes; listing needs no bond; stake earns a share of the pooled part of a route's fees and decides nothing else (spec §71) | contract, client | **built** | listing writes nothing to the chain (R2.15), `RouteStakes` (§71), `network_goal` reads no stake |
| R10.17 | No rule reads a price feed | contract, client | **built** | `poolBuy` bounds price impact by comparing the swap's quote with a sliver's on the same reserves (`MAX_IMPACT_BPS`); the node reads only the gas price and other contributors' fees (`peers::market_fee`) |

## §11. Launch

| Rule | What it says | Binds | Status | Evidence, and the gap |
|---|---|---|---|---|
| R11.1 | Pilot, token, handover, in order | | **n/a** | Launch |
| R11.2 | Removed | | **n/a** | Removed |
| R11.3 | The pilot runs the whole protocol on Arc testnet with a test token | | **n/a** | Launch. Settlement is deployed on Arc testnet (`networks/arc-testnet.json`). Of its list, built: settlement, claims, the free-failure cap, serving and liveness (locally), listing roots, bonds, bounties (deployed only when asked, R8.11), site escrow, ranking with fallback. Not built: reports reaching the chain (R5.1 to R5.15) |
| R11.4 | The pilot is closed, named operators, about 1,000 agents, test token free | | **n/a** | Launch |
| R11.5 | The token launches when R11.8's gates hold; Settlement active from deployment | | **n/a** | Launch |
| R11.6 | What MUST be disclosed at token launch | | **n/a** | Disclosure |
| R11.7 | The handover from token launch | | **n/a** | Launch |
| R11.8 | Four gates before a mainnet token | | **n/a** | Launch |
| R11.9 | What the legal opinion SHOULD cover | | **n/a** | Off-chain |
| R11.10 | The pilot measures and reports seven things | client | **not built** | No code measures them; telemetry counts tool calls and outcomes only (`telemetry::EVENTS`) |
| R11.11 | Each measure feeds a parameter, republished before mainnet | | **n/a** | Process |
| R11.12 | One operator listing most routes, and short-record ratings, MUST be disclosed | | **n/a** | Disclosure |
| R11.13 | The founder as main trust point MUST be disclosed | | **n/a** | Disclosure |
| R11.14 | The handover is measured by the founder's listing share; disclosed | | **n/a** | Disclosure |

---

## Annex A. Parameters against the code

"Match": **yes**, **partly**, **no** (the code has another value), **not built** (nothing in the code holds it),
**n/a** (launch or owner decision, or a value the spec leaves open), **unknown**, or **retired** (a key the papers
removed, kept here with the section that removed it). Checked against `protocol/params.toml` on the papers' staging at
faa967d and the code at `f30d4264`, 3 November 2026. The `rating.*` keys keep their names though spec §78 removed
ratings; they now weigh reports.

| Parameter | Spec | Code, and its source | Match |
|---|---|---|---|
| `supply.total` | 1,000,000,000 UNB | Mainnet UNB not in this repo; test `UNB` has no cap | unknown |
| `supply.minted_after_launch` | 0 UNB | Test `UNB.faucet` mints on demand; the mainnet token isn't in this repo (as R10.2) | unknown |
| `supply.decimals` | 18 | 18 (`chain::UNB_DECIMALS`, `chain/amounts.rs`; `chain::named` refuses a UNB of other decimals) | yes |
| `allocation.reserve` | 10% | no allocation in the code | not built |
| `allocation.treasury_1` | 5% | | not built |
| `allocation.treasury_2` | 10% | | not built |
| `allocation.team` | 8% | | not built |
| `allocation.public_pool` | 67% | | n/a |
| `allocation.airdrop` | 0% | nothing airdrops | n/a |
| `allocation.team_launch_buy_max` | 7% | | n/a |
| `vesting.lock_short` | 3 months | | not built |
| `vesting.lock_long` | 6 months | | not built |
| `time.epoch` | 24 hours | counted in blocks (`LeanSettlement.epoch`, `epochBlocks`), the network file's measure of 24 hours of them; `chain::EPOCH` is the 86,400 s that turns blocks into a time to show | yes |
| `time.withdrawal_delay` | 2 epochs | `WITHDRAW_DELAY` 2 | yes |
| `fees.contributor` | 55% | `CONTRIB_PCT` 55; `chain::SPLIT` | yes |
| `fees.website` | 30% | `SITE_PCT` 30 | yes |
| `fees.server` | 5% | `HOLDERS_PCT` 5, split among the distinct named servers | yes |
| `fees.burn` | 5% | the remainder of `_claim`, with the unserved share and dust | yes |
| `fees.platform` | 5% | `PLATFORM_PCT` 5, paid at once | yes |
| `fees.skill_author` | 90% | `SKILL_AUTHOR_PCT` 90 (`LeanSettlement.sol` `_claim`), on a line whose entry's listing names no site; no execute lines | yes |
| `fees.skill_burn` | 5% | the remainder of a skill line, at least 5% | yes |
| `fees.skill_platform` | 5% | `PLATFORM_PCT` 5, as on a detail line | yes |
| `fees.smallest_unit` | $0.000001 | Arc USDC at 6 decimals (`networks/*.json` `existing.usdc`); a devnet's test USDC has 18 | yes |
| `fees.suggested_detail` | not set, open (§77; was $0.01) | `main.rs` `STARTING_FEE` 0.01 USDC: §77.1's interim default, which stands until the owner decides | n/a |
| `fees.fetch_authorisation` | retired (spec §79: no pay on fetch) | nothing | retired |
| `fees.burn_batch_max_share` | 0.5% | `LeanSettlement.sol` `BURN_BATCH_BPS` 50 | yes |
| `fees.batch_margin` | 10% | `LeanSettlement.sol` `BATCH_MARGIN_BPS` 1,000, over `BATCH_GAS` 250,000 at the base fee, for the `burnBatch` caller | yes |
| `refund.min_lines` | 20 | `FailureCap.sol` `FAIL_MIN_LINES` 20 | yes |
| `refund.min_sites` | retired (spec §70.1 item 2: the free-failure cap replaces the refund right) | nothing | retired |
| `refund.min_epochs` | retired (spec §70.1 item 2) | nothing | retired |
| `refund.max_fail_rate` | 25% | `FailureCap.sol` `FAIL_RATE_BPS` 2,500 | yes |
| `refund.window` | 30 epochs | `FailureCap.sol` `FAIL_WINDOW` 30 voucher epochs, the voucher's own included | yes |
| `refund.false_fail_gate` | 10% | | not built |
| `rating.canary_share` | 5% | no canaries run; the client reads none (Settlement has no place for them) | not built |
| `rating.complaints_per_day` | 1 | `COMPLAINTS_PER_DAY` (`rank/reputation.rs`): one failure per verified person per route per epoch | yes |
| `rating.rebuttal_window` | not set | | not built |
| `rating.escalation_start` | not set | | not built |
| `rating.local_demotion` | 2 hours | `LOCAL_DEMOTION` (`rank/reputation.rs`); the dark set (R7.12) besides | yes |
| `rating.canary_penalty` | not set, open | 30 epochs, `CANARY_PENALTY` (`rank/reputation.rs`), written into R5.10 as the client default | partly |
| `rating.declared_fault` | not set | | not built |
| `rating.payer_weight` | not set, open | zero without a record, else the geometric mean of `x/(x+h)` over age (h 7 epochs), spend (h 0.5 USDC) and spread (h 5 distinct routes and sites), `Record::weight` (`rank/reputation.rs`); written into R5.2 as the client default | partly |
| `rating.decay` | not set, open | `δ = 0.5^(1/7)` an epoch (half-life 7), `decay` (`rank/reputation.rs`); written into R5.2 as the client default | partly |
| `ranking.switch_margin` | 0.02 | `SWITCH_MARGIN` (`rank/reputation.rs`) | yes |
| `ranking.switch_confidence` | 95% | `SWITCH_CONFIDENCE` (`rank/reputation.rs`) | yes |
| `ranking.prior_a` | 2 | `PRIOR_A` (`rank/reputation.rs`) | yes |
| `ranking.prior_b` | 2 | `PRIOR_B` (`rank/reputation.rs`) | yes |
| `ranking.exploration_share` | 5% | `EXPLORATION_SHARE` (`rank/reputation.rs`), of read picks | yes |
| `ranking.unverified_uses` | 30 | `UNVERIFIED_USES` (`rank/reputation.rs`) | yes |
| `ranking.link_hops` | 2 | `LINK_HOPS` (`rank/reputation.rs`) | yes |
| `ranking.link_recall_min` | 50% | link recall isn't measured; no fallback | not built |
| `ranking.evidence_cap` | not set | no cap: with no failure on the chain, any cap would freeze the default | not built |
| `bond.open` | retired (spec §85) | gone from the contracts, the deploys and the node | retired |
| `bond.floor` | retired (spec §85) | gone from Settlement, Domains and the deploys | retired |
| `bond.alpha` | retired (spec §85) | `ALPHA_BPS` is gone | retired |
| `bond.max_daily_fall` | retired (spec §85) | `FALL_BPS` is gone | retired |
| `bond.join_window` | retired (spec §85) | `JOIN_WINDOW` is gone | retired |
| `bond.min_mean_joins` | retired (spec §85) | `MIN_MEAN_JOINS` is gone | retired |
| `bond.fraud_weight` | retired (spec §85) | `FRAUD_WEIGHT` and `Bond.joinPressure` are gone | retired |
| `bond.withheld_share` | 50% | `Bond.WITHHOLD_BPS` 5,000, of every claim of a listing wallet, staked on its routes | yes |
| `bond.per_wallet` | 1 | one `BondState` per address; the bond is its `RouteStakes` stake | yes |
| `bond.share_multiple` | retired (spec §71) | `SHARE_MULTIPLE_BPS` and the R6.22 target are gone | retired |
| `route_pool.entry_share` | 0.70 | `Bond.ENTRY_SHARE_BPS` 7,000 (`Bond.entryPart`) | yes |
| `route_pool.check_every` | retired (spec §91) | gone: `RoutePool.CHECK_EVERY`, `lapsing`, `lapseAcc` and `folded` are removed; a route's counted stake moves only with a warm-up fold, an unstake or a forfeit | retired |
| `fraud.reporter_share` | 0.25 | `LeanSettlement.REPORTER_BPS`, `FraudCourt.REPORTER_BPS` 2,500 | yes |
| `fraud.mark_epochs` | 90 epochs | `RouteStakes.MARK_EPOCHS` 90, from the vote's end | yes |
| `fraud.backing_cap` | 10 | `RouteStakes.BACKING_CAP_BPS` 7,500 (75% of the bond), and no proof under `MIN_BACKING_BOND` 1,000 UNB | no (owner-tunable default, 10 November 2026) |
| `fraud.reveal_delay` | 1 epoch | `FraudCourt.REVEAL_DELAY` 1 | yes |
| `fraud.vote_epochs` | 7 epochs | `FraudCourt.VOTE_EPOCHS` 7 (commits for 6, reveals in the 7th) | yes |
| `fraud.juror_epochs` | 90 epochs | `FraudCourt.JUROR_EPOCHS` 90: own stake counted without a lapse that long (`RoutePool` `run`) | yes |
| `fraud.juror_stake` | not set, open | `FraudCourt.jurorStake`, a constructor value with no default: zero is refused (`NoJurorStake`); `chain deploy --juror-stake`, DeployLean `JUROR_STAKE` (required) | n/a |
| `fraud.juror_payers` | 10 | `FraudCourt.JUROR_PAYERS` 10, `RouteStakes.payersOf` | yes |
| `fraud.quorum` | 20 | `FraudCourt.QUORUM` 20 | yes |
| `fraud.detector` | not set, open | `FraudCourt.DETECTOR` 1, the `unbrowse_detector` crate the node pins (`recipe::of_route`) | n/a |
| `fraud.proof_system` | not set, open | SP1, checked on chain by a Groth16 verifier (`FraudCourt.verifier`, `ISP1Verifier`; `test/lean/LeakGroth16.t.sol`) | n/a |
| `agent.auto_stake` | 0 UNB (off) | `Settings.auto_stake_unb` 0 | yes |
| `agent.check_budget` | 0.10 USDC | `Settings.check_budget_usdc`, `store::CHECK_BUDGET_USDC` 0.10 | yes |
| `agent.key_cap` | 5 USDC an epoch | `agents::AUTO_CAP_USDC` 5, the automatic key's cap at each renewal | yes |
| `sharing.days` | 3 | `autolist::DAYS_EARNED` 3 | yes |
| `sharing.runs` | 5 | `autolist::RUNS_EARNED` 5 | yes |
| `sharing.list_per_day` | 5 | `ShareMode::Used` `per_day` 5 (`store.rs`), unless the owner sets `list_per_day` | yes |
| `sharing.list_per_day_all` | 20 | `ShareMode::All` `per_day` 20 | yes |
| `bond.resize` | retired (spec §85) | the bond has no size to set | retired |
| `claims.vest` | 14 epochs | `VEST_EPOCHS` 14 | yes |
| `claims.unbond` | 30 epochs | `chain::UNBOND` 30 → `unbondEpochs`; the constructor refuses 14 or less. Stake taken off a route cools this long, then leaves the bond with no second wait (R6.24) | yes |
| `capacity.base` | $2.00 | `Bond.capacity(k0, …)` takes it as an argument; nothing calls it | not built |
| `capacity.clean_share` | 0.2 | | not built |
| `liveness.penalty_cap` | 32 epochs | `providers::MAX_EXCLUSION` 32, used by `share::Dark` | yes |
| `liveness.detection_lag` | 1 epoch | 0: an entry is off at once for the rest of its dark epoch (`share::Dark::off_until`) | no |
| `liveness.reports` | not set | each caller's own tries, no reports | n/a |
| `serving.provider_record` | 1 hour | `provider_ttl` 1 hour (`Config::new`) | yes |
| `serving.provider_refresh` | 20 minutes | `provider_refresh` 20 minutes (`Config::new`) | yes |
| `serving.max_providers` | 20 | 20 for bodies (`MAX_BODY_PROVIDERS`); up to 32 for a site (`MAX_PROVIDERS`) | partly |
| `serving.listings_rate` | burst 32, then 1 a second | `LISTINGS_RATE` (`budget.rs`) | yes |
| `serving.body_rate` | burst 20, then 1 a second | `BODY_RATE` (`budget.rs`) | yes |
| `dht.query_rate` | burst 512, then 32 a second | `KAD_RATE`, held by `budget::Gated` | yes |
| `serving.strangers_rate` | 64 then 4 a second; 1,024 then 64 | `STRANGERS_LISTINGS`, `STRANGERS_BODIES`, `STRANGERS_KAD` | yes |
| `serving.slots` | 16, one for a newcomer; 4 per peer | `budget::SLOTS`, `SLOTS_PER_PEER` (`Config::slots`, `slots_per_peer`) | yes |
| `serving.slot_wait` | 2 s | `budget::SLOT_WAIT` | yes |
| `dht.k` | 20 | `Config::new` `k` 20, bucket size and replication | yes |
| `dht.alpha` | 3 | `alpha` 3 | yes |
| `dht.position_bits` | 16 | `Rules.position_bits` 16 | yes |
| `dht.nodes_per_identity` | 16 | `Rules.nodes_per_identity` 16; a node always runs as index 0 | partly |
| `dht.listing_sources` | 2 | `listing_sources` 2, which sets `Found.checked` and is never required | partly |
| `privacy.relay` | not set | none: bodies fetched straight from the provider | n/a |
| `bounty.builder_share` | 50% (launch) | `Bounties.BUILDER_SHARE_BPS` 5,000, a constant | yes |
| `bounty.burn` | 5% | `Bounties.BURN_BPS` 500, out of the builder's part | yes |
| `bounty.platform` | 5% | `Bounties.PLATFORM_BPS` 500, out of the builder's part | yes |
| `bounty.minimum` | 1,000 UNB | `Bounties.UNIT` 1,000e18 | yes |
| `bounty.respond_window` | 30 epochs (launch) | `Bounties.RESPOND_WINDOW` 30, a constant, always on | yes |
| `partner.loan_cap` | retired (spec §73: partner bonds; the delegation that replaced them was retired by spec §89) | nothing | retired |
| `partner.idle_recall` | retired (spec §73) | nothing | retired |
| `pool.fee` | 4%, the public pool's own fee (R9.28) | the stand-in `UnbPool.FEE_BPS` 400, to liquidity providers; over UNB's own v4 pool, `V4UnbPool` swaps at the pool key's fee | yes |
| `pool.fee_later` | retired (spec §72: the public pool's fee is its own) | nothing | retired |
| `pool.fee_later_agents` | retired (spec §72) | nothing | retired |
| `pool.seed_lock` | not set | the stand-in's seed shares go to the deployer, unlocked (`chain::deploy_as`, `addLiquidity(…, me)`); 1,000 shares locked at `0x…dEaD` (`MINIMUM_LIQUIDITY`) | n/a |
| `pool.seeding` | UNB's existing public pool on Arc | `V4UnbPool` over UNB's v4 pool when the network file names one (`chain/deploy.rs`), else a stand-in `UnbPool` the deploy seeds; named once at construction, not by a `setPool` | partly |
| `pool.own_lp` | not set | | n/a |
| `pool.trade_tax` | 4% | | not built |
| `pool.trade_tax_to` | Unbrowse | | not built |
| `agent.confirm_over` | retired (spec §72: approvals are the agent's) | no confirmation for fees; a fetch over `max_fetch_usdc` is refused | retired |
| `agent.max_fetch` | 0.05 USDC | `store::MAX_FETCH_USDC` 0.05, the default of the owner's `max_fetch_usdc`: a network fee up to it is paid without asking (spec §72 item 2) | yes |
| `agent.confirm_timeout` | retired (spec §72) | none for fees; the owner's ask for hands waits 300 s (`hands::ASK_WAIT`) | retired |
| `launch.gate_payers` | retired (spec §72: three opening gates) | | retired |
| `launch.pilot_agents` | 1,000 | | n/a |
| `launch.pilot_length` | not set | | n/a |
| `relay.margin` | retired (spec §79), now `fees.batch_margin` | | retired |
| `listing.reserve_root_interval` | 1 hour | `reserve.rs` `interval`, 3,600 s, on a node run as the root poster; no rewards reserve runs one (R2.20) | partly |
| `routes.description_max` | not set | no limit; a signed listing is at most 7 KiB (`peers::MAX_SIGNED_BYTES`) and an agent is shown 300 characters (`api::listed_text`) | n/a |
| `routes.binding_window` | 30 epochs | | not built |
| `routes.optout_recheck` | 1 epoch | `unbrowse-learn`'s `robots.rs` evaluates rules; nothing calls it | not built |
| `routes.site_hosts_max` | 64 | `Domains.sol` `HOSTS_MAX` 64 | yes |
| `escrow.wait` | not set, open (§76.2 item 11, §81) | `Domains.sol` `escrowWait`, fixed at deploy: 14 epochs on the devnet and testnet (`chain::ESCROW_WAIT`, the network file's `escrow_wait`) | n/a |
| `domain.witnesses`, `domain.majority` | 5, 3 | `Domains.sol` `WITNESSES` 5, `MAJORITY` 3 | yes |
| `domain.commit_window`, `domain.reveal_window` | 1 epoch each | `draw` sets `commitEnd` and `revealEnd`, block numbers, an `epochBlocks` apart | yes |
| `domain.stake`, `domain.recheck` | 10% of the witness's own counted stake at the request; 1 times the largest answer deposit still held (spec §85 item 6) | `STAKE_BPS` 1,000 of the pledge (`answerDeposit`), the pledge at most the own stake that counts now (`ownCounted`, `RouteStakes.heldOn(.., 0)`); `RECHECK` 1 (`_largestHeld`) | yes |
| `domain.deposit`, `domain.witness_fee` | not set, open (owner), in USDC | `Domains` constructor immutables `deposit` and `witnessFee`, with no default: a zero fee is refused (`ZeroAmount`), and five fees over the deposit (`FeesOverDeposit`); `chain deploy --domain-deposit --witness-fee`, DeployLean `DOMAIN_DEPOSIT`, `DOMAIN_WITNESS_FEE` (required) | n/a |
| `domain.minority_loss` | not set, open (owner), a share (spec §87) | `Domains.minorityLossBps`, a constructor immutable in basis points, 1 to 10,000 (`ZeroAmount`, `BadShare`); `_minority` at `settle`: when `MAJORITY` reveals name one wallet, each reveal naming another loses that share of its answer deposit, burned; no-file reveals and non-revealers lose nothing; first rounds and re-checks; `chain deploy --minority-loss`, DeployLean `DOMAIN_MINORITY_LOSS_BPS` (required) | yes |
| `domain.seasoning` | 90 epochs | `SEASONING` 90 | yes |
| `domain.seed_delay`, `domain.max_probes`, `domain.draw_history` | 8 blocks, 64, 8,191 blocks | `SEED_DELAY` 8, `MAX_PROBES` 64, `HISTORY_BLOCKS` 8,191 | yes |
| `escrow.unclaimed` | not set | it stays in Settlement; nothing expires it | n/a |

## Annex C. Open items against the code

### C.1 Open parameters

| Parameter | What the code does now |
|---|---|
| `fees.suggested_detail` | Picked for now: 0.01 USDC (`STARTING_FEE`), §77.1's interim default |
| `rating.rebuttal_window` | Nothing; no ratings |
| `rating.escalation_start` | Nothing |
| `rating.canary_penalty` | 30 epochs, as a client default (`CANARY_PENALTY`) |
| `rating.declared_fault` | Nothing |
| `rating.payer_weight` | A client default: zero without a record, else the geometric mean of `x/(x+h)` over age, spend and spread (`Record::weight`) |
| `rating.decay` | A client default: `δ = 0.5^(1/7)` an epoch (`decay`) |
| `ranking.evidence_cap` | No cap on the pass rate's evidence |
| `bond.resize` | Retired by spec §85: the bond has no size |
| `liveness.reports` | Picked in effect: nobody reports; each caller sets an entry aside from its own tries (`share::Dark`) |
| `privacy.relay` | Picked in effect: no relay; a provider sees every body it serves and to whom |
| `fraud.detector` | Picked: version 1 (`FraudCourt.DETECTOR`, the `unbrowse_detector` crate) |
| `fraud.proof_system` | Picked: SP1 with a Groth16 verifier (`FraudCourt.verifier`) |
| `pool.seed_lock` | The stand-in pool's seed shares are the deployer's, unlocked |
| `pool.own_lp` | Nothing |
| `launch.pilot_length` | Nothing |
| `routes.description_max` | No limit set; the 7 KiB signed-listing bound caps it in practice |
| `escrow.wait` | Picked at deploy: 14 epochs on the devnet and testnet (`chain::ESCROW_WAIT`) |
| `escrow.unclaimed` | Picked in effect: kept in Settlement for good |

### C.2 to C.4

| Item | What the code does now |
|---|---|
| C.2 D-team, the team's share | Nothing: no allocation or locks in the code |
| C.3 D-fee3, the company's share of UNB volume | The stand-in pool's 4% stays with liquidity providers; no trade tax and no company share. The company's income in the code is the 5% platform share, paid at once to `platform` |
| C.4 Onboarding at the alternative budget | Nothing: onboarding has no UNB budget |
