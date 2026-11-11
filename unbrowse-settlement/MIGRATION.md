# Migration: from the bond economy to route coins (stage B)

Stage B moved Settlement from the bond economy (an entry bond, route stakes and pools, a fraud court, five-way fees,
withholding and vesting) to the route-coin design of 10 November 2026: each line splits 65 / 30 / 5 and the route's
share flows into the entry's coin (`protocol/spec/04-fees.md`, `06-route-coins.md`). This file records what was removed
and why, what changed shape, what happened to the tests, and what a node or client must change. What the contracts do
now is in [README.md](README.md).

## Where the earlier contracts are

- The last commit with the earlier contracts on the security line is the security branch head `7266b16c`.
- On this branch, `a41172163` is the last commit whose Settlement builds the old economy: it has the bond, the route
  stakes, the fraud court and the old bounties beside the new coin contracts. The stage B commits after it, from
  `bfa991375`, remove them. `git show a41172163:unbrowse-settlement/src/lean/RouteStakes.sol` reads any of them.
- The earlier record of how the lean contracts reached the bond economy, increment by increment, is this file at that
  commit: `git show a41172163:unbrowse-settlement/MIGRATION.md`.

## What was removed, and the rule that removed it

| Removed | What it was | Rule |
|---|---|---|
| `Bond` (library) | the bond arithmetic: withholding, the wait on earnings, the route pool's split and running sum | `bond.none` |
| `RouteStakes` | stake on routes, checks, each route's pool, convictions, frozen backers and marks | `bond.none`, `coin.stake` |
| `RoutePool` (library) | the route pools' books, the warm-up, cooling and the backing freeze | `bond.none`, `coin.stake` |
| `FraudCourt` | committed fraud proofs, `markBroken`, the jurors' vote, fresh-payer checks | `fraud.none`; its listing pieces (`signedFor`, `pinKey`, `pin`, `pinned`, `listedPrice` and the price parser) moved unchanged to `Listings` and the `ListingTerms` library |
| `ISP1Verifier`, `src/lean/sp1/` (SP1's Groth16 verifier, v6.1.0) | the leak proof's verifier | `fraud.none` |
| `Bounties` | bounty stakes on an intent, released by the poster's named call | `coin.bounty-*` (`CoinBounties`: limit orders released by confirmation or by use) |
| `Breaks` | break reports by a staker that left a route (spec §96, proposed) | `coin.bounty-*`, `fraud.none` |
| `script/drive/LeakLine.s.sol` | drove a leak proof's line on a devnet | `fraud.none` |
| `script/README-coins.md` | the standalone coin deployment's notes | `DeployCoins.s.sol` is now a module of `DeployLean.s.sol` |

**Graduation was dropped** (owner, 11 November 2026). A coin's curve no longer sells out into a Uniswap v4 pool: the
whole supply sits on the curve, nothing is held back, and the curve is the coin's market for good. Graduation was
inherited from the launcher design, and its reason went with the decisions that coins never expire and are never
refunded (`coin.no-expiry`). The model holds without it: every invariant and scenario passes, and the fix still
overtakes at its sixth fetch. Dropping it removed the largest contract of the coin set and its only Uniswap v4
dependency, and with it the package's second build profile. The coin builder is removing the graduation code from the
coin contracts on its own branch.

## In Settlement

- **The platform and server shares** (`decide.one-part-to-stake`: `fees.platform` and `fees.server` are zero). The
  split was 55 / 30 / 5 / 5 and the rest burned; it is 65 / 30 and the rest, at least 5%, burned (R4.1, R4.2). Gone:
  the `platform` immutable and `payPlatform`, `MAX_SERVERS` and the servers' dedup. A line's `holders` now only names
  its server, which `CoinStakes.noteLine` compares with the payer (`coin.check`).
- **The skill split** (`skills.none`): the 90 / 5 / 5 split of a line on an entry whose listing named no site, and
  `SKILL_AUTHOR_PCT`. A listing that names no site is now refused (`Listings.NoSite`).
- **Withholding, the wait on earnings, and forfeits** (`bond.none`, `fraud.none`). Gone: the bond (`topUp`, `leave`,
  `unbond`, `bondOf`, `filledOf`), withholding into it (`stakeHeld`, `heldOn`), the wait an earner's share sat out before
  it could be withdrawn, with its constant, its withdrawal and its two views, route pools (`entryRoute`, `collectPool`,
  `entriesOn`), forfeits (`forfeit`), the bounty and break hooks (`bounty`, `holdBreakRisk`, `BOUNTY_GAS`),
  `REPORTER_BPS`, `POOL_GAS` and the `unbondEpochs`, `stakes` and `bounties` immutables; and the events `Joined`,
  `BondFilled`, `BondWithheld`, `WithholdHeld`, `HeldStaked`, `Left`, `Unbonded`, `Released`, `Vesting`,
  `PoolCollected`, `Forfeited` and `VestedWithdrawn`.
- **Nothing vests** (owner, `decide.no-claims-vest`). The site share goes to its escrow under `escrow.wait` (R4.13,
  R4.14) or to its proven wallet, and the burn share to the buffer. The route share's two payouts, staker USDC
  (`CoinStakes.claim`) and the `coin.split` fallback to the credited contributor (`CoinFetch.withdraw`), pay at once.
  The wait existed so that a fraud forfeit could reach earnings not yet paid out; with no forfeit and no bond there is
  nothing for it to protect.
- **What came in.** The constructor is `(usdc, unb, epochBlocks, pool, identity, domains, fetch, coinStakes,
  coinBounties)` (it was `(usdc, unb, epochBlocks, unbondEpochs, platform, pool, identity, stakes, domains, bounties)`),
  and a pool is now required (`ZeroAddress`). A claim calls `CoinBounties.onCountingLine`, `CoinFetch.onLine` and
  `CoinStakes.noteLine`, each with its whole gas or `LowGas` (`COUNT_GAS`, the route leg's, `NOTE_GAS`,
  `ROUTE_OVERHEAD`), each made from one internal function (`_countUse`, `_payRoute` with `sendRoute`, `_noteLine`); a
  route share whose call failed waits (`routeHeld`, `heldRoute`) for `sendHeld`, and the events `LegFailed` and
  `HeldSent` report both. `creditEntry` takes no route. `poolBuy(usdcMax)` takes one argument: the only
  swap left is the burn batch's. `BATCH_GAS` rose from 250,000 to 450,000: measured cold, a batch takes 401,656 through
  the v4 adapter and 327,547 through the stand-in pool, each with the transaction's 21,000, so 250,000 under-repaid the
  caller.
- **Size.** `LeanSettlement` was 24,367 bytes of runtime, 209 under EIP-170; it is 16,961, with 7,615 to spare.

## In Domains

- **The pledge.** A witness used to pledge its own counted stake on routes (`enlist(pledge, routes)`, `ownCounted`,
  `BadRoutes`, the `until` its stake lapsed at). It now pledges UNB locked in `Domains`: `lock(amount)`,
  `enlist(pledge)`, `requestUnlock(amount)` and, `UNLOCK_BLOCKS` later, `withdrawUnlocked()` (`pledgedOf`, `leaving`,
  `leavesAt`, and the events `Locked`, `UnlockRequested`, `Unlocked`). What backs a pledge is the owner's open
  decision, `open.witness-backing`; this is the brief's option (a).
- **The answer deposit** comes from the lock at `commit(id, commitment)`, with no transfer and no approval; it was
  pulled from the wallet with an approval, and `commit` took the routes.
- **The seed.** A draw was seeded by one block's hash. It is now the round's id mixed with the hashes of the 16 blocks
  from the seed block (`SEED_BLOCKS`), drawable from `seedBlock + 16`; any hash of the window gone expires the round.
  `prevrandao` is zero on Arc, so it is not used. The proposer of the window's last block can still pick among variants
  of its own block; closing that is an owner decision.
- **Eligibility** is fixed at the request. Each wallet's weight (its pledge, up to what it has locked and isn't taking
  back, while it is on the list) is kept per block (`weightAt`), and a draw seats a wallet by its weight at the
  request's block, so nothing it does after moves the draw. It used to be judged at the draw: the wallet's stake still
  on its routes, whether it had left or been marked by a fraud proof (`_eligible`), and whether it held and had allowed
  its answer deposit (`_canPost`); a wallet that changed its pledge after the request was passed over. Links and
  controllers are still read at the draw. `witnessOf` returns four values (`until` is gone).
- **Size.** 23,430 bytes, 1,146 under EIP-170.

## In Listings

- `creditEntry(entryId, contributor, domainHash)` names no route; `routeKeyOf`, `entryRoute` and `listEntry` are gone,
  so an entry is its content's alone (`entryIdOf`).
- A listing that names no site is refused (`NoSite`, `skills.none`).
- From the court: `signedFor`, `pinKey`, `pin`, `pinned`, `listedPrice` and `priceOf`, with the event `Pinned`.
  Listings pins a credited listing of a wallet with code itself.
- `showAndClaim` keeps its `terms` argument, one per listing shown, and no longer reads it: checks come from
  `CoinStakes.noteLine` on every counting line.

## The tests

Counts are test functions defined (an invariant counts as one; a six-decimal rerun doesn't count again). The fate of
every old test is in the port notes, `route-coin-build-notes/stage-b-port-*.md`.

| Suites | Before | After | Same name | Renamed | Added | Removed |
|---|---|---|---|---|---|---|
| `Settlement.t.sol`, `SettlementAttacks.t.sol`, `EntryLiveness.t.sol`, `DepositWithAuthorization.t.sol`, `test/regression/*` | 229 | 169 | 149 | 17 | 3 | 63 |
| `Listings.t.sol`, `ListingsInvariants.t.sol`, `Granted.t.sol` | 71 | 57 | 32 | 3, one split in two | 21 | 36 |
| `Invariants.t.sol` (run on 18 and 6 decimals) | 14 | 15 | 6 | 3 | 6 | 5 |
| `DomainWitnesses.t.sol`, `DomainsInvariants.t.sol`, `DomainPledge.t.sol` (new) | 12 | 42 | 10 | 2 | 30 | 0 |
| `V4UnbPool.t.sol` | 25 | 27 | 24 | 0 | 3 | 1 |
| `Pool.t.sol` | 9 | 10 | 9 | 0 | 1 | 0 |
| `DeployLean.t.sol`, with `test/coins/DeployCoins.t.sol` folded in | 19 | 17 | 12 | 0 | 5 | 7 |
| `Claims.t.sol`, `ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` (new) | 0 | 23 | 0 | 0 | 23 | 0 |
| 14 suites deleted with their contracts | 182 | 0 | 0 | 0 | 0 | 182 |

**Removed, by reason.**

- The Settlement suites' 63: `bond.none` 31 (withholding 16; the bond, unbonding and delegation 6; `leave` 7; hold
  records 2), route pools 11, `fraud.none` 9 (the court's checks, the juror rule, `forfeit`, takedowns), vesting 4, the
  server share 4 (`decide.one-part-to-stake`), skills 4 (`skills.none`).
- The Listings suites' 36: the court's convictions, marks and vote (`fraud.none`), route pools and stakers
  (`decide.one-part-to-stake`, `bond.none`), and skills (`skills.none`).
- The invariants' 5: a wallet that leaves, the route pools, stake within the bond, the route stakes holding no UNB
  (`bond.none`), and the serving share (`decide.one-part-to-stake`).
- `V4UnbPool.t.sol`'s 1: the withheld half staked through the pool (`bond.none`), replaced by a claim's route share
  buying the coin through the pool.
- `DeployLean.t.sol`'s 7: the leak verifier (`fraud.none`); the standalone coin script's 3, its input checks and
  live-chain flags, which went with it; and the graduation step's 3 (the hook's salt, and a transaction caught and
  refused after `CoinBounties`, where graduation came next), dropped with graduation.
- The coin suites (`test/coins/*`) are the coin builder's: it removes the graduation suites on its own branch, so their
  counts are in its report.
- The 14 deleted suites (182 tests): `bond.none` and `coin.stake` 62 (`Bond` 15, `RoutePool` 18, `EarlyWeight` 11,
  `StakeRecord` 5, `VoidRecord` 7, `Withholding` 6); the old bounties, `coin.bounty-*`, 97 (`Bounties` 49,
  `BountiesAttacks` 15, `Breaks` 33); `fraud.none` 23 (`Leak` 11, `LeakGroth16` 4, `CourtAttacks` 3, `SelfConviction` 3,
  `StakesAttacks` 2).

**Added.** In the Settlement suites, a Settlement naming no pool is refused, and so is a listing naming no site. In
Listings, the node's listing vectors (`ListingVectorsTest`, 13), the price parser against the old court's, pins and
smart accounts. The new invariants check the 65 / 30 / 5 split line by line, that the fetch holds exactly what it owes,
that every USDC of a run is accounted for, that a spent line never pays twice, that no claim pays past its voucher or
deposit, and that a payer and its key are one controller. In Domains, the lock and its unlock wait, weights fixed at
the request and the 16-hash seed (`DomainPledge.t.sol`, 18). The deployment suite catches an unplanned transaction at
the two new steps (after `Domains`, before Settlement), shows the open values have no default, and runs the whole set
end to end through the real Settlement. The new claims suites run claims through the real coin set and against a
hostile one. `V4UnbPool.t.sol` measures a cold burn batch for `BATCH_GAS` and runs Settlement on a v4 pool; it does so
only on a fork now, since its local suite went with graduation.

Two Settlement witness tests were renamed after the port, when answer deposits moved to the lock (`a7a23804f`):
`test_http_aWitnessAnswersFromItsPledgeAsItStoodAtTheRequest` and
`test_http_aWitnessAnswersFromItsLockWithoutAnApproval`.

## What a node or client must change

- **The artifacts.** The node embeds `LeanSettlement`, `Domains`, `RouteCoins`, `CoinStakes`, `CoinFetch`,
  `CoinBounties`, `UNB`, `USDC`, `UnbPool` and `V4UnbPool`; `RouteStakes`, `Bounties`, the leak verifiers and the
  graduation contracts are gone. `app/contracts/runtime.json` covers those less the test tokens, plus
  `Listings`, `FailureCap`, `FixedDNSSEC` and `RouteCoin`.
- **The ABIs.** Settlement's constructor and claim path (above); earnings are pulled from `CoinFetch.withdraw` and
  `CoinStakes.claim`; a held route share is sent on with `sendHeld`. `Domains`' witness calls
  (`lock`, `enlist(pledge)`, `commit(id, commitment)`, `requestUnlock`, `withdrawUnlocked`, `weightAt`, the four-value
  `witnessOf`), and a draw from `seedBlock + 16`. `Listings.creditEntry` and the moved court functions.
- **The deploy order.** `Domains` at n, `RouteCoins` n+1 (naming `CoinBounties` at n+4 and Settlement at n+5),
  `CoinStakes` n+2, `CoinFetch` n+3, `CoinBounties` n+4, `LeanSettlement` n+5. Every contract names the Settlement
  predicted at n+5, which checks that each names it back (`NotWired`). A fresh devnet deployer sends 8 transactions
  before the set.
- **The generated files.** After `forge build`, regenerate `unbrowse-node/app/contracts/*.json` with
  `python3 unbrowse-settlement/script/artifacts.py --build` and `unbrowse-node/app/contracts/runtime.json` with
  `python3 unbrowse-settlement/script/runtime-manifest.py --build`. Both `--build`s run `forge build` alone.
- **CI.** The settlement job in `.github/workflows/ci.yml` needs no v4 build step for this package once the coin
  builder's removal of graduation lands.
