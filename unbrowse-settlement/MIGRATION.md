# Migration: from the bond economy to route coins (stage B)

Stage B moved Settlement from the bond economy (an entry bond, route stakes and pools, a fraud court, five-way fees,
withholding and vesting) to the route-coin design of 10 November 2026: each line splits 65 / 30 / 5 and the route's
share flows into the entry's coin (`protocol/spec/04-fees.md`, `06-route-coins.md`). On 11 November 2026 the owner also
dropped graduation from the coin set and the HTTP witnesses from `Domains`, which now binds a domain by DNSSEC alone.
On 12 November 2026 the owner made every failed fetch free, and `FailureCap` went.
This file records what was removed and why, what changed shape, what happened to the tests, and what a node or client
must change. What the contracts do now is in [README.md](README.md).

## Where the earlier contracts are

- The last commit with the earlier contracts on the security line is the security branch head `7266b16c`.
- On this branch, `a41172163` is the last commit whose Settlement builds the old economy: it has the bond, the route
  stakes, the fraud court and the old bounties beside the new coin contracts. The stage B commits after it, from
  `bfa991375`, remove them. `git show a41172163:unbrowse-settlement/src/lean/RouteStakes.sol` reads any of them.
- The earlier record of how the lean contracts reached the bond economy, increment by increment, is this file at that
  commit: `git show a41172163:unbrowse-settlement/MIGRATION.md`.
- `725705647` is the last commit whose `Domains` has the HTTP witnesses:
  `git show 725705647:unbrowse-settlement/src/lean/Domains.sol`.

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
| `CoinGraduation`, `CoinInitGuardHook`, `lib/v4-core`, `lib/solmate`, Clank's migration maths, the `[profile.v4]` build | graduation of a sold-out curve into a locked Uniswap v4 pool, its init guard, and what only they needed | the owner's decision of 11 November 2026, below |
| `Domains`' HTTP witnesses | binding a domain without DNSSEC by drawn, staked witnesses | the owner's decision of 11 November 2026, below |
| `FailureCap` | the free-failure cap (R4.20 to R4.25): a failed line free while its payer's failures stayed within 25% of max(n, 20) over 30 epochs and 5% of counted value, charged as a passed line past it; `failures()`, `failFree`, `chargeableFailures`, `countsOf` | `decide.failed-fetch-always-free`, below |

**Graduation was dropped** (owner, 11 November 2026). A coin's curve no longer sells out into a Uniswap v4 pool: the
whole supply sits on the curve, nothing is held back, and the curve is the coin's market for good. Graduation was
inherited from the launcher design, and its reason went with the decisions that coins never expire and are never
refunded (`coin.no-expiry`). The model holds without it: every invariant and scenario passes, and the fix still
overtakes at its sixth fetch. Dropping it removed the largest contract of the coin set, its hook and its only Uniswap v4
dependency, and with them the package's second build profile; `route_coin.curve_share` is no longer read. The coin
set's audit findings that lived in graduation went with it ([`src/coins/README.md`](src/coins/README.md), audit round 2).

**Failed fetches are always free** (owner, 12 November 2026, `decide.failed-fetch-always-free`). A failed line costs its
payer nothing, whatever share of its lines fail. Settlement charges no failed line and keeps no count of failures:
`FailureCap` is deleted, Settlement's constructor makes only `Listings`, and `failures()` is gone. A failed line is spent, pays
nobody, emits no `Claimed`, and is still noted. The cost is accepted with no on-chain bound: a payer that signs
"failed" for every fetch keeps every body unpaid (`attack.fail-keep-body`). The cap's tests, which ran in several
inherited suites, were replaced by tests that a failed line is free in every case and by
`invariant_aFailedLineIsNeverCharged` (the old `invariant_freeFailuresAreNeverCharged`); the contract suite went from
836 passed to 783 passed, 0 failed, 2 skipped.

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
- **The same-party rule** (from the security branch, `5c4471c58`, R6.38). A line counts only when its payer is not of
  its contributor's party (`controllerOf`). A line the contributor's own party paid is still paid and split, but counts
  for nothing: no check, no latest-passed flag, no bounty use, no credit window. The security branch applied the rule to `RouteStakes`' paid use, which is gone; here it is one condition
  on Settlement's counting flag, which every coin call and `Listings.creditPaid` read.
- **The credit window's sum** (from the security branch, `cbe730413`, Argus M21). `Listings.creditPaid(entryId,
  amount)` replaces `creditPaid(entryId)`: Settlement passes each counting line's price, and the entry's `used` flag is
  set from its answer, so Settlement stops asking once the window is open.
- **`burnFromDomains`** is gone with the witnesses (below): only a witness round sent USDC to the burn buffer.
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
- **Size.** `LeanSettlement` was 24,367 bytes of runtime, 209 under EIP-170; README section 12 has its size now.

## In Domains: DNSSEC only (11 November 2026)

The owner removed the domain witnesses ("remove the witnesses, but bug reports are good"). A domain is bound only by a
DNSSEC proof. A domain without DNSSEC can't be bound: its site share accrues in escrow, and its owner enables DNSSEC to
claim it. What stage B had changed in the witnesses (their pledge of locked UNB, the 16-hash seed, eligibility fixed at
the request, answer deposits from the lock) went with them, and so did the open questions they raised: what backs a
pledge (`open.witness-backing`), the seed's last proposer, and seats won by splitting a pledge across unlinked wallets
(M20). What a later binding counted for HTTP (its seasoning and re-check windows, the backlog it was never paid) went
too; `escrow.wait` is now only the epochs from the proof that named the wallet to the escrow's release and to direct
payment.

The security branch removed the same machinery on its side (`d2ce77f54`), and this branch merged it at `0f9869375`:
`src/lean/Domains.sol` is now the security branch's file, byte for byte. The list below, written for our own removal
before theirs landed, matches it.

**Kept, with the same interface.** The constant `HOSTS_MAX`; the immutables `settlement`, `dnssec`, `escrowWait` and
`epochBlocks`; `epoch`, `claimEscrow`, `releaseEscrow`, `payee`, `siteOf`, `setSitePolicy` and `policyOf`; the events
`DomainProven`, `EscrowClaimed` and `SitePolicySet`; the errors `DomainUnproven`, `TooEarly`, `ZeroAmount`,
`ZeroAddress`, `StaleProof`, `NotTheOwner` and `BadHost`. `siteOf`'s inception is the proof's always (it was zero for
an HTTP binding). `setSitePolicy` lets the proven wallet set an execute price and hosts from its proof on, as it always
did for a DNSSEC wallet. In Settlement, `controllerOf`, `payEscrow` and the escrow fallback for a site the transfer
can't reach are unchanged.

**Removed from `Domains`.**

| Kind | Removed |
|---|---|
| Functions and getters | `lock`, `requestUnlock`, `withdrawUnlocked`, `enlist`, `unenlist`, `weightAt`, `witnessOf`, `ticketCount`, `tickets`, `weight`, `locked`, `pledgedOf`, `leaving`, `leavesAt`, `UNLOCK_BLOCKS`, `rounds`, `openOf`, `requestDomain`, `recheck`, `draw`, `commitment`, `commit`, `reveal`, `settle`, `release`, `depositsOf`, `roundOf`, `bindingOf`, `answerDeposit`, `deposit`, `witnessFee`, `minorityLossBps` |
| Constants | `WITNESSES`, `MAJORITY`, `SEASONING`, `STAKE_BPS`, `RECHECK`, `REPORTER_BPS`, `SEED_DELAY`, `SEED_BLOCKS`, `MAX_PROBES`, `MAX_DRAW_PROBES`, and the private `BPS`, `HISTORY`, `HISTORY_BLOCKS` and `BURN` |
| Events | `Enlisted`, `Unenlisted`, `Locked`, `UnlockRequested`, `Unlocked`, `Requested`, `Drawn`, `Committed`, `Revealed`, `Settled`, `DomainBound`, `Unbound`, `Slashed` |
| Errors | `WrongSettlement` (already unused), `Proven`, `Pending`, `InWindow`, `AlreadyBound`, `NotBound`, `Closed`, `NotDrawn`, `NotAWitness`, `Answered`, `BadReveal`, `NotEligible`, `NotSeasoned`, `FeesOverDeposit`, `BadShare` |
| Types | `State`, `Outcome`, `Witness`, `Ticket`, `Round` |
| Storage | `_rounds`, `rounds`, `openOf`, `tickets`, `weight`, `_witnesses`, `locked`, `pledgedOf`, `leaving`, `leavesAt`, `_weights`, and `Site`'s `http`, `round` and `backlog` fields |
| Constructor parameters | `deposit_`, `witnessFee_`, `minorityLossBps_`: the constructor is `(settlement, anchors, escrowWait, epochBlocks)` |
| Imports | `IERC20`, `SafeERC20`, `IBurnable` (it holds no tokens) |

**Removed from `LeanSettlement`.** `burnFromDomains(amount)`, which only a witness round called.

**Removed from the deployment.** `DeployLean` reads no `DOMAIN_DEPOSIT`, `DOMAIN_WITNESS_FEE` or
`DOMAIN_MINORITY_LOSS_BPS`; `script/gas/settlement-gas.sh` sets none.

## In Listings

- `creditEntry(entryId, contributor, domainHash)` names no route; `routeKeyOf`, `entryRoute` and `listEntry` are gone,
  so an entry is its content's alone (`entryIdOf`).
- `creditPaid(entryId, amount) returns (bool)` (from the security branch, `cbe730413`): counting lines add their price to
  `paidUse`, and the content's window opens once that reaches `CREDIT_OPEN_USDC`, 5 whole USDC, a sum the copier
  doesn't set (Argus M21). Under 65 / 30 / 5 a copier paying itself through a wallet the chain can't link still opens it
  for about 1.75 USDC, or about 0.25 USDC if it also holds the site's wallet: README section 14.
- A listing that names no site is refused (`NoSite`, `skills.none`).
- From the court: `signedFor`, `pinKey`, `pin`, `pinned`, `listedPrice` and `priceOf`, with the event `Pinned`.
  Listings pins a credited listing of a wallet with code itself.
- `showAndClaim` keeps its `terms` argument, one per listing shown, and no longer reads it: checks come from
  `CoinStakes.noteLine` on every counting line.

## The tests

Counts are test functions defined (an invariant counts as one; a six-decimal rerun doesn't count again). The fate of
every old test is in the port notes, `route-coin-build-notes/stage-b-port-*.md`. The first table is the stage B port
(`64fb6d1dd`); the changes after it, through the merges and the witness removal, follow it.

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
- The coin suites (`test/coins/*`) came with the coin merge, their graduation suites already removed; README section
  12 has their counts.
- The 14 deleted suites (182 tests): `bond.none` and `coin.stake` 62 (`Bond` 15, `RoutePool` 18, `EarlyWeight` 11,
  `StakeRecord` 5, `VoidRecord` 7, `Withholding` 6); the old bounties, `coin.bounty-*`, 97 (`Bounties` 49,
  `BountiesAttacks` 15, `Breaks` 33); `fraud.none` 23 (`Leak` 11, `LeakGroth16` 4, `CourtAttacks` 3, `SelfConviction` 3,
  `StakesAttacks` 2).

**Added.** In the Settlement suites, a Settlement naming no pool is refused, and so is a listing naming no site. In
Listings, the node's listing vectors (`ListingVectorsTest`, 13), the price parser against the old court's, pins and
smart accounts. The new invariants check the 65 / 30 / 5 split line by line, that the fetch holds exactly what it owes,
that every USDC of a run is accounted for, that a spent line never pays twice, that no claim pays past its voucher or
deposit, and that a payer and its key are one controller. In Domains, the lock and its unlock wait, weights fixed at
the request and the 16-hash seed (`DomainPledge.t.sol`, 18, deleted since with the witnesses). The deployment suite
catches an unplanned transaction at the two new steps (after `Domains`, before Settlement), showed the open values had
no default (deleted since with the values), and runs the whole set end to end through the real Settlement. The new claims suites run claims through the real coin set and against a
hostile one. `V4UnbPool.t.sol` measures a cold burn batch for `BATCH_GAS` and runs Settlement on a v4 pool; it does so
only on a fork now, since its local suite went with graduation.

**After the port.**

| Suite | At the port | Now | What changed |
|---|---|---|---|
| `Settlement.t.sol` | 156 | 118 | the witness removal: 42 removed (the HTTP witnesses, spec §87's minority loss, `test_openValuesAreNamedAtDeployment`, and the 2026-11-02 audit's `test_aDnssecProofSignedBeforeTheBindingIsStale` and `test_enlistCyclingReusesTheTickets`); 3 renamed as the security branch names them (`test_http_aDnssecOwnerSetsAnExecutePriceAndHostsAtOnce` to `test_domains_aDnssecOwnerSetsAnExecutePriceAndHostsAtOnce`, `test_http_aPolicyListsOnlyExactLowercaseHosts` to `test_domains_aPolicyListsOnlyExactLowercaseHosts`, `test_http_onlyDomainsPaysEscrow` to `test_domains_onlyDomainsPaysEscrow`); 4 added (the security branch's `test_escrow_aDomainWithoutDnssecCannotBeProvenAndItsShareWaits`, and `test_policy_onlyTheProvenWalletSetsIt`, `test_policy_aProofNamingAnotherWalletClearsThePolicy`, `test_domains_needASettlementAndAClock`) |
| `DomainWitnesses.t.sol`, `DomainPledge.t.sol` | 17, 18 | 0 | deleted with the witnesses |
| `DomainsInvariants.t.sol` | 7 | 4 | rewritten for DNSSEC only, with the security branch's invariant names: `invariant_settlementUsdcEqualsItsLiabilities` and `invariant_escrowIsWhatAccruedLessWhatWasReleased` kept, `invariant_aReleasePaysAllAndDomainsHoldsNothing` (theirs, here also checking a release never comes early) and `invariant_aDomainWithoutDnssecOnlyAccrues` added, the five witness invariants removed. Their file builds on `RouteStakes` and their Settlement's constructor, so ours keeps their handler on the coin stack |
| `Controllers.t.sol` (new) | 0 | 2 | the security branch's `controllerOf` tests (`d2ce77f54`), moved from the old bounties harness to the claim harness: reciprocal and chained keys have one controller, and FailureCap counted parties by it (that test went with `FailureCap`, 12 November 2026) |
| `DeployLean.t.sol` | 17 | 17 | the coin merge added `test_inputs_that_cannot_carry_the_set_are_refused` (a pool without its mean); the witness removal took `test_the_open_values_have_no_default` with the values |
| `Listings.t.sol` | 51 | 52 | `test_aCopiersOwnFeeFloorNeverStartsItsCreditClock`, from the security branch (`cbe730413`) |
| `SelfPaidUse.t.sol` (new) | 0 | 3 | the same-party rule on the real claim path: a line the contributor's own party pays is paid but counts for nothing; another identity's line counts |

The security branch's `SelfPaidUse.t.sol`, `BountiesAttacks.t.sol`, `RoutePool.t.sol`, `SelfConviction.t.sol` and
`VoidRecord.t.sol` tested contracts stage B deleted (`RouteStakes`, `RoutePool`, the old bounties), so the merge kept
them deleted; the same-party rule they carried is tested by the new `SelfPaidUse.t.sol`.

## What a node or client must change

- **The artifacts.** The node embeds `LeanSettlement`, `Domains`, `RouteCoins`, `CoinStakes`, `CoinFetch`,
  `CoinBounties`, `UNB`, `USDC`, `UnbPool` and `V4UnbPool`; `RouteStakes`, `Bounties`, the leak verifiers and the
  graduation contracts (`CoinGraduation`, `CoinInitGuardHook`) are gone, so their artifacts are deleted.
  `app/contracts/runtime.json` covers those less the test tokens, plus `Listings`, `FixedDNSSEC` and `RouteCoin`.
- **The ABIs.** Settlement's constructor and claim path (above); earnings are pulled from `CoinFetch.withdraw` and
  `CoinStakes.claim`; a held route share is sent on with `sendHeld`. `Listings.creditEntry`, `creditPaid(entryId,
  amount)`, `paidUse` and the moved court functions. `Domains` keeps only the DNSSEC proof, the escrow's release, the
  payee and the site policy (the list above).
- **The domain witnesses.** The node's witness duty and its `domain_prove_http`, `domain_recheck`, `witness_lock` and
  `witness_unlock` commands call functions that no longer exist, and go. A site without DNSSEC is told to sign its zone
  to claim; until then its share accrues in escrow.
- **The deploy.** `Domains`' constructor is `(settlement, anchors, escrowWait, epochBlocks)`: `chain deploy` passes no
  deposit, witness fee or minority loss, and its flags for them go. The deployment record carries no graduation, hook or
  v4 manager address for the coins.
- **The deploy order.** `Domains` at n, `RouteCoins` n+1 (naming `CoinBounties` at n+4 and Settlement at n+5),
  `CoinStakes` n+2, `CoinFetch` n+3, `CoinBounties` n+4, `LeanSettlement` n+5. Every contract names the Settlement
  predicted at n+5, which checks that each names it back (`NotWired`). A fresh devnet deployer sends 8 transactions
  before the set.
- **The generated files.** After `forge build`, regenerate `unbrowse-node/app/contracts/*.json` with
  `python3 unbrowse-settlement/script/artifacts.py --build` and `unbrowse-node/app/contracts/runtime.json` with
  `python3 unbrowse-settlement/script/runtime-manifest.py --build`. Both `--build`s run `forge build` alone.
- **CI.** The settlement job in `.github/workflows/ci.yml` builds with `forge build` alone: there is no second profile.
