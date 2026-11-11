# Economy migration to §41 + §47 (USDC rail, per-wallet bond, holder serving)

> A record of how the lean contracts reached today's economics, kept as written at each step. All three increments
> are done. What the contracts do now is in [README.md](README.md); where the money goes is in
> [docs/MONEY.md](../docs/MONEY.md). Since this was written: the per-route pledges below are gone (increment 2), the
> buy-and-burn swap runs inside `LeanSettlement` through the pool, the devnet's test USDC counts in 18 decimals (6 on
> Arc and with `UNBROWSE_DEVNET_USDC_DECIMALS=6`), and the `UnbrowseAccount` delegate was added (a fee credit was added too, and removed again on 31 October 2026).

Target: `unbrowse-papers` **staging**, authoritative where it and prose differ being `formal/UnbEconomy.lean` (machine-checked). Built as separate, forge-tested, node-wired increments — not one commit. Bounties (§42) are out of scope by the owner's instruction.

## The authority, and one resolved conflict

- **Split:** `formal/UnbEconomy.lean` §1 and spec **§47.2** — **55 / 30 / 5 / 5 / 5** (contributor / website escrow / platform / **holders that served** / buy-and-burn). §41.1's prose still says 60/30/5/5 and holders only on failed lines; §47.2 is newer and is what the proofs encode, so it wins. **Shipped** (this branch's first commit).
- **Currency (§41.1):** prices in dollars, **paid in USDC**; deposits, agent caps, vouchers, receipt lines and claims in USDC; the Settlement holds USDC. **UNB is only** the entry bond, forfeits (burned), the buy-and-burn, and ownership. Holding UNB pays nothing; `payout_ignores_stake`.
- **Bond (§33.2, §38.3, proofs §4):** one per wallet (one ERC-8004 identity), in UNB, network-priced by `bondNext`; capacity `k0 + clean·γ`, stake-independent; vesting 14 epochs; unbonding 30 epochs; forfeit = bond + unvested, burned; **zero-stake start** — while under price, half of each claim is withheld into the bond.

## Increment 1 — the USDC rail (§41.1) ← done

The split stays 55/30/5/5/5; only the **currency** of the fee side moves to USDC. The bond side stays UNB.

**Contract (`LeanSettlement`):**
- Two tokens: `usdc` (fees) and `unb` (bond). Deposits, `requestWithdraw`/`withdraw`, `spendable`, the claim split (site escrow, platform, serving holders, contributor) and `claimEscrow` all in **USDC**. `pledge`/`unpledge`/`release` stay **UNB**.
- Burn share (5% USDC): bought and burned in-contract now. Settlement names a UNB/USDC pool behind `IUnbPool`, fixed at construction; each claim call adds its burn share to a burn buffer, and `burnBatch`, once an epoch and callable by anyone, buys UNB with at most 0.5% of the pool's USDC reserve from it and burns it (R4.6); withheld USDC buys the bond's UNB at the claim (R6.8, R6.9). With no pool, no liquidity, too much price impact or a misbehaving pool, the claim is paid in full (with an event) and the burn buffer waits (the batch reverts with the reason). `src/lean/Pool.sol` (`UnbPool`) is the stand-in pool. The contract keeps `split_conserves`.
- Constructor gains `usdc_`.

**Node (`chain/`, economy):** deploy a devnet `USDC` mock (6 decimals, faucet); `deposit`/`claim`/escrow read and move USDC; `faucet` funds USDC for fees and UNB for the bond; `wallet` shows the USDC deposit and earnings and the UNB bond apart. Regenerate `LeanSettlement.json` + add `USDC.json`.

**UI (`window`):** the wallet/overview show USDC for pay (deposit, earned, spendable) and UNB for the bond; the bond alone is a dollar estimate at the pool TWAP (§41.1 "on screen").

**Tests:** `forge test` two-token; node builds; the devnet redeploys (code-hash changes).

## Increment 2 — the per-wallet entry bond (§6, §33.2, proofs §4, UnbLaunch, UnbShare) ← done

Replaced the per-route `pledge`/`listEntry`/`holdRoute` pledges with **one bond per wallet**, built in slices:
- **Bond math library** — `bondNext`, `closePrice`/`joinPrice` (fall clamp), `basePrice`, `target`/`refFees`/`fillWeight`,
  `capacity`, `withheld`, `forfeit`; forge-fuzzed against the UnbLaunch/UnbShare theorems and Lean's `#eval` vectors.
- **B1** — one bond gating all listings; network price advanced lazily at each epoch close with the 30-epoch J̄ window;
  join-on-first-list fixing the base price; zero-stake start (half of each claim withheld into the bond to target =
  one bond); 30-epoch unbonding; node + UI (`postBond`/`requestUnbond`/`unbond`, the wallet's "Entry bond" panel).
- **B2** — the φ̄ fee-share target (R6.22): per-wallet windowed φ_a, O(1) running Σφ/Σ fillWeight aggregates,
  snapshotted at each epoch close. Trustless stand-in for the global recompute (an unbounded loop or keeper otherwise).
- **B3** — base-price min-since-join (R6.10): a stored close-price series and a lazy per-wallet fold, so a wave's price
  lands on the wave and a later fall lowers an existing wallet's target.

**Pending infrastructure, documented in the contract (not oversight):**
- **Moved identity (R6.21)** — needs the ERC-8004 identity registry's `ownerOf`; until it exists there is no owner to
  check. Lands with that registry.
- **Fraud forfeit (R6.15–16)** — the arithmetic is in `Bond.forfeit` and proved, but *what counts as provable fraud*
  is OPEN (owner) in the spec and no on-chain oracle decides it. Forcing it would require a privileged seize, which the
  immutable contract forbids by design. Lands with the fraud-proof mechanism, never as an admin power.

## Increment 3 — the holder-serving role (§7, §27.8, §47.2 holder share) ← done

The contract already pays serving holders 5% (the receipt `holders` field). Built the node side:
- Opt-in wired to the dormant `hold_routes` setting, with a real "Serve routes for others" switch in Settings.
- A `hold_tick` on the per-minute loop: when on, the node finds other contributors' routes for the sites it engages
  (its own routes, the hosts it has walked, and what it already holds), registers as a holder on-chain
  (`holdRoute`), and stores each (`held.json`) so `ServedListings` serves them — a seeker that routes through the node
  then names it a holder and it earns the serving share. Over the `storage_gb` bound it drops the oldest and releases
  it on-chain; turned off, it releases everything.
- Tests: `max_held` bounds by the setting; the two-node integration test (forked-Arc, `#[ignore]`) holds, serves and
  then releases a peer's route; the contract's holder-payment tests already prove a held route is paid.

**Pilot limitation (documented):** discovery is by the sites the node engages, not by its exact DHT position — holding
by position (a node near a site's key serving it) is a follow-up (§26, §53). Byte accounting is a per-route estimate,
not a true `storage_gb` count (§7 leaves the accounting to the owner, R7.3).

## Increment 4 — stake earns a share of each route's fees (spec §71, R6.24 to R6.28) ← done

Adopted by the owner on 31 October 2026. It reverses spec §57 (stake earns nothing) and retires R6.22.
- **R6.22 retired.** The φ̄ fee-share target is gone: `Bond.target`, `refFees`, `fillWeight` and `ceilDiv`, the
  per-wallet φ ring, the running Σφ/Σ fill-weight aggregates and `phiBar`. Withholding fills the bond to its base price
  `B_a` only (R6.8, R6.9). `bondOf`'s third field is now `assigned`, the bond staked on routes.
- **The split (R6.25).** For each claimed passed line, the contributor share `c` pays `⌊0.7·c⌋` (`Bond.entryPart`) to
  the serving entry's wallet and adds the rest (`Bond.poolPart`) to the pool of the entry's route; with no counted stake
  on the route the entry is paid all of `c`. The site, platform, server and burn shares are unchanged.
- **The pool (R6.26).** `RoutePool`, a library of O(1) books: one running sum per route, `acc += ⌊p·10³⁶/Σ⌋`, and
  per staker `⌊σ·(acc − d)/10³⁶⌋`, checkpointed at every change to its counted stake. Dust stays in the pool. Earnings
  are collected with `LeanSettlement.collectPool(route)` and paid like any claim: withheld while the bond is short, then
  vesting over 14 epochs.
- **The gate and the warm-up (R6.27).** Each entry counts its passed lines (`entryRoute`); at the twentieth its
  contributor's stake on the route counts, checkpointed. A credit moved to another contributor takes the gate back.
  Stake added in an epoch counts from that epoch's close; stake taken off stops at once.
- **RouteStakes.** The books are a contract of their own, deployed just before Settlement and naming it: Settlement's
  runtime and creation code had no room under EIP-170 and EIP-3860. Settlement's constructor takes it as its last
  argument and refuses books that name another address or epoch length. Wallets stake there (`stakeOn`,
  `unstakeFrom`); only Settlement feeds the pools.
- **Leaving and unbonding.** `leave` needs nothing assigned (`StakeAssigned`); `requestUnbond` takes only bond above
  both the base price and what is assigned.
- **The forfeit.** `RoutePool.forfeit` voids every route stake of a wallet at once, without looping over its routes,
  and `clear` takes a void record out of its route's pool, burning what it had earned. Nothing calls them yet: the
  fraud proof isn't built (README §12).

**Tests:** `test/lean/RoutePool.t.sol` (checkpointing against a loop model, the warm-up, the gate, the forfeit), the
pool's arithmetic in `Bond.t.sol`, the split and the hooks in `Settlement.t.sol`, two stakers and a moved credit in
`Listings.t.sol`, and two new invariants. Settlement is redeployed.

## Increment 5 — verifiers, delegation and fraud proofs (spec §73 and §73.5, R6.24 to R6.34) ← done

Adopted by the owner on 31 October 2026, with the red-team amendments of §73.5.
- **Anyone stakes on any route (R6.24).** The 20-line gate (`POOL_GATE`, the entry's `passed` count, `qualify`,
  `disqualify`, `gatesOf`) is gone. `entryRoute` answers the route alone.
- **Checks, and no lapse (R6.27, R6.29, spec §91).** Stake counts once the wallet checks the route and keeps counting until
  it is taken off, forfeited or its identity moves: its entry served
  a claimed passed line another identity paid, or it paid another identity's entry there at least the price in that
  entry's signed listing, and the claim carried the listing and its terms (`FraudCourt.check`, `Listings.showAndClaim`).
  There is no lapse bucket and no timer: a route's counted stake moves only with a warm-up fold, an unstake or a forfeit,
  so a claim on a route idle a thousand epochs costs what one after a single epoch costs, with nothing but a warm-up
  fold per touch. Settlement passes the route, contributor, payer and the serving entry through the per-line call
  (`RouteStakes.line`), so a serving check is kept against its entry as a payer's is. `showAndClaim` gains a `terms` argument beside the listings shown.
- **Cooling (§73.5 item 7).** Stake taken off a route cools, assigned and earning nothing, for `claims.unbond` before
  `release` frees it; `leave` waits for it.
- **Delegation (R6.30).** Vaults in RouteStakes: shares, a running sum per share for the delegators' `(1 − κ)·D/B`, a
  commission that changes after `claims.unbond`, undelegation that waits `claims.unbond` and trims the wallet's stake.
  Delegated UNB counts in the bond for withholding, staking and `requestUnbond`.
- **FraudCourt (R6.15 (a), R6.16, R6.34).** New, made by RouteStakes's constructor. Committed proofs revealed after an
  epoch; conviction forfeits the whole bond, delegated UNB, vesting claims and pool earnings; 25% of the own bond to the
  earliest commitment revealed, or burned. Backers with a check through the fraudulent entry in the window before the
  fraud (kept per wallet, route and entry) are frozen for the 7-epoch vote with their earnings on the route held, then
  burned up to 10× the fraudster's own bond pro rata, earnings too, and marked for 90 epochs, or spared, earnings paid, by
  `markBroken` before the commitment or a quorum of 20 jurors finding it accidental. Checks from a fresh payer wallet
  (`check`). Jurors are at base for 90 epochs, tracked exactly, with no live entry on the route (`jurorOf`). Settlement
  gains `forfeit`, callable by the route stakes alone, and `track`; its DNSSEC record parsing moves into `FixedDNSSEC`.
- **Retired.** Partner bonds and the "lent UNB can't be staked" clause (R9.24 to R9.26) were never built here and
  aren't now.

**Tests:** `RoutePool.t.sol` (checks and idle routes against a loop model, cooling, the backing freeze and cap),
`Settlement.t.sol` (verifiers with no entry, lapsing, priced checks, delegation), `Listings.t.sol` (`ListingsFraudTest`,
`ListingsVoteTest`), and the invariant handler's verifier and delegators. Settlement is redeployed.

## Increment 6 — no delegation (spec §89, 4 November 2026) ← done

Owner decision: delegation is removed (R6.30 retired). UNB enters a bond only as the wallet's own stake: the withheld
half of claims, a bounty release's builder part, and top-ups the wallet signs (`RouteStakes.stakeOn`).

- **RouteStakes.** Removed `delegate`, `undelegate`, `withdrawExit`, `setCommission`, `kappaOf`, `split`, the views
  `delegated`, `vaultOf`, `positionOf`, `due`, `fraudEpoch`, the events `Split`, `Delegated`, `Undelegated`,
  `ExitWithdrawn`, `CommissionSet` and the errors `NoIdentity`, `NoShares`, `NotYet`, `BadCommission`, `NotSplit`.
  `Convicted` lost `delegatedBurned`; `Unfrozen` lost `delegated`. `collect(route, who)` takes a route key only. It holds
  no UNB at all; Settlement holds every bond, as the wallet's own.
- **LeanSettlement.** `bondOf(wallet)` returns `(bond, filled, cooling, joined, left)`; `own` is gone, `filled − bond`
  is free to withdraw. `collectPool(route)` takes a route only.
- **Fraud.** The reporter's share (25%, `fraud.reporter_share`) is taken on the whole bond, all of it the fraudster's own
  (R6.16, R6.32). A marked wallet's pool earnings are burned at collection, all of them (R6.33). `Domains` and
  `FraudCourt` drop the "at most its own part of its bond" cap; the counted stake is all own.
- **Sizes** (deployed runtime bytes): RouteStakes 24,558 to 17,868; LeanSettlement 22,343 to 22,292; Domains 22,339 to
  22,291; Bounties 10,756 unchanged (metadata only).
- **Redeploy needed.** The RouteStakes on live networks still has delegation. The next deployment drops it; the code
  hash changes, so nodes refuse the old deployment (`chain::usable`).

**Tests:** delegation tests deleted. Added `test_noDelegationEntrypointExists` and
`test_collectPool_paysTheWholeEarningsToTheStaker` (`Settlement.t.sol`); `invariant_delegatedUnbIsConserved` became
`invariant_theRouteStakesHoldNoUnb`; `invariant_settlementUsdcEqualsItsLiabilities` is exact (no vault dust).

## Out of scope
Bounties (§42). The §41.4 open items (D-fee3, D-own, bond re-pricing after a crash).

## Break reports and witness identity (10 November 2026)

- **A break report risks 1% of its exit.** `Breaks.FALSE_REPORT_SLASH_BPS = 100` is the conservative default for an
  amount spec §96.4 leaves OPEN; the owner confirms or changes it. The risk leaves the reporter's bond when it files
  (`LeanSettlement.holdBreakRisk`) and is held by `Breaks`: burned on a void, returned on a lift or by `returnRisk` once
  `VOID_WINDOW` has passed. Charging it at the void instead let a reporter release the cooled stake first, after which
  every void reverted and the report stood unvoidable.
- **A line is evidence once, and a void is a paid call.** Report and void spend the line under Settlement's claim key
  (payer, agent key, voucher epoch, leaf). A void's passed line must already be claimed (`spentLine`) and pay at least
  the entry's fee as it was when the report was filed, so the contributor can't cut its fee to void cheaply.
- **One controller, one party.** `LeanSettlement.controllerOf(w)` is the first payer `w` signed a claimed voucher for
  as its agent key, else `w`; revoking or expiring the key later doesn't undo it. A witness draw seats one wallet per
  controller and none of the requester's or claimed wallet's controller; a bounty builder of the poster's controller
  stakes its part at par (`RouteStakes.stakeForAtPar`), never at the early multiplier. `sameController` is gone. Wallets
  the chain can't link remain separate parties: see the open items in `README.md` §2c and the audit notes.
- **A bounty stake belongs to its wallet generation.** `RouteStakes` keeps a wallet's bounty stake with the generation it
  was staked in, so after a fraud proof it shelters nothing the wallet stakes later.
- **A fraud case's reporter is the earliest commitment made before the case opened.** A commitment made after an
  uncommitted reveal names nobody and doesn't move the case's `since`.

The Settlement, RouteStakes, Domains, Bounties (and the Breaks it makes) and FraudCourt (made by RouteStakes) runtimes
changed: the owner redeploys the whole set (`unbrowse-node chain deploy`, docs/OPERATIONS.md §3) and ships the new
network file with a node release; nodes pin the new runtimes (`unbrowse-node/app/contracts/runtime.json`) and refuse
the old ones.

## Open findings closed (10 November 2026, second pass)

The security round's contract findings left open as "needs an economy/spec decision" are closed here with the most
conservative rule that removes each attack. Every value a rule introduces is an **owner-tunable default**: a constant
the owner may change, which is a new deployment.

- **Earned stake weighs early only when its source added paid use (spec §93, R6.38).** `RouteStakes.line` notes, in
  transient storage for the transaction, whether each contributor's entry served a counting line on the route (it added
  its price to the route's paid use) or one that added none (a skill's line, a failed line past the cap, a line below
  the fee). `stakeFor` weighs the withheld half early only for the first, and never once the second was seen. A bounty
  release's builder part is always staked at par (`LeanSettlement.bounty` lost its `earlyWeight` argument; `Bounties`
  lost `_oneParty`). A server's withheld share and withheld USDC staked later by `stakeHeld` weigh their UNB. A bounty
  or a skill line from a wallet the chain can't link to the builder no longer buys up to ~5.9x weight for ~10%.
- **A void costs its caller what it burns (spec §96, R8.37).** `Breaks.voidBreak` burns the report's risk and takes
  `VOID_MATCH_BPS` (10,000: as much again) of the caller's own UNB and burns it; the caller approves `Breaks` first
  (`VoidMatched`). A contributor paying its own entry from an unlinked wallet used to burn a reporter's 1% for one
  line's platform and burn shares. A lift past the window takes nothing. The constructor refuses a zero
  `FALSE_REPORT_SLASH_BPS`, and a report whose risk rounds to zero reverts `NoExit`.
- **A self-conviction costs backers no more than it costs the fraudster (R6.31, R6.33).** `RouteStakes.BACKING_CAP`
  (10x) became `BACKING_CAP_BPS` = 7,500 of the fraudster's forfeited bond: what it loses even when it reports itself.
  `RoutePool.unfreeze` burns a backer's held earnings in the share its stake was burned and returns the rest to its
  record; `RouteStakes.unfreeze` marks it for that share of `MARK_EPOCHS`. `convict` opens no proof (returns `k` = 0)
  when the forfeited bond is under `MIN_BACKING_BOND` = 1,000 UNB, so a no-bond or dust-bond wallet can't freeze a
  route's backers and every proof that does costs its fraudster at least 750 UNB. `papers/params-map.json` lists
  `fraud.backing_cap` as unmapped until the papers follow.
- **Free failures are bought only with paid use the chain can't link, by value (R4.20).** `FailureCap.count` takes the
  line's `contributor` and `amount` (Settlement passes them). A paid line counts toward `n` only when the contributor is
  neither the payer nor its key nor of the payer's controller, and adds its amount to the window's paid value. Past the
  floor's `ρ·N` (5) free failures, one more is free only while the free failures' value stays within `FAIL_VALUE_BPS`
  (1,000) of that paid value; otherwise it pays, and isn't counted as `charged`. `Tally` gained `paidValue`,
  `freeValue` and `freed`. The views (`failFree`, `chargeableFailures`, `countsOf`) and their ABI are unchanged.
- **Only the poster reopens (R8.5, R8.28).** `Bounties.reopen` reverts `NotPoster` unless its caller is the stake's
  poster. Anyone could reopen before: a builder could delist its entry, reopen a stake its poster thought settled,
  report from a second wallet and wait out `RESPOND_WINDOW` to `burnSilent` the poster's whole stake. The node never
  called `reopen`; nothing on it changes.
- **Every witness answer is at risk the same way (spec §87, R4.15).** `Domains._minority` reads a round's reveals
  on two sides, naming the round's wallet or not; when `MAJORITY` are on one side, each reveal on the other loses
  `minorityLossBps`, burned, a "no file" answer included, so a re-check's overturning answer risks what a naming one
  does. A reveal off a value `MAJORITY` reveal loses the same, and so does every witness that committed and never
  revealed. A drawn witness that never committed is taken off the list (`Unenlisted`). A first round that fails
  without `MAJORITY` reveals against its wallet returns the requester's deposit less the fees (it burned before); a
  re-check that stands without `MAJORITY` naming the wallet returns the challenger's UNB.
- **Swaps read a price the transaction can't move (R4.6, R6.9, R9.27).** `IUnbPool` gained `steadyReserveUsdc()`
  and `steadyQuoteUnbOut(usdcIn)`, and Settlement's cap, quote and impact guard read only those. `UnbPool` snapshots
  its reserves at the first change of each block (`startOfBlock`): the steady quote is zero when the price now gives a
  buyer of UNB less than at the block's start by more than `MAX_DRIFT_BPS` (100), or the pool was empty then, and the
  steady reserve is the lower of the two. `V4UnbPool` notes the pool's price and liquidity at construction, after each
  of its swaps and on `poke()` (anyone), and holds quotes to the latest sighting from an earlier block (`seenBefore`).
  A claim whose swap a transaction pushed waits as held USDC (`WithholdHeld`), a burn batch reverts
  `Refused(NoLiquidity)`. Owner step: after a price move of more than 1% with no swap through the adapter, anyone
  (the node, or a burn-batch caller) calls `poke()` a block before the next swap. A new pool is swapped through from
  the block after it is seeded.
- **Lows.** Stake a proof froze and gives back (spared, or the part the cap left) cools on the route for
  `claims.unbond` (`RoutePool.coolBack`) instead of becoming free bond at once. `FraudCourt.commit` renews a commitment
  hash that expired unrevealed. A later reveal naming an earlier commitment calls `RouteStakes.refraud`, moving the
  proof's fraud epoch back to the commitment's; `RoutePool.unfreeze` judges reach against the final epoch, so a backer
  frozen by a front-run uncommitted reveal for a check made after the commitment is spared. `DeployLean.s.sol`
  requires chain 31337 or 1337 (`requireDevnet`): it deploys open-faucet test tokens and a stand-in pool.

Sizes after these fixes (deployed runtime bytes, limit 24,576): LeanSettlement 24,221 (355 to spare), Domains 23,300,
FraudCourt 22,816, RouteStakes 19,756, Bounties 10,619, V4UnbPool 10,416, Breaks 9,792, UnbPool 5,509, FailureCap
3,111. Every contract of a deployment changed: the owner redeploys the whole set (`unbrowse-node chain deploy`,
docs/OPERATIONS.md §3) and ships the new network file with a node release; the node's artifacts and
`unbrowse-node/app/contracts/runtime.json` are regenerated from this build, so nodes refuse the old runtimes. A new
pool is swapped through from the block after it is seeded; the node notes a v4 pool's price (`V4UnbPool.poke`) when
its burn batch can't swap and the adapter's last sighting is more than a twenty-fourth of an epoch old.

## Third audit round (11 November 2026)

- **A controller is the root of its whole key set (R2-CONTRACTS-2).** `controllerOf` read one hop (`_firstPayer`), so
  two wallets each the other's key, or a key of a key, were separate controllers and could fill several witness seats.
  `LeanSettlement` now keeps a union-find (`_up`, `_below`): each first claimed voucher of a (payer, key) pair joins the
  two sets, the smaller under the larger's root (the payer's on a tie), so a path is at most log2 of its set's size.
  `controllerOf` returns the root; `Domains.draw`, `FailureCap._apart` and every party test compare roots. A wallet that
  signed its own vouchers first no longer escapes the join, and a join is never undone (revoking or expiring the key
  clears `linked`, not the set). No claim reverts for it. LeanSettlement grew to 24,342 bytes (234 to spare).
- **Swaps are held to a price averaged over a window (R2-CONTRACTS-1).** The one-block reference let a price pushed at
  the end of block N be block N+1's reference, and `poke` could record a pushed price. `Twap.sol` keeps a running sum of
  price times blocks with two anchors a window apart. `UnbPool` notes, at the first change of each block, the price that
  block began at, held since the last change: exact. `V4UnbPool` notes samples (construction, its swaps, `poke`); the
  blocks between two samples count at the better of the two for a buyer, and the blocks since the last at the better of
  the last two, so one sample taken at a pushed price weighs nothing. `steadyQuoteUnbOut` is zero when the price now
  gives a buyer of UNB more than `MAX_DRIFT_BPS` (1%) less than the mean over `WINDOW_BLOCKS` (900), or there is no mean
  yet (a pool is priced a whole window before Settlement swaps through it). New views: `meanPrice` on both pools,
  `sampleDue` and `SAMPLE_BLOCKS` (112) on the adapter. The node samples the v4 pool on every claim pass once a sample is
  due (`chain::claims::note_pool_price`). What moving the reference costs: a price pushed against a buyer by `d` and
  held `k` of the window's blocks moves the mean by about `d·k/900`, so it passes only once held about `(1 − 1%/d)` of
  900 blocks, re-pushed against every arbitrage trade meanwhile. Accepted limit, v4 only: the adapter sees the pool's
  price only when called, so a party that can order every sample in a window (sandwich each sample with a push and its
  undo) can move the mean without holding the price, at a round trip's fees per sample, two windows' worth (about 16)
  before it gains, for a profit of at most `d` times one capped swap. A buyer-favourable push sampled once can raise the
  mean and refuse Settlement's swaps for up to a window: liveness only (the withheld half waits, the batch waits).
- **A v4 sample can't price the blocks before it (R3-CONTRACTS-1).** `Twap.note` valued the blocks between two of the
  adapter's samples at the better end for a buyer, so a buyer-favourable price pushed for one `poke` and undone in the
  same block priced every block since the last sample, and the next stretch too, raising the mean and keeping
  Settlement's swaps refused. Now a stretch counts at whichever end is nearer what the stretch before counted at
  (`held`), the blocks since the last sample count at `held`, and no stretch steps more than `STEP_BPS` (100) from the
  one before. A sample pushed either way and let go weighs nothing; a run of pushed samples moves the mean at most 1%
  per stretch, so moving it by `d` takes about `d/1%` stretches in a row at the pushed price, held across that many
  samples. What remains, and its bound: a genuine move of the price is followed at 1% a stretch (`SAMPLE_BLOCKS`, 112
  blocks while a node samples), so after a real rise of UNB of `d` Settlement's swaps through a v4 pool wait about
  `d/1%` stretches plus a window before they go again; the withheld half waits as USDC meanwhile and the node's claim
  pass stakes it (`stakeHeld`) once they do. An attacker that keeps conversion stalled must keep pushing at every
  sample, a round trip's fees each, and once it stops the stall ends within that bound. `UnbPool` is unchanged: it
  sees every block's opening price.
- **A claim's withholding swap gets all of POOL_GAS or the claim reverts (`LowGas`).** With the price window, the pool's
  first change in a block writes its block-start reserves and price sum; an estimate made against the block before
  doesn't see that, so a claim sent at its estimate (the node's, or any third party's) could run out of gas once mined.
  `_tryBuy` now checks `gasleft() >= POOL_GAS + POOL_GAS / 32` first, as the bounty hook does: an estimate always leaves
  the swap its whole allowance, which the pool's extra writes fit inside, and nobody can starve the swap into a held half.
  A claim's gas limit is now at least about 1.03M plus the rest of the claim; the gas it uses is unchanged. The node also
  sends claims and `stakeHeld` with `FIRST_IN_BLOCK_GAS` over the estimate (`chain::gas::swap_limit`).

## Domain witnesses removed (11 November 2026)

The owner removed the domain proof by HTTP witnesses (R4.15), added on 2 November 2026 (8f2690e7). A domain is proven
by DNSSEC only (R4.14, `claimEscrow`); a domain without DNSSEC can't be proven, and its site share waits in escrow until
it has DNSSEC and a proof is submitted. The entries above that describe witnesses are history.

- **Domains.** The constructor is `(settlement, anchors, escrowWait, epochBlocks)`: `deposit_`, `witnessFee_` and
  `minorityLossBps_` are gone. Gone with them: `requestDomain`, `recheck`, `enlist`, `unenlist`, `rebuild`, `draw`,
  `commit`, `reveal`, `settle`, `release`, and the views `bindingOf`, `roundOf`, `depositsOf`, `witnessOf`, `openOf`,
  `rounds`, `tickets`, `ticketCount`, `weight`, `ownCounted`, `answerDeposit`, `commitment`, `locked`, `deposit`,
  `witnessFee`, `minorityLossBps`; the constants `WITNESSES`, `MAJORITY`, `SEASONING`, `STAKE_BPS`, `RECHECK`,
  `REPORTER_BPS`, `SEED_DELAY`, `MAX_PROBES`, `MAX_DRAW_PROBES`; the events `Enlisted`, `Unenlisted`, `Rebuilt`,
  `Requested`, `Drawn`, `Committed`, `Revealed`, `Settled`, `DomainBound`, `Unbound`, `Slashed`; and the errors that only
  they raised. `Site` keeps `wallet`, `since` and `inception`; there is no backlog and no seasoning, so a DNSSEC owner
  sets its whole site policy at once. `Domains` imports nothing from `RouteStakes` and holds no token.
- **LeanSettlement.** `burnFromDomains` is gone. `controllerOf` stays: `FailureCap` and `RouteStakes` count parties by it.
- **Deploys.** `DeployLean.s.sol` no longer reads `DOMAIN_DEPOSIT`, `DOMAIN_WITNESS_FEE` or `DOMAIN_MINORITY_LOSS_BPS`;
  `chain deploy` takes only `--juror-stake` (and `--pool`).
- **The node.** `witness.rs`, its background pass, the `witness` setting (settings format 5 drops it from an older
  file), `domain prove-http`, `domain witness`, the `domain_prove_http` owner command and `Domains` as an allowance
  spender are gone. `domain status` answers the DNSSEC proof and the escrow, with a `note` for an unproven domain.
- **Tests.** `DomainWitnesses.t.sol` and every `test_http_*` are deleted. `DomainsInvariants` drives claims, DNSSEC
  proofs, releases and quiet epochs only. The controller tests moved to `Controllers.t.sol`.
- **Redeploy needed.** `Domains`' code hash changes, so nodes refuse a deployment made before it (`chain::usable`).
