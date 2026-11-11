# Unbrowse Settlement

The contracts that settle paid route calls in USDC. A payer deposits USDC and grants agent keys. A key signs running
vouchers off chain over the receipt lines of the calls it pays for, and whoever holds a passed line claims it on chain
with the voucher and a Merkle proof, paid from the payer's deposit at once. Each claimed line splits 65 / 30 / 5: the
route's share flows into the entry's route coin, the site's share goes to its domain's escrow (or to the wallet that
domain has proven), and the burn's share joins a buffer that buys UNB and burns it, at most once an epoch. Domains are
proven by DNSSEC or by drawn HTTP witnesses. Each entry's route coin is a fixed-supply ERC-20 on a bonding curve against
UNB, staked by its holders, bought for payers by their own claimed lines, offered as bounties, and graduated into a
Uniswap v4 pool when its curve sells out.

No contract of the set (Settlement with its `Listings` and `FailureCap`, `Domains` with its DNSSEC verifier, the pool
adapters and the coin contracts) has an owner, an admin, a pause or an upgrade path. Every address and number is fixed
at construction (R10.3, R1.10), and the wiring is checked there too: each contract deployed after another checks that
it is named back. Changing any of it is a new deployment that peers move to by choice. The only owners in this package
are the two test tokens', whose one power is their faucet; they are deployed only where a network has no token of its
own.

This file is the reference for the whole set: what each contract holds, every external function and who may call it,
its events, its constructor and its bounds; how a claim runs; how the set is deployed; what the test suites prove; and
how to build, test and measure gas. The route-coin contracts have their own full reference, with the function tables,
the audit tables and where they depart from the spec, in [`src/coins/README.md`](src/coins/README.md); section 9 here
summarises them. [MIGRATION.md](MIGRATION.md) records what stage B removed (the bond, route stakes, the fraud court and
the old bounties) and what a node must change.

Where the money goes from a node's side is in [docs/MONEY.md](../docs/MONEY.md); how a network is deployed is in
[docs/OPERATIONS.md](../docs/OPERATIONS.md); how the contracts fit the whole system is in
[docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md). Rules are cited by their identifiers in the protocol spec
(`protocol/spec/`, `protocol/params.toml`).

- [1. The contracts](#1-the-contracts)
- [2. LeanSettlement](#2-leansettlement)
- [3. The claim, step by step](#3-the-claim-step-by-step)
- [4. Listings and ListingTerms](#4-listings-and-listingterms)
- [5. FailureCap](#5-failurecap)
- [6. Domains and FixedDNSSEC](#6-domains-and-fixeddnssec)
- [7. The UNB/USDC pool: IUnbPool, UnbPool, V4UnbPool, Twap](#7-the-unbusdc-pool-iunbpool-unbpool-v4unbpool-twap)
- [8. UNB and USDC](#8-unb-and-usdc)
- [9. The route-coin contracts](#9-the-route-coin-contracts)
- [10. Deployment](#10-deployment)
- [11. Invariants](#11-invariants)
- [12. Building, testing and measuring gas](#12-building-testing-and-measuring-gas)
- [13. How the node carries the contracts](#13-how-the-node-carries-the-contracts)
- [14. Not built, and open decisions](#14-not-built-and-open-decisions)
- [Licence](#licence)

---

## 1. The contracts

| Contract | File | What it is | Deployed by |
|---|---|---|---|
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, agent keys and vouchers, claims and the 65 / 30 / 5 split, entries and listing roots, each domain's escrow, the burn buffer and its batch, route shares held after a failed coin call | the deployer, last of the set (nonce n+6) |
| `Listings` | [`src/lean/Listings.sol`](src/lean/Listings.sol), with the library [`src/lean/ListingTerms.sol`](src/lean/ListingTerms.sol) | signed listings shown at first claim: checks each against its contributor's identity and its place in a posted root, and credits its content to the earliest shown ([docs/LISTINGS.md](../docs/LISTINGS.md)); the only way an entry is listed | `LeanSettlement`'s constructor |
| `FailureCap` | [`src/lean/FailureCap.sol`](src/lean/FailureCap.sol) | the free-failure cap (R4.20 to R4.25) | `LeanSettlement`'s constructor |
| `Domains` | [`src/lean/Domains.sol`](src/lean/Domains.sol) | DNSSEC proofs (R4.14), HTTP witnesses (R4.15), the escrow's one release, site policy (R4.17) | the deployer, first of the set (nonce n), naming Settlement |
| `FixedDNSSEC` | [`src/lean/dnssec/FixedDNSSEC.sol`](src/lean/dnssec/FixedDNSSEC.sol) | ENS's DNSSEC oracle with its algorithms fixed and no owner; reads the wallet a proven record names | `Domains`' constructor; its own constructor makes ENS's two algorithm contracts and its digest contract |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the eight calls made of a UNB/USDC pool | an interface |
| `UnbPool` | [`src/lean/Pool.sol`](src/lean/Pool.sol) | a stand-in constant-product UNB/USDC pool with a 4% fee | `DeployLean` on a devnet; the node unless the network names a pool |
| `V4UnbPool` | [`src/lean/V4UnbPool.sol`](src/lean/V4UnbPool.sol) | `IUnbPool` over a UNB/USDC pool in a Uniswap v4 PoolManager | the node, over the v4 pool the network file names |
| `Twap` | [`src/lean/Twap.sol`](src/lean/Twap.sol) | a library: the price averaged over a window of blocks | inlined into `UnbPool` and `V4UnbPool` |
| `UNB` | [`src/lean/UNB.sol`](src/lean/UNB.sol) | a test UNB with an owner-only faucet | `DeployLean`; the node unless the network names a UNB |
| `USDC` | [`src/lean/USDC.sol`](src/lean/USDC.sol) | a devnet USDC with an owner-only faucet, its decimals set at deploy, and EIP-3009 `receiveWithAuthorization` | `DeployLean`; the node unless the network names a USDC |
| `RouteCoins` | [`src/coins/RouteCoins.sol`](src/coins/RouteCoins.sol) | the factory, every coin's curve, and the door to a graduated coin's pool | the deployer (nonce n+1) |
| `RouteCoin` | [`src/coins/RouteCoin.sol`](src/coins/RouteCoin.sol) | one entry's coin: OpenZeppelin `ERC20`, cloned per entry | the implementation by `RouteCoins`' constructor; each coin as a clone by `launch` |
| `CoinStakes` | [`src/coins/CoinStakes.sol`](src/coins/CoinStakes.sol) | staked coins in lots, checks, the latest-passed flag, and what stake is paid | the deployer (nonce n+2) |
| `CoinFetch` | [`src/coins/CoinFetch.sol`](src/coins/CoinFetch.sol) | what a claimed line's route share does: pays earlier stake, then buys the coin for the payer | the deployer (nonce n+3) |
| `CoinBounties` | [`src/coins/CoinBounties.sol`](src/coins/CoinBounties.sol) | bounties as limit orders, released by the poster's confirmation or by use | the deployer (nonce n+4) |
| `CoinGraduation` | [`src/coins/CoinGraduation.sol`](src/coins/CoinGraduation.sol) | a sold-out curve's full-range v4 pool, locked for good; trades and fees in it | the deployer (nonce n+5) |
| `CoinInitGuardHook` | [`src/coins/CoinInitGuardHook.sol`](src/coins/CoinInitGuardHook.sol) | the v4 hook that lets only graduation open a coin's pool | `CoinGraduation`'s constructor, at a mined CREATE2 salt |
| `CoinMath` | [`src/coins/CoinMath.sol`](src/coins/CoinMath.sol) | a library: the curve's arithmetic, Clank's quotes fed the deployment's numbers | inlined into `RouteCoins` and `CoinBounties` |
| `ICoins` | [`src/coins/ICoins.sol`](src/coins/ICoins.sol) | the coin interfaces, and `ICoinSettlement`, the Settlement views the coin contracts read | interfaces |

The deployer is `script/DeployLean.s.sol` on a local devnet and `unbrowse-node chain deploy` on a network (section 10).
v4-core's `PoolManager` is not part of the set: a network uses the PoolManager its chain already runs, and a devnet
deploys one from `lib/v4-core`, built alone (`FOUNDRY_PROFILE=v4`) because it is BUSL-1.1 and only for tests and
private devnets.

```mermaid
flowchart LR
    payer["Payer and its agent keys"] -->|"deposit, authorizeAgent, requestWithdraw"| S["LeanSettlement"]
    node["Any submitter"] -->|"claimBatch, burnBatch, sendHeld"| S
    node -->|"showAndClaim, show, correctCredit"| L["Listings<br/>(made by Settlement)"]
    L -->|"creditEntry, claimBatch"| S
    S -->|"count"| F["FailureCap<br/>(made by Settlement)"]
    S -->|"payee (view)"| D["Domains"]
    D -->|"payEscrow, burnFromDomains"| S
    D -->|"walletOf"| X["FixedDNSSEC<br/>(made by Domains)"]
    S -->|"1. onCountingLine"| B["CoinBounties"]
    S -->|"2. USDC, then onLine"| FE["CoinFetch"]
    S -->|"3. noteLine"| ST["CoinStakes"]
    FE -->|"payHolders, stakeFor"| ST
    FE -->|"USDC for UNB"| P["UNB/USDC pool<br/>(IUnbPool)"]
    FE -->|"buy"| RC["RouteCoins"]
    S -->|"burnBatch: USDC for UNB"| P
    RC -->|"seed"| G["CoinGraduation"]
    G -->|"addPoolFees"| ST
```

---

## 2. LeanSettlement

One contract for deposits, keys, claims and the split. There are no epochs to post and no roots of payouts: each line
is claimed with its own proof and paid at once. An epoch is 24 hours of the chain's blocks, counted in blocks, never
timestamps (R1.28); it is a clock only.

**What it holds.** USDC only, and exactly what it owes (`invariant_settlementUsdcEqualsItsLiabilities`): every payer's
deposit (pending withdrawals included), each domain's escrow, the burn buffer, and route shares whose call into
`CoinFetch` failed (`heldRoute`). It holds no UNB at rest: a burn batch destroys every unit it buys in the same call
(`invariant_settlementHoldsNoUnb`).

### Constructor and immutables

`constructor(usdc, unb, epochBlocks, pool, identity, domains, fetch, coinStakes, coinBounties)`. The EIP-712 domain is
`{name: "Unbrowse Settlement", version: "1"}`.

| Argument | Immutable | Bound or check at construction |
|---|---|---|
| `usdc` | `usdc` | not zero (`ZeroAddress`); at most 18 decimals (`BadParam`) |
| `unb` | `unb` | not zero (`ZeroAddress`) |
| `epochBlocks` | `epochBlocks` | not zero (`ZeroAmount`); equal to `Domains.epochBlocks` (`NotWired`) |
| `pool` | `pool` | not zero (`ZeroAddress`); trades this USDC against this UNB (`WrongPool`) |
| `identity` | (`Listings.identity`) | any address: the chain's ERC-8004 IdentityRegistry, or zero on a chain with none |
| `domains` | `domains`, and `dnssec` read from it | `Domains.settlement()` is this contract (`NotWired`) |
| `fetch` | `fetch` | its `SETTLEMENT` is this contract, its `USDC` this USDC, its `POOL` this pool, its `STAKES` these stakes (`NotWired`) |
| `coinStakes` | `coinStakes` | its `SETTLEMENT` is this contract, its `FETCH` this fetch, its `BOUNTIES` these bounties; its `COINS` (the `RouteCoins`) names this contract and this UNB (`NotWired`) |
| `coinBounties` | `coinBounties` | its `SETTLEMENT` is this contract and its `POOL` this pool (`NotWired`) |
| (made here) | `listings` | `new Listings(this, identity)` |
| (made here) | `failures` | `new FailureCap(this)` |
| (derived) | the route leg's gas (private) | `fetch.FETCH_GAS() + FETCH_GAS / 16 + ROUTE_OVERHEAD`: 2,093,750 at the deployed `FETCH_GAS` of 1,500,000 |
| (derived) | the gas unit (private) | `10^(18 − usdc.decimals())`: what turns gas counted in 18 decimals into USDC's own units |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in epochs `e` and `e + 1` |
| split (private) | 65 / 30, and the remainder | `⌊0.65·p⌋` to the route (`fees.contributor`), `⌊0.30·p⌋` to the site (`fees.website`), the rest to the burn (`fees.burn`); `fees.server` and `fees.platform` are zero (R4.1, `decide.one-part-to-stake`) |
| `COUNT_GAS` | 300,000 | the gas `CoinBounties.onCountingLine` gets for one entry and payer |
| `NOTE_GAS` | 500,000 | the gas `CoinStakes.noteLine` gets for one line |
| `ROUTE_OVERHEAD` | 500,000 | what the route leg gets beyond the fetch's own buy allowance |
| `BATCH_GAS` (private) | 450,000 | the gas a `burnBatch` caller is repaid for, whatever it used |
| `BATCH_MARGIN_BPS` (private) | 1,000 (10%) | the margin over that gas (`fees.batch_margin`, R4.6) |
| `BURN_BATCH_BPS` (private) | 50 (0.5%) | the most of the pool's USDC reserve one batch swaps (`fees.burn_batch_max_share`) |
| `MAX_IMPACT_BPS` (private) | 100 (1%) | the most a swap's own size may cost it against a sliver of it on the same reserves |
| `IMPACT_PROBE` (private) | 100 | the sliver is the swap divided by this, and at least one unit |
| `BURN` (private) | `0x…dEaD` | where bought UNB goes when the token can't burn it |
| `VOUCHER_TYPEHASH` | `Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)` | what an agent key signs |

`BATCH_GAS` is a little over what one batch takes with every account cold, the transaction's own 21,000 included:
401,656 through the v4 adapter (`V4UnbPool.t.sol: test_aBurnBatchsGasThroughThePool`) and 327,547 through the stand-in
pool (`Settlement.t.sol: test_burnBatchRepaysItsCallerGasPlusTheMargin`, which asserts it stays under 450,000). The
earlier 250,000 was measured on a warm pool and under-repaid the caller of a batch sent as its own transaction.

### State

| State | What it holds |
|---|---|
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never granted), `expiry` (a block number, zero for none), `revoked`, `revokedAt` (the revoking epoch + 1), `used` (the key has signed a voucher of the payer's that was claimed) |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-grant lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `_up`, `_below` | the controller sets: a union-find over every claimed (payer, key) pair, joined by size |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)`, so two payers' identical lines never collide |
| `_entries[entryId]` | `contributor`, `live`, `used` (a counting line from another payer was claimed), `domainHash` |
| `feeOf[contributor]` | the contributor's fee, one price for every entry it contributes |
| `escrow[domainHash]` | each domain's escrow in USDC |
| `_rootBlock[root]` | the block a listing root was first posted in |
| `burnBuffer`, `nextBurnEpoch` | burn shares waiting for a batch; the first epoch the next batch may run in |
| `routeHeld[keccak256(entryId, payer)]`, `heldRoute` | route shares whose call failed, per entry and payer, and in all |

### External functions

"Anyone" means any address may send it; it acts on the sender's own record unless the row says otherwise.

**Deposits**

| Function | Who may call | What it does |
|---|---|---|
| `deposit(amount)` | anyone | pulls `amount` USDC from the sender into its own deposit (approve first) |
| `depositWithAuthorization(from, to, amount, validBefore, salt, sig)` | anyone | pulls `amount` from `from` under an EIP-3009 `receiveWithAuthorization` that `from` signed with Settlement as payee (Arc's USDC has it), with no approval first, and credits `to`. The authorisation's nonce is `keccak256(abi.encode(to, salt))`, so the account credited is part of what `from` signed; USDC refuses a nonce used twice |
| `requestWithdraw(amount)` | the payer | marks `amount` of its spendable deposit to leave (`InsufficientSpendable`); adds to anything pending and restarts the wait at `epoch() + 2` |
| `withdraw()` | the payer | pays what is pending once the wait is over (`TooEarly`, `NothingPending`); if claims drew the balance below it, only what is left |
| `account(payer)` | view | `balance`, `pending`, `availableAt` |
| `spendable(payer)` | view | the deposit net of pending withdrawals |

**Agent keys**

| Function | Who may call | What it does |
|---|---|---|
| `authorizeAgent(agent, capPerEpoch, expiry)` | the payer | grants or re-grants a key, clearing a revocation (`ZeroAddress`, `BadCap` for a zero cap). A higher cap or later expiry applies at once; a lower one only to later epochs' vouchers, because each still-claimable epoch keeps its more generous terms. A key that signed under a grant still standing stays the payer's party |
| `revokeAgent(agent)` | the payer | refuses the key's vouchers from the next epoch on; this epoch's stay claimable (`NotAuthorized` for a key never granted, `AgentRevokedKey` twice) |
| `termsFor(payer, agent, epoch)` | view | the cap and expiry a voucher for that epoch is judged by |
| `agentOf(payer, agent)` | view | cap, expiry, revoked, and what was claimed under this epoch's vouchers |
| `linked(payer, agent)` | view | whether the key is the payer's party now (R1.3): it has signed a claimed voucher of the payer's and is neither revoked nor expired. A grant alone links nobody |
| `controllerOf(who)` | view | the root of the set of wallets joined to `who` by claimed (payer, key) pairs; `who` itself when it never signed for another or had a key sign for it. Revocation and expiry never undo a join |
| `revokedAt(payer, agent)` | view | the first refused voucher epoch, stored as the revoking epoch + 1; zero if never revoked |
| `claimedOf(payer, agent, epoch)` | view | the total claimed under one voucher stream |

**Entries, fees and listing roots**

| Function | Who may call | What it does |
|---|---|---|
| `setFee(fee)` | anyone | sets the sender's fee in USDC for every entry it contributes: the published price clients charge at. Vouchers carry their own amounts; a line counts only if it pays at least the fee read when it is claimed (R4.33) |
| `delistEntry(entryId)` | the entry's contributor | takes the entry out of the live set (`NotContributor`, `EntryNotLive`). Lines already signed stay claimable |
| `relistEntry(entryId)` | the entry's contributor | puts its delisted entry back in the live set (R2.16); reverts `EntryNotLive` when the entry is already live |
| `creditEntry(entryId, contributor, domainHash)` | `Listings` only | credits an entry to the contributor of the earliest listing shown for its content, for the site that listing names. A new contributor takes it live; the contributor already holding it keeps it as it was, live or delisted |
| `postRoot(root)` | anyone | records the block a listing root was first posted in (R2.17); posting it again keeps the first block (`ZeroRoot` for zero). No bond and no fee |
| `entry(entryId)` | view | contributor, domain hash, the contributor's fee, live. The coin contracts read this (`ICoinSettlement.entry`) |
| `rootBlock(root)` | view | the first block, or zero |
| `feeOf(contributor)`, `escrow(domainHash)`, `spentLine(key)` | view | the public mappings above |

There is no `listEntry`: an entry is listed only by the claim or `show` that first shows its signed listing (R2.15,
R2.18), so a wallet lists with no transaction of its own.

**Claims**

| Function | Who may call | What it does |
|---|---|---|
| `claimBatch(vs, agentSigs, lines, proofs)` | anyone | the one claim: one line or many, all or nothing. A voucher repeated on consecutive items is checked once. Pays whom the lines name, never the sender (section 3) |
| `voucherDigest(voucher)` | view | the EIP-712 digest an agent key signs |
| `lineLeaf(line)` | pure | a line's Merkle leaf: OpenZeppelin's double hash of `abi.encode(index, entryId, amount, passed, keccak256(abi.encodePacked(holders)), bounty)` |
| `sendHeld(entryId, payer)` | anyone | sends on the route shares of `entryId` and `payer` that waited because their call failed (`ZeroAmount` when none). It reverts whole, and they go on waiting, if the call still fails |
| `sendRoute(entryId, payer, amount)` | this contract only | transfers `amount` to `fetch` and calls `fetch.onLine`, as one unit that fails whole |
| `routeHeld(key)`, `heldRoute()` | view | held route shares, per `keccak256(abi.encode(entryId, payer))` and in all |

A voucher is `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptsRoot }` (R3.13): `cumulative`
totals every line's amount, failed ones included, and `lines` and `passedLines` count every line so far and the passed
ones. A line is `Line { index, entryId, amount, passed, holders, bounty }`. `holders` names the nodes that served the
use; the first is the line's server, which `CoinStakes.noteLine` compares with the payer (`coin.check`). `bounty` is
carried in the leaf as the node writes it and read by nothing: bounties release by confirmation and by use
(`CoinBounties`), never by a named line.

**Domains' calls**

| Function | Who may call | What it does |
|---|---|---|
| `payEscrow(domainHash, to, amount)` | `Domains` only | pays `amount` of a domain's escrow to `to`: the one way escrow leaves (`Domains.releaseEscrow`, R4.14, R4.15) |
| `burnFromDomains(amount)` | `Domains` only | adds `amount` USDC, which `Domains` has just sent, to the burn buffer: what is left of a failed or expired HTTP request's deposit (R4.15) |

**The burn (R4.6)**

| Function | Who may call | What it does |
|---|---|---|
| `burnBatch()` | anyone, once an epoch | swaps the buffer for UNB through the pool and destroys it; repays the caller from the buffer (below) |
| `poolBuy(usdcMax)` | this contract only | the one swap, made through an external self-call so that any failure unwinds whole |
| `burnBuffer()`, `nextBurnEpoch()` | view | |
| `epoch()` | view | `block.number / epochBlocks` |

The other public getters are the immutables (`usdc`, `unb`, `epochBlocks`, `pool`, `dnssec`, `domains`, `listings`,
`failures`, `fetch`, `coinStakes`, `coinBounties`), the constants above, and OpenZeppelin's `eip712Domain()`
(EIP-5267). No function lets one address move another's balance, and none is callable by one named party except the
wiring above (`Listings`, `Domains`, the contract itself).

### The burn batch

1. It is refused (`TooEarly`) before `nextBurnEpoch`, so at most one batch runs an epoch; `nextBurnEpoch` becomes this
   epoch + 1.
2. The caller's repayment is `BATCH_GAS` at `block.basefee`, plus 10%, counted in the native unit's 18 decimals and
   divided into USDC's own units. It is fixed, so a caller can't raise it by spending more gas, and the base fee is a
   price no caller sets (R1.7). On Arc the gas is USDC, so no price feed enters it. A buffer no bigger than the
   repayment is refused (`ZeroAmount`) and waits.
3. It swaps the rest through `poolBuy`: at most 0.5% of the pool's `steadyReserveUsdc()`, at no less than
   `steadyQuoteUnbOut` as the swap's minimum, after comparing that quote with a sliver's quote on the same reserves
   (`Refused(PriceImpact)` past 1%). It approves the pool for exactly what it sells, sets the allowance back to zero,
   and checks that exactly that much USDC left and at least the quoted UNB came back (`Refused(PoolFailed)`). A quote of
   nothing is `Refused(NoLiquidity)`; a pool that reverts reverts with its own reason. No price feed is read (R10.17).
4. It burns the UNB (`IBurnable.burn`, or a transfer to `0x…dEaD` when the token has no `burn`), pays the caller, and
   emits `BurnBatched`. A batch that can't swap reverts whole: the buffer waits, the caller is paid nothing, and the
   epoch's batch is still to run.

A gas estimate made at a base fee of zero skips the repayment's transfer and comes in about 25,000 short: send a batch
with a limit of at least `BATCH_GAS`.

### Events

| Event | When |
|---|---|
| `Deposited(payer, amount)` | `deposit`, and `depositWithAuthorization` (for `to`) |
| `WithdrawRequested(payer, amount, availableAt)`, `Withdrawn(payer, amount)` | `requestWithdraw`, `withdraw` |
| `AgentAuthorized(payer, agent, capPerEpoch, expiry)`, `AgentRevoked(payer, agent)` | the agent key calls |
| `FeeSet(contributor, fee)` | `setFee` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always zero |
| `EntryRelisted(entryId, contributor)` | `relistEntry` |
| `RootPosted(root, poster, blockNumber)` | a root's first post |
| `Claimed(payer, agent, entryId, amount, index, passed)` | each line that pays; `passed` is false for a failed line charged past its payer's free-failure cap. A free failed line emits none |
| `BurnBuffered(usdc, buffer)` | a claim call added its burn shares to the buffer (once per call), or `burnFromDomains` did |
| `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)` | `burnBatch` |
| `LegFailed(leg, entryId, payer, usdc)` | a coin call failed inside a claim and the claim stood: `leg` 0 the bounties' count, 1 the route share (`usdc` of it now in `routeHeld`), 2 the stakes' note |
| `HeldSent(entryId, payer, usdc)` | `sendHeld` |

`Listings.Credited` is the chain's record of which listing an entry is credited to (section 4).

### Decimals

USDC amounts (deposits, caps, vouchers, lines, fees, escrow, the buffer) are in the units of the deployment's `usdc`: 6
for Arc's USDC as an ERC-20, 18 for the devnet's test USDC. UNB and route coins count in 18. Settlement never converts
between them; only the pool's quote does. The Settlement suites run every test on an 18-decimal and a 6-decimal USDC.

---

## 3. The claim, step by step

`claimBatch(vs, agentSigs, lines, proofs)` takes four arrays of one length (`LengthMismatch`). Item `i` is a line, the
voucher that covers it, the agent's signature over that voucher, and the line's proof into the voucher's
`receiptsRoot`.

**1. The voucher** (`_verify`, once per run of identical vouchers). The signature must recover to `voucher.agent`
(`BadSignature`). The key must be granted (`NotAuthorized`), not revoked for the voucher's epoch (`AgentRevokedKey`),
and not expired at that epoch's first block, judged by the terms kept for it (`AgentExpired`). The current epoch must be
the voucher's or the one after (`OutsideClaimWindow`). The first time a key's voucher is claimed, the key is marked
`used` and the payer's and the key's controller sets are joined (`controllerOf`).

**2. The line** (`_claim`). It must prove into `receiptsRoot` (`BadProof`), must not have been claimed under this
stream (`LineSpent`), and its entry must be credited (`UnknownEntry`). The line is then spent. It **counts** (R4.33)
when it passed, paid more than nothing, and paid at least its contributor's fee as read now.

**3. The free-failure cap** (`FailureCap.count`, R4.20 to R4.22). A passed line is always paid. A failed line within its
payer's cap is recorded and pays nobody: nothing leaves the deposit or the key's cap, no site, burn or route share is
owed, and no `Claimed` is emitted; it is still noted in step 6, which clears the payer's latest-passed flag. A failed
line past the cap is paid like a passed one, but counts for nothing.

**4. The payment.** The stream's total must stay within `voucher.cumulative` (`OverCumulative`) and the key's cap for
that epoch (`OverCap`). The whole deposit backs signed vouchers, pending withdrawals included (`InsufficientDeposit`);
the line is drawn from it and pending is clamped to what is left.

**5. The split** (R4.1, R4.2). Of a line of price `p`:

| Share | Amount | Where |
|---|---|---|
| site | `⌊0.30·p⌋` | to the wallet `Domains.payee(domainHash)` names, once its wait is over and no re-check is open (R4.14, R4.15); otherwise, or when the share is zero, or when the transfer fails, to `escrow[domainHash]` (R4.13). No site can stop a claim |
| route | `⌊0.65·p⌋` | owed to the entry's coin, summed per entry and payer and sent in step 6 (`coin.fetch-pays`, `coin.split`) |
| burn | `p − site − route` | to the burn buffer, once per call (R4.6) |

The burn takes the remainder, so the three always sum to `p`, the burn is at least `0.05·p` (the floors only ever leave
it more), and any positive price burns at least one unit (`testFuzz_the_split_conserves_and_burns_at_least_a_twentieth`,
`testFuzz_theSplitConserves`). The first counting line on an entry from a payer other than its contributor opens the
credit's correction window, if a correction hasn't opened it already (`Listings.creditPaid`, R2.18). The line's
`Claimed` event is emitted.

**6. The coin calls.** Only once every line of the call has settled its own books (spent, debited, site paid or
escrowed, burn buffered) does Settlement call the coin contracts, in this order:

1. For each entry and payer of the call, in the order they first appear, the summed price of its counting lines:
   `CoinBounties.onCountingLine(entryId, payer, usdc)` with `COUNT_GAS` (`coin.bounty-by-use`).
2. For the same entry and payer, its summed route shares: `sendRoute`, a self-call that transfers the USDC to
   `CoinFetch` and calls `CoinFetch.onLine(entryId, payer, usdc)`, with the route leg's gas. The fetch pays earlier
   checked stake its part of the fixed supply in USDC (`coin.fetch-pays`), then swaps the rest to UNB and buys the
   entry's coin for the payer, staked for it (`coin.fetch-buys`, `coin.fetch-stakes`); with no coin yet, or a part too
   small to buy anything, the share is owed to the credited contributor (`coin.split`).
3. For every line, free failures included: `CoinStakes.noteLine(entryId, payer, server, epoch, passed, counting)` with
   `NOTE_GAS`, where `server` is the line's first holder, or the payer when it names none (`coin.check`,
   `rank.counted-stake`).

**The rule every call follows.** Before each call Settlement requires `gasleft() ≥ g + g/32`, where `g` is the call's
allowance, or the whole claim reverts `LowGas`. The call is then sent with exactly `g`, which EIP-150's 1/64 holdback
always leaves room for. So nobody can send a claim that starves a call to change what it does, and a gas estimate, which
finds the least gas that succeeds, always covers every call in full. Whatever the call does with its gas (succeeds,
reverts, burns all of it, returns a large payload), the claim stands: the failure is caught and reported (`LegFailed`).
A route share whose call failed waits in Settlement (`routeHeld`, `heldRoute`) for anyone to send on with `sendHeld`.
With the deployed `FETCH_GAS` the floors are 309,375 (count), 2,159,179 (route) and 515,625 (note).

**The lock.** Every Settlement entry point that changes state is `nonReentrant` on one transient lock
(`ReentrancyGuardTransient`); `poolBuy` and `sendRoute` refuse every caller but Settlement itself. So nothing a coin
contract does during a claim can come back into Settlement, through `Listings` or directly; it finds the claim's books
already settled (`test_no_coin_contract_can_reenter_settlement_mid_claim`).

**Why a line's own check never pays its payer or lister from that line.** A line may check its payer, and its server
when the server is the entry's credited contributor (`coin.check`). A wallet checked with stake already in the coin
starts being paid on it from then. The notes come last, after every route share of the call has been paid out, so a
check a line records can only be paid from later lines, never from the line that made it, whether the checked wallet is
the payer or the lister that served it (`test_a_lines_own_check_never_pays_its_payer_from_it`). Coins the fetch buys for
the payer earn from the next epoch (`coin.stake`), so a payer is never paid by its own fetch either.

**Gas.** Measured cold on an entry whose coin buys and has earlier stake to pay
(`Claims.t.sol: test_gas_claim_is_a_call_plus_its_lines_plus_its_pairs`), execution gas, without the transaction's
21,000 or its calldata:

| Part | Gas |
|---|---|
| the call | 275,691 |
| each line | 62,569 |
| each (entry, payer) pair | 278,740 |

The least gas limit one line succeeds at is about 2.38 million (2,384,661 in that test; 2,713,976 for two lines on two
entries), far above what it uses, because each coin call's floor must be available when it is reached, the route leg's
2,159,179 above all. The node sends a claim at its estimate plus a margin.

---

## 4. Listings and ListingTerms

`Listings` learns a listing when someone shows it: the listing, its contributor's signature, and its place in a posted
root. It credits the listing's content to the contributor of the earliest listing shown (R2.18) and tells Settlement,
which pays that contributor from then on. Settlement makes it in its constructor and is the only contract it credits.

**What it holds.** For each entry, where its credited listing sits (`_place`: the root's block, the leaf's index, and
the epoch its correction window opened), and the signatures pinned for wallets with code (`pinned`). No tokens.

**Constructor and immutables.** `constructor(settlement, identity)`, called only by Settlement's constructor.
`settlement`, and `identity`, the ERC-8004 IdentityRegistry whose owners sign listings (zero on a chain with none,
where a listing names its wallet as `0x` and forty hex digits). Constants: `LISTING_TYPEHASH`, `MAX_DEPTH` 24 (a root
of at most sixteen million leaves), `CREDIT_FINAL_EPOCHS` 7.

A listing is `Listing { routeId, site, contentId, agentId, version, supersedes, terms }`, signed as EIP-712 typed data
under Settlement's own domain, so its signature holds for one deployment on one chain. Its entry id is
`keccak256("unbrowse/content/" ‖ contentId)` (`entryIdOf`), and that is also its coin's key (`coin.per-entry`). Roots
are positional Merkle trees: a leaf's index is the path its proof takes. The earliest listing is the one in the root
posted at the lowest block, ties broken by the leaf's index.

| Function | Who may call | What it does |
|---|---|---|
| `show(shown)` | anyone | shows listings; each content is credited to its listing when it is the earliest shown so far and the credit isn't final. A listing no earlier than the credited one changes nothing and isn't checked |
| `correctCredit(shown)` | anyone | moves a content's credit to an earlier listing of it, within `CREDIT_FINAL_EPOCHS` of its window opening (`NotEarlier`, `NotCredited`). Later claims pay the new contributor; claims made stay paid |
| `showAndClaim(shown, terms, vs, agentSigs, lines, proofs)` | anyone | `show`, then `LeanSettlement.claimBatch`, in one transaction. `terms` must have one entry per listing shown (`LengthMismatch`) and is not read |
| `creditPaid(entryId)` | Settlement only (`NotCredited`) | opens the content's window at the first counting line a payer other than the contributor paid on it |
| `pin(wallet, digest, sig)` | anyone | records that `sig` over `digest` is `wallet`'s now (`BadSignature` otherwise), so a smart account's listing stays its own after it rotates its key |
| `placeOf(entryId)` | view | contributor, root block and leaf of the credited listing |
| `entryIdOf(contentId)`, `digest(listing)`, `leafOf(digest)`, `rootOf(leaf, index, proof)` | view or pure | what a listing is on chain: its entry id, the digest its contributor signs, its leaf (hashed twice), the root a positional proof climbs to |
| `walletOf(agentId)` | view | the wallet that speaks for an identity: its registry owner now, or the address itself on a chain with no registry (`BadIdentity`) |
| `signedFor(wallet, digest, sig)`, `pinKey(wallet, digest, sig)` | view, pure | whether a signature is the wallet's own (an EOA's with low `s`, or ERC-1271 for a wallet with code; never a key it granted, issue #184), and the key a pin is kept under |
| `listedPrice(entryId, listing, sig, terms)` | view | the price an entry's own signed listing lists, read from its terms in full (`NotThisEntry`, `BadTerms`, `BadSignature`). Nothing on chain calls it |
| `priceOf(terms)` | pure | the price canonical terms list, in USDC's smallest unit (`BadTerms` when they list none) |
| `pinned(key)` | view | |

Every listing must name the site its route calls (`skills.none`): one that names none is refused (`NoSite`), and its
site's canonical form keys the entry's escrow. A credited listing of a wallet with code is pinned as it is credited.

Events: `Credited(entryId, contributor, root, rootBlock, leaf, previous)`, the chain's registry of entries;
`Pinned(wallet, digest)`.

`ListingTerms` is an internal library compiled into `Listings`, moved unchanged from the retired fraud court:
`signedFor` (OpenZeppelin `SignatureChecker`), `pinKey` (`keccak256(abi.encode(wallet, digest, keccak256(sig)))`) and
`price`, which reads `{"description":"…","price":{"amount":"<digits>","currency":"USDC",…},…}` from the canonical JSON
the node signs: digits only, no leading zero, at most 38 of them.

---

## 5. FailureCap

The free-failure cap claims are judged by (R4.20 to R4.25, `refund.*`). A failed line pays nobody and costs its payer
nothing while the payer's failed lines over the window stay within `ρ·max(n, N)`; past that it pays as a passed line.
Settlement makes it in its constructor, naming itself, and is the only caller of `count`.

**What it holds.** Per (payer, agent, voucher epoch) stream, the most failed lines any claimed voucher signed and the
failed lines claimed (`signed`, `shown`). Per payer and epoch, a tally: counted paid lines and their value, failed
lines, charged failed lines, and the free ones and their value. No tokens.

| Constant | Value | Meaning |
|---|---|---|
| `FAIL_RATE_BPS` | 2,500 (25%) | ρ, `refund.max_fail_rate` |
| `FAIL_MIN_LINES` | 20 | N, `refund.min_lines`: a fresh payer fails free at most ρ·N = 5 times |
| `FAIL_WINDOW` | 30 epochs | `refund.window`, the voucher's own included |
| `FAIL_OPEN` | 2 | the window's last epochs whose paid lines aren't counted in `n` (the voucher's own and the one before, `CLAIM_WINDOW` + 1), so a failed line costs the same whenever in its window it is claimed |
| `FAIL_VALUE_BPS` | 1,000 (10%) | past the ρ·N floor, a failure is free only while the window's free failures, by value, stay within this share of the counted paid lines' value |

`n` counts a passed line only when it paid at least its contributor's fee and its contributor is neither the payer,
nor the voucher's key, nor of the payer's controller (`controllerOf`), so a voucher's signed `lines` buys nothing and
nor do lines a payer pays itself. `f` is, stream by stream, the higher of the failed lines its vouchers signed and the
failed lines claimed under it, so a failure the counts left out counts once a server claims it (R4.21). Counts saturate
rather than revert, so no count a payer signs makes a passed line unclaimable.

| Function | Who may call | What it does |
|---|---|---|
| `count(payer, agent, epoch, lines, passedLines, passed, paid, contributor, amount)` | Settlement only (`NotSettlement`) | counts a claimed line and says whether it pays |
| `failFree(payer, epoch)` | view | whether one more failure would be free by the counts claimed so far: what a server reads before releasing a body (R4.21) |
| `chargeableFailures(payer, agent, epoch, lines, passedLines)` | view | how many failed lines a claim under those counts may charge now: what the node reads before it sends one |
| `countsOf(payer, epoch)` | view | paid lines, failed lines and charged failed lines over the window ending at `epoch` |

The views read the count rule alone; the value rule only ever charges more. `constructor(settlement)`; immutable
`settlement`. No events.

---

## 6. Domains and FixedDNSSEC

`Domains` keeps who a domain's escrow and site powers belong to. Settlement holds the escrow and pays the site share
wherever `payee` says. It has no owner and no admin. It is a contract of its own because Settlement had no room for it
under EIP-170.

**What it holds.** USDC: the deposits of open requests and the witness fees of open re-checks. UNB: what each witness
has locked to back its pledge (`pledgedOf`), the answer deposits still at stake (`locked`), and the deposits of open
re-checks. Nothing else stays (`invariant_domainsHoldsExactlyTheOpenDeposits`).

### Constructor, immutables and constants

`constructor(settlement, anchors, escrowWait, epochBlocks, deposit, witnessFee, minorityLossBps)`. It makes
`FixedDNSSEC` on `anchors`.

| Argument | Immutable | Bound | Deployed with |
|---|---|---|---|
| `settlement` | `settlement` | not zero (`ZeroAddress`); Settlement checks it is named | the address Settlement will have |
| `anchors` | (in `dnssec`) | | the IANA root's DS records, KSK-2017 (20326) and KSK-2024 (38696) |
| `escrowWait` | `escrowWait` | | 14 epochs (`escrow.wait`) |
| `epochBlocks` | `epochBlocks` | not zero (`ZeroAmount`); Settlement checks it is its own | 24 hours of the chain's blocks |
| `deposit` | `deposit` | at least `5 · witnessFee` (`FeesOverDeposit`) | `domain.deposit`, OPEN: no default |
| `witnessFee` | `witnessFee` | not zero (`ZeroAmount`) | `domain.witness_fee`, OPEN: no default |
| `minorityLossBps` | `minorityLossBps` | not zero (`ZeroAmount`), at most 10,000 (`BadShare`) | `domain.minority_loss`, OPEN: no default |
| (made here) | `dnssec` | | `new FixedDNSSEC(anchors)` |
| (derived) | `UNLOCK_BLOCKS` | | `SEED_DELAY + SEED_BLOCKS + 8,191 + 2·epochBlocks` |

| Constant | Value | Parameter |
|---|---|---|
| `WITNESSES` | 5 | `domain.witnesses` |
| `MAJORITY` | 3 | `domain.majority` |
| `SEASONING` | 90 epochs | `domain.seasoning` |
| `STAKE_BPS` | 1,000 (10%) | `domain.stake`: an answer deposit is this share of the witness's weight at the request |
| `RECHECK` | 1 | `domain.recheck`: a re-check's UNB deposit as a multiple of the largest answer deposit the first witnesses still hold |
| `REPORTER_BPS` | 2,500 (25%) | the challenger's share of what an overturned binding's witnesses lose |
| `SEED_DELAY` | 8 blocks | `domain.seed_delay` |
| `SEED_BLOCKS` | 16 | the blocks whose hashes seed a draw: the seed block and the fifteen after it |
| `MAX_PROBES` | 64 | `domain.max_probes`, per call of `draw` |
| `MAX_DRAW_PROBES` | 1,024 | per round, over as many calls as it takes |
| `HOSTS_MAX` | 64 | `routes.site_hosts_max` |

### DNSSEC (R4.14)

`claimEscrow(domain, proof)`, by anyone. The proof is `abi.encode` of the `RRSetWithSignature[]` ENS's `verifyRRSet`
takes: the signed record sets from the root's DNSKEY set down to a TXT set at `_unbrowse.<domain>`, one string of which
is `wallet=0x` and the wallet's 40 hex digits, either case. Every record in the set must be at that name, of type TXT
and class IN, and two different wallets in it are refused. The name proven is the one claimed, exactly: each host under
a domain proves its own. `escrowWait` epochs after a wallet is first proven, `releaseEscrow` pays it what accrued, and
from then on each claim pays the site share straight to it. A proof naming another wallet replaces the first only when
its signature's inception is later (`StaleProof` otherwise), and its wait starts again. An HTTP binding counts as
signed when it was bound: a proof replaces it when it names the bound wallet, or was signed after the binding.

**`FixedDNSSEC`** is ENS's `DNSSECImpl` (vendored unchanged in `lib/ens-contracts`, see its `UPSTREAM`), made by
`Domains`' constructor with RSA/SHA-256 (algorithm 8), ECDSA P-256/SHA-256 (algorithm 13) and the SHA-256 DS digest
(digest 2), after which it sets its owner to zero, so no one can add, swap or remove an algorithm. SHA-1 is left out
(RFC 8624). Algorithm 13 uses the P-256 precompile at `0x100` (EIP-7951); on a chain without it, a zone signed only with
algorithm 13 can't prove a domain. Its functions: `walletOf(name, proof)` (the wallet and the signature's inception),
`canonicalDomain(domain)` (ASCII lower case without a trailing dot; letters, digits, `-` and `_` in non-empty labels; at
most 253 bytes), and ENS's own `verifyRRSet`, `anchors()`, and `owner()`, which answers zero.

### HTTP witnesses (R4.15)

A chain can't fetch a URL, so drawn witnesses fetch `https://<domain>/.well-known/unbrowse-escrow` and say what they
found, and everything else happens here. Only an answer deposit is ever at risk.

| Step | Function | Who | What happens |
|---|---|---|---|
| back a pledge | `lock(amount)` | any UNB holder | locks its own UNB here (approve first) |
| enlist | `enlist(pledge)`, `unenlist()` | the wallet | puts itself on the witness list with `pledge` of its locked UNB that isn't leaving (`NotEligible`; `ZeroAmount` for a pledge whose answer deposit would be zero), or changes its pledge, or leaves the list. A pledge above its largest so far adds a ticket for the rise; any other reuses its tickets, so the list only grows |
| take UNB back | `requestUnlock(amount)`, then `withdrawUnlocked()` | the wallet | the amount weighs in no draw requested from that block on, and may be withdrawn `UNLOCK_BLOCKS` later (a later request moves the wait for all of it), once every round requested before has closed its commits (`TooEarly`, `ZeroAmount`) |
| request | `requestDomain(domain, wallet)` | anyone | takes the USDC deposit; fixes the seed block `SEED_DELAY` blocks ahead and the list as it stands. Refused for a DNSSEC-proven domain (`Proven`), an HTTP binding not yet seasoned (`InWindow`), the wallet already bound (`AlreadyBound`), or a request open (`Pending`) |
| re-check | `recheck(domain)` | anyone, until the binding seasons | takes `RECHECK` times the largest answer deposit the first witnesses still hold, in UNB, and the re-check's witness fees in USDC (`NotBound`, `Closed`, `Pending`) |
| draw | `draw(id)` | anyone, from `seedBlock + 16` | draws `WITNESSES` wallets by the 16 hashes mixed with the round's id. Each probe is a point of the list's weight as it stood at the request, and its wallet sits if its weight at the request's block (`weightAt`) reaches the point. Never the requester, the wallet claimed, a live key of either that has signed for it (`linked`), or a wallet of either's controller; for a re-check, never a first witness, the first requester or a wallet of their controllers; and one seat per controller (`controllerOf`). Links and controllers are read at the draw. Too few found in `MAX_DRAW_PROBES`: `NoWitnesses`, the deposit back. Any hash of the window gone: `Expired`, the deposit burned |
| commit | `commit(id, commitment)` | a drawn witness, within an epoch of the draw | posts its answer deposit from its lock, with no transfer and no approval (`NotEligible` if the lock can't cover it) |
| reveal | `reveal(id, found, salt)` | a witness that committed, once all have or the commit epoch is over, within the next epoch | counts its answer; `found` zero is "no file" |
| settle | `settle(id)` | anyone, after the reveal epoch or once all five revealed | a request binds the wallet when `MAJORITY` reveals name it (`Bound`; `Superseded` if DNSSEC proved the domain first), else `Failed`. A re-check overturns the binding when `MAJORITY` reveals don't name it (`Overturned`), else it `Stands`. Each revealer is paid `witnessFee` |
| release | `release(id)` | anyone | returns a bound request's answer deposits once its binding has seasoned with no re-check open, or the domain is no longer bound by it |

**What a round costs whom (spec §87).** Reveals fall on two sides: naming the round's wallet, or not (another wallet,
or no file). When `MAJORITY` are on one side, each reveal on the other loses `minorityLossBps` of its answer deposit,
burned, and has the rest back at once; so does each reveal of another value when `MAJORITY` reveal one value. A witness
that committed and never revealed loses the same whatever the round settles; one drawn that never committed is taken
off the list. A request that fails with `MAJORITY` reveals against its wallet, or expires, burns its deposit less the
fees (into Settlement's buffer, `burnFromDomains`); any other failure returns it. On `Overturned`, the domain is unbound
and its policy cleared, each first witness that named the wallet loses its whole answer deposit, a quarter of it to the
challenger and the rest burned, and the challenger has its UNB back. On `Stands` with `MAJORITY` naming the wallet, the
challenger's UNB goes in equal parts to the first witnesses still at stake for naming it; without a majority either
way, it comes back. A re-check that draws too few witnesses returns the challenger's UNB, and one whose seed window
expired burns it. Fees a re-check's witnesses didn't take go back to the challenger. A USDC payment a token won't make
burns instead, so no payee can stop a round ending.

**The seed.** Arc's `prevrandao` is zero, so the seed is the round's id mixed with the hashes of the 16 blocks from the
seed block, read from `blockhash` or EIP-2935's history (8,191 blocks). No block chosen in advance decides the draw.
The proposer of the window's last block still sees the fifteen hashes before it and can pick among variants of its own
block (`test_aProposerOfTheSeedBlockAloneCannotChooseTheSeats` shows both). Closing that needs a beacon or a commitment
from a party other than the proposer: an owner decision (section 14).

**Payment and policy.** `payee(domainHash)` is the domain's wallet once `escrowWait` epochs have passed since its proof
or binding and no re-check is open, else zero. `releaseEscrow(domain)`, by anyone, pays a DNSSEC-proven wallet the whole
escrow and an HTTP-bound one only what accrued after its binding (`DomainUnproven`, `TooEarly`, `ZeroAmount`); the
backlog from before waits for DNSSEC. `setSitePolicy(domain, floor, executePrice, delisted, hosts)`, by the domain's
wallet only (`NotTheOwner`), stores a fee floor, an execute price, a delisting and up to 64 exact lowercase hosts with an
optional path prefix and no `*` (`BadHost`); an HTTP-bound wallet sets an execute price or hosts only once seasoned
(`NotSeasoned`). Clients honour it (R4.17).

**Views.** `payee`, `siteOf(domain)`, `bindingOf(domain)`, `policyOf(domain)`, `weightAt(wallet, block)`,
`witnessOf(wallet)` (pledge, capacity, last enlisting block, on), `answerDeposit(pledge)`, `commitment(id, witness,
found, salt)`, `depositsOf(id)` (the drawn witnesses' weights at the request, their answer deposits, the USDC and UNB
in), `roundOf(id)`, `rounds`, `openOf(domainHash)`, `tickets(i)`, `ticketCount`, `weight`, `locked`, `pledgedOf`,
`leaving`, `leavesAt`, `epoch()`, the immutables and the constants.

| Event | When |
|---|---|
| `DomainProven(domainHash, domain, wallet, releaseAt)` | `claimEscrow` naming a wallet the domain didn't have, or replacing an HTTP binding |
| `EscrowClaimed(domainHash, owner, amount)` | `releaseEscrow` |
| `Locked(wallet, amount, pledged)`, `UnlockRequested(wallet, amount, leaving, leavesAt)`, `Unlocked(wallet, amount, pledged)` | the lock |
| `Enlisted(witness, pledge, capacity)`, `Unenlisted(witness)` | the witness list, including a drawn witness that never committed |
| `Requested(id, domainHash, domain, wallet, by, seedBlock, recheck)` | `requestDomain`, `recheck` |
| `Drawn(id, witnesses, commitEnd, revealEnd)`, `Committed(id, witness)`, `Revealed(id, witness, found)` | the round |
| `Settled(id, domainHash, outcome)` | a round's end, whatever ended it |
| `DomainBound(domainHash, domain, wallet, releaseAt, backlog)`, `Unbound(domainHash, wallet)` | an HTTP binding; an overturn |
| `Slashed(id, witness, amount)` | an answer deposit taken by an overturn, or a minority loss |
| `SitePolicySet(domainHash, floor, executePrice, delisted, hosts)` | `setSitePolicy` |

---

## 7. The UNB/USDC pool: IUnbPool, UnbPool, V4UnbPool, Twap

Every swap the contracts make of USDC for UNB goes through the one pool named at construction (R9.27): the burn batch's
and the fetch's. They only ever buy UNB with an exact amount of USDC.

**`IUnbPool`**: `usdc()`, `unb()`, `reserveUsdc()`, `quoteUnbOut(usdcIn)`, `quoteUsdcIn(unbOut)`,
`steadyReserveUsdc()`, `steadyQuoteUnbOut(usdcIn)`, `swapUsdcForUnb(usdcIn, minUnbOut, to)`. Settlement sizes and
guards its swap with the steady views; `CoinFetch` buys at no less than `steadyQuoteUnbOut` and reads `quoteUnbOut`
only to tell a part too small to buy from an unsteady pool; `CoinBounties` converts a released share at the steady
quote. `steadyQuoteUnbOut` is zero when the price now gives a buyer of UNB less than the pool's mean over its window by
more than its `MAX_DRIFT_BPS`, or when there is no mean yet; `steadyReserveUsdc` is the reserve as it stood in an
earlier block, or now if that is less. So a transaction that moves the pool first can neither push the price the
contracts buy at nor raise how much they buy.

**`UnbPool`**, the stand-in: a constant-product pool of UNB against USDC. `constructor(usdc, unb)` refuses a zero
address (`ZeroAddress`) and one token for both (`SameToken`). Reserves are counted, never read from balances.

| | |
|---|---|
| `FEE_BPS` | 400 (4%) a swap, left in the reserves for liquidity providers (R9.28) |
| `MINIMUM_LIQUIDITY` | 1,000 shares the first deposit locks at `0x…dEaD` |
| `MAX_DRIFT_BPS` | 100 (1%) |
| `WINDOW_BLOCKS` | 900: the mean is over the price each block began at |
| Shares | its own ERC-20, "Unbrowse UNB/USDC pool share" (`UNB-USDC`), 18 decimals |
| Not supported | tokens that take a fee on transfer |

| Function | Who may call | What it does |
|---|---|---|
| `addLiquidity(usdcMax, unbMax, minShares, to)` | anyone | adds at the current ratio; the first deposit sets the price and starts the mean |
| `removeLiquidity(shares, minUsdc, minUnb, to)` | a share holder | pays out its part of both reserves, fees included |
| `swapUsdcForUnb(usdcIn, minUnbOut, to)`, `swapUnbForUsdc(unbIn, minUsdcOut, to)` | anyone | exact-in swaps |
| `quoteUnbOut`, `quoteUsdcIn`, `quoteUsdcOut`, `steadyQuoteUnbOut`, `steadyReserveUsdc`, `meanPrice`, `startOfBlock`, `reserveUsdc`, `reserveUnb`, `usdc`, `unb` | view | |

Events: `LiquidityAdded(provider, to, usdcIn, unbIn, shares)`, `LiquidityRemoved(provider, to, usdcOut, unbOut,
shares)`, `Swapped(trader, to, usdcForUnb, amountIn, amountOut)`, and the share token's.

**`V4UnbPool`**, `IUnbPool` over a UNB/USDC pool in a Uniswap v4 PoolManager (`arc.unb`). The swap runs through the
manager's `unlock`; the quotes step v4's own swap math (`src/lean/v4/`, vendored from v4-core under MIT) over the pool's
ticks, read with `extsload`, so a quote is what the swap pays at the same state. It holds nothing between calls.

`constructor(manager, key, usdc, inFeeBps, lpFee)`: `manager` and `usdc` not zero, neither currency zero
(`ZeroAddress`); one currency is `usdc` (`NotInPool`); `inFeeBps` below 10,000 and `lpFee` below 1,000,000 pips
(`FeeTooHigh`); the key names an initialised pool (`NotInPool`). Immutables `manager`, `poolId`, `inFeeBps` (what the
pool's hook takes of a buy's USDC, rounded up) and `lpFee`. Constants `MAX_DRIFT_BPS` 100, `WINDOW_BLOCKS` 900,
`SAMPLE_BLOCKS` 112 (an eighth of the window).

| Function | Who may call | What it does |
|---|---|---|
| `swapUsdcForUnb(usdcIn, minUnbOut, to)` | anyone | exact USDC in, through `unlock`; the swap must take all of it (`PartialFill`) |
| `unlockCallback(data)` | the PoolManager only (`NotManager`) | the swap inside the unlock |
| `poke()` | anyone | samples the pool's price and liquidity; a swap does too, and the node pokes when `sampleDue` |
| `quoteUnbOut`, `quoteUsdcIn`, `steadyQuoteUnbOut`, `steadyReserveUsdc`, `reserveUsdc` (the depth `L·√P` or `L/√P`), `meanPrice`, `seenBefore`, `sampleDue`, `poolKey`, `usdc`, `unb` | view | |

Event: `Seen_(sqrtP, liquidity)` at each sample.

**`Twap`**, a library: a running sum of a price times the blocks it held, with two anchors a window apart, counted in
blocks (R1.28). `UnbPool` notes the price each block began at, exactly. `V4UnbPool` notes samples: the blocks between
two samples count at whichever end is nearer what the stretch before counted at, and no stretch steps more than
`STEP_BPS` (100, 1%) from the one before, so a sample at a pushed price, let go, weighs nothing. A price pushed against
a buyer by `d` passes only once held about `(1 − 1%/d)` of the window.

---

## 8. UNB and USDC

**UNB** is the token the burn buys and every route coin trades against: 18 decimals on every network. On Arc mainnet it
is UNB's own live token (`arc.unb`), whose source isn't here; the operator names it on the deploying machine
(`UNBROWSE_ARC_MAINNET_UNB`). Devnets and testnets use [`src/lean/UNB.sol`](src/lean/UNB.sol): "Unbrowse Test UNB"
(`UNB`), OpenZeppelin `ERC20`, `ERC20Burnable` and `Ownable`, `constructor()` making the deployer its owner. Its one
function beyond ERC-20 and `burn` is `faucet(to, amount)`, owner only.

**USDC** is the fee currency. On Arc (both networks) it is Arc's own USDC at
`0x3600000000000000000000000000000000000000`: the ERC-20 face of the native gas balance, 6 decimals as an ERC-20 (the
native balance counts in 18). Devnets and tests use [`src/lean/USDC.sol`](src/lean/USDC.sol): "Devnet USDC" (`USDC`),
`ERC20`, `Ownable` and `EIP712("USDC", "2")`, `constructor(decimals)`.

| Function | Who may call | What it does |
|---|---|---|
| `faucet(to, amount)` | the owner | mints |
| `receiveWithAuthorization(from, to, value, validAfter, validBefore, nonce, signature)` | the payee (`to`) | EIP-3009 as Arc's USDC (FiatTokenV2_2) has it: moves `value` from `from` under its signature, once per nonce; an account with code answers by ERC-1271, any other by ECDSA |
| `DOMAIN_SEPARATOR()`, `authorizationState(authorizer, nonce)`, `RECEIVE_WITH_AUTHORIZATION_TYPEHASH()`, `decimals()` | view | |

Event: `AuthorizationUsed(authorizer, nonce)`. Neither test token is deployed beside a network's own: a network file
that names a token is used as it is. Each has an owner-only faucet, so neither belongs on a network with real value.

---

## 9. The route-coin contracts

The full reference is [`src/coins/README.md`](src/coins/README.md): every function, the coin's states, the sold-out
rules, the numbers and their accepted ranges, the model tests, the audit round 1 table, the brief's 25 items, and the
14 places the contracts depart from the spec or the Quint model (`spec/coins/coins.qnt`). This section is its summary.
Amounts: USDC in its own units; UNB and coins in 18 decimals; prices in UNB per coin scaled by 1e18. Epochs are
Settlement's; the snipe window, exit delays and price windows are in seconds. Every contract is ownerless, every number
a constructor immutable, every payout pulled, and every entry point that moves tokens behind
`ReentrancyGuardTransient`.

### RouteCoins and RouteCoin

**Holds** each curve's real UNB and its coins (held-back ones included), and the trade fees accrued to `FEE_RECIPIENT`,
all counted, never read from balances. A coin's states: `None`, `Trading`, `SoldOut`, `Graduated`; no expiry and no
refund (`coin.no-expiry`).

| Function | Who | What |
|---|---|---|
| `launch(entryId, unbIn, minCoins, deadline, to)` | the live entry's credited contributor, or `CoinBounties` | `coin.launch`: deploys the coin at `predict(entryId)` once graduation says its terminal reserves can seed a pool (`NotSeedable`), mints the supply to the curve, and makes the first buy, free of the snipe tax |
| `buy(coin, unbIn, minCoins, deadline, to)`, `sell(coin, coinsIn, minUnbOut, deadline, to)` | anyone, with its own tokens | curve trades paying the trade fee and, on a buy within the snipe window, the snipe tax (burned); a graduated coin trades in its pool; a sold-out coin retries graduation first |
| `graduate(coin)` | anyone | `coin.graduate`; pays the caller nothing |
| `graduateFromTrade(coin)` | this contract only | graduation as a trade tries it |
| `withdrawFees()` | anyone, for itself | the trade fees accrued to it |
| `predict`, `coinOf`, `entryOf`, `stateOf`, `curveOf`, `quoteBuy`, `quoteUnbForCoins`, `quoteSell`, `snipeTaxBps`, `priceOf`, `observe`, `lastTradeAt`, `feesOf` | view | where a coin is, its state and reserves, quotes, and `rank.score`'s time-weighted price record |

Events: `Launched`, `Bought`, `Sold`, `SoldOut`, `Graduated`, `GraduationFailed`, `Reopened`, `FeesWithdrawn`.

`constructor(Config)`: `unb`, `settlement`, `bounties`, `feeRecipient` not zero; curve share in (50%, 100%]; supply and
virtual UNB in (0, 2^128); trade fee in [1, 1,000] bps; snipe start at most 9,000 bps with fee plus tax under 10,000;
snipe window at most a day, zero exactly when the tax is; graduation zero exactly when nothing is held back; graduation
gas in [300,000, 10,000,000], or zero with no graduation (`BadConfig`, `ZeroAddress`). Deployed at `route_coin.*`:
supply 1e9 coins, curve share 0.78, virtual UNB 30M, trade fee 1%, snipe start 50% over 300 s; and graduation gas
700,000.
Immutables: `UNB`, `SETTLEMENT`, `BOUNTIES`, `FEE_RECIPIENT`, `GRADUATION`, `GRADUATION_GAS`, `IMPLEMENTATION`,
`SUPPLY`, `HELD`, `VIRTUAL_UNB`, `VIRTUAL_COINS`, `TERMINAL_UNB`, `TRADE_FEE_BPS`, `SNIPE_START_BPS`, `SNIPE_WINDOW`.

`RouteCoin` is OpenZeppelin's `ERC20` unchanged, cloned at `CREATE2(RouteCoins, salt = entryId)` with the entry id as
its one immutable argument (`build.oz-erc20`). `initialize(supply)`, by its `FACTORY` once, mints the whole supply to
`RouteCoins`, which holds the curve (`NotFactory`, `AlreadyMinted`). `entryId()`, `name()` ("Unbrowse route " and the
id's first four bytes in upper-case hex), `symbol()` ("UR" and the same), `FACTORY()`. No mint after that, no burn, no
owner.

### CoinStakes

**Holds** staked and unstaking coins; USDC paid to stake and not yet claimed, plus rounding dust; pool fees in UNB and
coins owed to stake, or waiting while nobody earns.

| Function | Who | What |
|---|---|---|
| `stake(coin, amount, delay)` | anyone, its own coins | stakes into its lot of exit `delay` (at most `MAX_LOTS` 8 lots a coin) |
| `stakeFor(coin, wallet, amount)` | `CoinFetch`, `CoinBounties` | stakes coins it holds for `wallet` in its fetch-delay lot; with eight other lots, sends them unstaked |
| `setFetchDelay(delay)` | anyone, for itself | the delay a fetch's or a bounty's stake for it uses (`coin.fetch-stakes`) |
| `requestUnstake(coin, delay, amount)`, `withdraw(coin, delay)` | anyone, its own lot | newest coins first, earning nothing from then; back after the lot's own delay |
| `noteLine(entryId, payer, server, epoch, passed, counting)` | Settlement only | `rank.counted-stake` and `coin.check` (section 3) |
| `reportFailed(entryId)` | anyone | clears its own latest-passed flag, nothing else |
| `payHolders(coin, routeShare)` | anyone, its own USDC | `coin.fetch-pays`: takes `⌊routeShare · e / SUPPLY⌋`, `e` the staked, checked coins earning now, into the coin's running sum |
| `addPoolFees(coin, unb, coins)` | `CoinGraduation` only | a graduated pool's fees for the coin's earning stake |
| `claim(coin)` | anyone, for itself | `coin.claims`: pays what its stake was paid, at once |
| `lotsOf`, `checked`, `latestPassed`, `totalStaked`, `earningOf`, `owedOf`, `fetchDelayOf`, `waitingOf` | view | what a client ranks with |

Events: `Staked`, `UnstakeRequested`, `Withdrawn`, `FetchDelaySet`, `Checked`, `LineNoted`, `HoldersPaid`,
`PoolFeesAdded`, `Claimed`. `constructor(coins, usdc, settlement, fetch, defaultDelay)`: addresses not zero, USDC has
code, `defaultDelay` in (0, 2^32 − 1] s (`BadDelay`), `RouteCoins` names this Settlement, `fetch` is neither
`RouteCoins` nor its bounties (`NotWired`). Deployed with `DEFAULT_DELAY` 86,400 s (`route_coin.unstake_delay`).
Immutables `COINS`, `USDC`, `UNB`, `SETTLEMENT`, `FETCH`, `BOUNTIES`, `GRADUATION`, `SUPPLY`, `DEFAULT_DELAY`.

### CoinFetch

**Holds** USDC parked per (coin, payer) and owed per contributor, exactly `accounted`; never UNB or coins at rest.

| Function | Who | What |
|---|---|---|
| `onLine(entryId, payer, usdc)` | Settlement only, after sending `usdc` | pays earlier stake (`payHolders`), then, as one self-call with `FETCH_GAS`, swaps the rest to UNB at no less than the steady quote, buys the coin at no fewer coins than its quote, and stakes them for `payer`. A buy that can't run now parks; no coin, or too small a part, is owed to the credited contributor (`coin.split`). Reverts only `LowGas` or `NotFunded` |
| `completeBuy(coin, payer)` | anyone | finishes a parked buy, staked for `payer`; the caller gets nothing |
| `poke(coin)` | anyone | marks the coin's price record for the drift bound |
| `withdraw()` | a contributor, for itself | takes what `coin.split` owes it, at once |
| `buyFor(coin, payer, usdcIn)` | this contract only | the swap, buy and stake as one unit |
| `parked`, `owedOf`, `accounted`, `referenceOf` | view | |

Events: `LinePaid`, `BuyParked`, `BuyCompleted`, `ContributorOwed`, `ContributorPaid`. `constructor(Config)`: addresses
not zero; the pool trades this USDC against `RouteCoins`' UNB (`BadConfig`); `CoinStakes.FETCH` is itself and
`CoinStakes` and `RouteCoins` read the same Settlement and USDC (`NotWired`); `WINDOW` in [snipe window, 1 day];
`FETCH_GAS` in [300,000, 10,000,000]; `MAX_DRIFT_BPS` in [1, 1,000]. Deployed with `WINDOW` 900 s, `MAX_DRIFT_BPS` 100
and `FETCH_GAS` 1,500,000, numbers `params.toml` does not have. Immutables `SETTLEMENT`, `COINS`, `STAKES`, `POOL`,
`USDC`, `UNB`, `FETCH_GAS`, `MAX_DRIFT_BPS`, `WINDOW`.

### CoinBounties

**Holds** every bounty's unspent UNB and what posters may take back, exactly.

| Function | Who | What |
|---|---|---|
| `post(site, amount, limitPrice, deadline)` | anyone, its own UNB | `coin.bounty-launch`, `coin.bounty-limit`: a limit per coin, fees and tax included; zero for market |
| `confirm(id, entryId, deadline)` | the poster, before the bounty's deadline | `coin.bounty-confirm`: once its own counting line on the live entry was claimed since posting, launches the coin or buys at once within the limit; `LISTER_SHARE_BPS` of the coins staked for the contributor, the rest for the poster |
| `onCountingLine(entryId, payer, usdc)` | Settlement only | `coin.bounty-by-use`: counts the USDC per entry and site while a bounty for the site is open, unless the payer is the contributor's own party |
| `settle(id)` | anyone, after the deadline | fixes the release by use: at most `USE_CAP_BPS` of the USDC the site's counting lines paid, in UNB at the steady quote, never more than the bounty |
| `releaseByUse(id, entryId)` | anyone, after `settle`, once per entry | the entry's share in proportion to its lines' USDC |
| `refund(id)` | the poster | takes back what is its own |
| `bountyOf`, `refundableOf`, `bountyCount`, `useOf`, `openUntil`, `lastCounted`, `releasedFor` | view | |

Events: `Posted`, `Released`, `Settled`, `Refunded`. `constructor(coins, stakes, settlement, pool, listerShareBps,
useCapBps)`: addresses not zero; the pool's UNB is `RouteCoins`' (`BadConfig`); `RouteCoins.BOUNTIES` and
`CoinStakes.BOUNTIES` are itself, `CoinStakes.COINS` is `RouteCoins`, `RouteCoins` reads this Settlement (`NotWired`);
`listerShareBps` at most 10,000; `useCapBps` in (0, 10,000]. Deployed at 5,000 (`route_coin.bounty_lister_share`) and
500 (`route_coin.bounty_use_cap`). Immutables `COINS`, `STAKES`, `SETTLEMENT`, `POOL`, `UNB`, `LISTER_SHARE_BPS`,
`USE_CAP_BPS`.

### CoinGraduation and CoinInitGuardHook

**Holds** each graduated coin's full-range position, inside the PoolManager and owned by this contract, which has no
code path that removes it; seeding dust; collected fees `CoinStakes` has not taken yet.

| Function | Who | What |
|---|---|---|
| `seed(coin, unbAmount, coinAmount)` | `RouteCoins` only, once per coin | opens the coin's pool at the curve's last price and adds both as one locked full-range position |
| `collectFees(coin)` | anyone | takes the position's fees and has `CoinStakes` pull them; if that fails they wait for the next collection |
| `buy(...)`, `sell(...)` | anyone, its own tokens | exact-in trades in the pool with a minimum and a deadline |
| `poke(coin)` | anyone | samples the pool's price for `observe` |
| `unlockCallback(data)` | the PoolManager, inside this contract's own unlock | |
| `keyOf`, `poolIdOf`, `positionId`, `liquidityOf`, `seededOf`, `recordOf`, `parkedOf`, `priceOf`, `observe`, `quoteBuy`, `quoteSell`, `preflight`, `seedable`, `terminalReserves` | view | |

Events: `Seeded`, `FeesCollected`, `FeesPaid`, `FeesHeld`, `PoolBought`, `PoolSold`. `constructor(Config)`: the
PoolManager, `RouteCoins` and `CoinStakes` not zero and with code (`NoCode`); the PoolManager answers `extsload`;
`RouteCoins.GRADUATION` and `CoinStakes.GRADUATION` are itself and `CoinStakes.COINS` is `RouteCoins` (`NotWired`); LP
fee below 1,000,000 pips (no dynamic fee), tick spacing within v4's bounds, `OBSERVE_STEP_BPS` in (0, 10,000]
(`BadConfig`); the curve's terminal reserves can seed a pool in both token orders. Deployed at a 1% LP fee (10,000
pips), tick spacing 200 and `OBSERVE_STEP_BPS` 100. Immutables `POOL_MANAGER`, `ROUTE_COINS`, `STAKES`, `UNB`, `HOOK`,
`LP_FEE`, `TICK_SPACING`, `TICK_LOWER`, `TICK_UPPER`, `MAX_LIQUIDITY_PER_TICK`, `VIRTUAL_UNB`, `VIRTUAL_COINS`,
`OBSERVE_STEP_BPS`.

`CoinInitGuardHook` has one entry point, `beforeInitialize`, which answers only the PoolManager (`NotPoolManager`) and
refuses every pool opener but graduation (`NotGraduation`). Its address carries that one permission bit (`FLAGS`,
`1 << 13`); its constructor, `constructor(poolManager)`, refuses a zero manager (`ZeroAddress`) and reverts at any other
address (`WrongAddressFlags`). Immutables `POOL_MANAGER`, and `GRADUATION`, the contract that deployed it.

### Nothing Settlement pays vests

Nothing Settlement still pays has ever vested: the site share goes to its escrow under `escrow.wait` (R4.13, R4.14) or
to its proven wallet, and the burn share goes to the buffer. The two payments that used to vest, the contributor share
and the server share, are now staker USDC (`CoinStakes.claim`) and the `coin.split` fallback to the credited contributor
(`CoinFetch.withdraw`). Both pay at once. Whether they should be held for `claims.vest` is the owner's open question,
`open.claims-vest`.

---

## 10. Deployment

The set is deployed from one key with nothing sent between its seven creations. Every contract names the Settlement
predicted at n+6, and Settlement, deployed last, checks that each names it back (`NotWired`). A transaction sent in
between moves every later address and fails the next check.

| Nonce | Contract | Names | Checks at construction |
|---|---|---|---|
| n | `Domains` | Settlement (n+6); makes `FixedDNSSEC` | its own numbers: settlement not zero, epoch, witness fee and minority loss not zero, minority loss at most 10,000 bps, five witness fees within the deposit |
| n+1 | `RouteCoins` | `CoinBounties` (n+4), `CoinGraduation` (n+5), Settlement (n+6), the fee recipient, UNB; makes the `RouteCoin` implementation | every number in its bounds; graduation can't be checked yet, so a launch asks it (`NotSeedable`) |
| n+2 | `CoinStakes` | `CoinFetch` (n+3), Settlement; reads its bounties, graduation, supply and UNB from `RouteCoins` | `RouteCoins` names its Settlement; its fetch is neither `RouteCoins` nor the bounties; USDC has code; the default delay in bounds |
| n+3 | `CoinFetch` | Settlement, `RouteCoins`, `CoinStakes`, the UNB pool, USDC | `CoinStakes` names it as its fetch; `CoinStakes` and `RouteCoins` read the same Settlement and USDC; the pool trades this USDC against this UNB |
| n+4 | `CoinBounties` | `RouteCoins`, `CoinStakes`, Settlement, the UNB pool | `RouteCoins` and `CoinStakes` name it as their bounties; `CoinStakes` reads this `RouteCoins`; `RouteCoins` names this Settlement |
| n+5 | `CoinGraduation` | the PoolManager, `RouteCoins`, `CoinStakes`; makes `CoinInitGuardHook` at the mined salt | `RouteCoins` and `CoinStakes` name it as their graduation; the PoolManager answers `extsload`; the terminal reserves can seed a pool |
| n+6 | `LeanSettlement` | `Domains`, `CoinFetch`, `CoinStakes`, `CoinBounties`, the pool; makes `Listings` and `FailureCap` | `Domains` names it with its epoch length; the fetch, stakes, bounties and `RouteCoins` name it; the fetch names these stakes, this USDC and this pool; the stakes name this fetch and these bounties; the bounties name this pool; the coins' UNB is its UNB |

The hook's salt is mined so that `CREATE2(CoinGraduation, salt, CoinInitGuardHook(manager))` lands on an address whose
14 permission bits are exactly `beforeInitialize` (`DeployCoins.mineHookSalt`, about 2^14 tries).

**`script/DeployLean.s.sol`** is the one deployment script, for a local devnet (it inherits `DeployCoins.s.sol`, a
module with the coin set's numbers, `planCoins`, `mineHookSalt`, `check` and `noAdmin`). It refuses any chain but 31337
(Anvil, Hardhat) and 1337 (geth's dev mode), whatever else is named, because it deploys test tokens with open faucets
and a stand-in pool. It deploys, in nine transactions, the test USDC (18 decimals), the test UNB, an `UnbPool` seeded
with 1,000,000 of each, and v4-core's PoolManager from `out/v4` (run `FOUNDRY_PROFILE=v4 forge build` first); then the
seven contracts above, checking the key's nonce before each (`_expectNonce`). Afterwards it checks every link, the
hook's permission bits, that a sample coin's pool would seed, that the DNSSEC verifier's owner is zero, and that no
contract of the set answers an owner, admin, role, pause or proxy view, dispatches a function that moves such a power,
or keeps an ERC-1967 slot (`check`, `checkLean`, `noAdmin`). Its epoch is 86,400 blocks and its `escrowWait` 14.

| Environment | Required | What |
|---|---|---|
| `DOMAIN_DEPOSIT` | yes, no default | `domain.deposit`, in USDC's smallest unit |
| `DOMAIN_WITNESS_FEE` | yes, no default | `domain.witness_fee`, in USDC's smallest unit |
| `DOMAIN_MINORITY_LOSS_BPS` | yes, no default | `domain.minority_loss`, in basis points |
| `IDENTITY_REGISTRY` | no | the chain's ERC-8004 IdentityRegistry; unset, a listing names its contributor by wallet |
| `COINS_FEE_RECIPIENT` | no | who the curves' 1% trade fee accrues to (brief Q3, open); unset, the deployer |

```sh
cd unbrowse-settlement
FOUNDRY_PROFILE=v4 forge build && forge build
DOMAIN_DEPOSIT=… DOMAIN_WITNESS_FEE=… DOMAIN_MINORITY_LOSS_BPS=… \
  forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
```

**A live network** is deployed by the node, `unbrowse-node chain deploy` (`chain::deploy_as`), in the same order, on
the network's own USDC and UNB, its pool or the `V4UnbPool` adapter over UNB's v4 pool, and the PoolManager the chain
already runs. It takes the open values as flags and refuses zero; [docs/OPERATIONS.md](../docs/OPERATIONS.md) has the
steps.

---

## 11. Invariants

The invariant suites drive the contracts from handlers the way a network does and check, after every call, properties
that must always hold. `foundry.toml` sets `[fuzz] runs = 512`; suites with an inline `forge-config` say so below.

**`test/lean/Invariants.t.sol`** (`SettlementInvariants`, 18-decimal USDC, and `SettlementInvariantsSixDecimals`).
The handler deposits and withdraws, claims batches of paid and failed lines on several entries (some naming the payer
or its key as server), lets a verifier claim lines it pays itself, delists and relists, withdraws what the fetch owes,
runs burn batches, lets quiet epochs pass, trades and provides liquidity in between, and tries claims past a voucher or
a deposit. No coin is launched, so every route share is owed to its contributor (`coin.split`).

| Invariant | What must hold |
|---|---|
| `invariant_settlementHoldsNoUnb` | Settlement holds no UNB: every unit a batch buys it destroys in the same call |
| `invariant_settlementUsdcEqualsItsLiabilities` | Settlement's USDC is exactly its deposits, escrow, burn buffer and `heldRoute` |
| `invariant_heldRouteIsEveryPairsHeld` | `heldRoute` is the sum of `routeHeld` over every entry and payer |
| `invariant_aClaimDrawsExactlyItsLinesFromTheDeposit` | a claim draws exactly its lines' total from its payer's deposit |
| `invariant_poolReservesAreItsBalances` | the pool's reserves are its balances |
| `invariant_settlementLeavesThePoolNoAllowance` | neither Settlement nor the fetch leaves the pool an allowance, nor the fetch the stakes one |
| `invariant_theRouteShareIsWithdrawnExactly` | a contributor's withdrawal from the fetch pays exactly what it was owed |
| `invariant_theBurnBatchesOnceAnEpochWithinItsCap` | a batch swaps at most 0.5% of the pool's USDC, never twice in an epoch, and one that can't swap moves nothing |
| `invariant_freeFailuresAreNeverCharged` | a failed line is charged only past ρ·max(n, N) over the window |
| `invariant_everyLineSplits65To30AndTheRest` | each contributor's route share is the sum of `⌊0.65·p⌋` over its charged lines, each site's escrow the sum of `⌊0.30·p⌋`, and the burn the rest |
| `invariant_theFetchHoldsExactlyWhatItOwes` | the fetch's USDC is exactly what it owes; the stakes hold none |
| `invariant_theDeploymentHoldsEveryUsdc` | every USDC unit of the run is with Settlement, a coin contract, Domains, the pool or a wallet of the run |
| `invariant_aSpentLineNeverPaysTwice` | a line claimed again under the voucher that spent it is refused (`LineSpent`) and moves nothing |
| `invariant_noClaimPaysPastItsVoucherOrDeposit` | a claim past its voucher's cumulative or its payer's deposit is refused whole |
| `invariant_eachPayerIsOneControllerWithItsKey` | a payer and its claimed key are one controller and linked; payers no key joins stay apart |

**`test/lean/ClaimsInvariants.t.sol`** (64 runs, depth 100): claims through Settlement and the real coin set, with
coins launched, bought, staked and claimed.

| Invariant | What must hold |
|---|---|
| `invariant_settlement_holds_exactly_what_it_owes` | deposits, escrow, the burn buffer and held route shares |
| `invariant_usdc_is_conserved` | every USDC unit is with a known party |
| `invariant_every_charge_is_split_whole` | what payers paid went to the site, the burn and the route, exactly |
| `invariant_nothing_owed_exceeds_what_is_held` | the fetch holds exactly what it parks and owes; the stakes at least what holders are owed |
| `invariant_no_leg_of_the_real_set_fails` | the real coin contracts never fail inside a claim: every count, route share and note lands |
| `invariant_no_line_is_paid_twice` | no replayed line pays |

**`test/lean/DomainsInvariants.t.sol`** (64 runs, depth 150): requests, honest, false and silent witnesses, re-checks,
DNSSEC proofs, releases, locks and unlocks, and quiet epochs.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUsdcEqualsItsLiabilities` | with domain proofs in play, Settlement's USDC is still exactly what it owes, and every route share left for the fetch |
| `invariant_escrowIsWhatAccruedLessWhatWasReleased` | each domain's escrow is every site share claimed while it had no payee, less what was released |
| `invariant_witnessingTakesOnlyAnswerDepositsFromALock` | a round moves the locks by exactly the answer deposits its commits took; nothing else moves a lock but its wallet |
| `invariant_aDrawWeighsTheRequestAndEverySeatCanCommit` | every seat is drawn by its weight at the request, and every seat's lock covers its answer deposit |
| `invariant_unlockingWaitsAndPaysWhatLeaves` | no withdrawal before its wait; each pays what was leaving up to what was locked |
| `invariant_theBacklogMovesOnlyOnDnssec` | an HTTP-bound domain's escrow never falls below its backlog, and only DNSSEC releases it |
| `invariant_domainsHoldsExactlyTheOpenDeposits` | `Domains` holds exactly the locks, the open re-check deposits and the answer deposits at stake |

**`test/lean/ListingsInvariants.t.sol`** (64 runs, depth 40): `invariant_theEarliestListingShownIsCredited` (each
content is credited to the earliest listing shown, and Settlement pays its signer) and
`invariant_eachWalletEarnsOnlyWhatItWasCreditedFor` (a wallet is owed exactly the route share of the claims made while
it held the credit, and none is held back).

**The coin suites** (`test/coins/`):

| Suite | Invariants |
|---|---|
| `RouteCoinsInvariants.t.sol` | `invariant_unb_is_conserved`, `invariant_coin_supply_is_fixed`, `invariant_every_curve_can_pay_its_holders`, `invariant_the_curve_product_never_falls`, `invariant_no_stranger_lowers_anothers_holdings`, `invariant_a_sold_out_curve_holds_only_the_held_back_coins` |
| `StackInvariants.t.sol` (mock graduation) | `invariant_the_fetch_holds_only_what_it_owes`, `invariant_usdc_is_conserved`, `invariant_stakes_hold_what_they_owe_plus_dust`, `invariant_coin_supply_is_fixed_and_stakes_hold_theircoinList`, `invariant_bounties_hold_exactly_what_they_owe`, `invariant_every_curve_can_pay_its_holders`, `invariant_no_holding_falls_by_anothers_act`, `invariant_no_exit_is_lengthened_by_anothers_act` |
| `RealStackInvariants.t.sol` (every contract real, a mock Settlement) | the same, plus `invariant_the_lp_lock_is_never_withdrawn` and `invariant_nothing_leaves_but_the_strangers_own` |
| `GraduationInvariants.t.sol` | `invariant_the_locked_liquidity_never_falls`, `invariant_the_pool_keeps_at_least_the_seeded_liquidity`, `invariant_every_collected_fee_is_paid_or_held`, `invariant_no_attack_lands_and_the_record_never_falls`, `invariant_the_coin_supply_is_fixed` |

**The claim's legs** (`test/lean/ClaimLegs.t.sol`, against `HostileCoins`, a coin set that misbehaves on purpose):
`test_no_leg_failing_any_way_stops_the_claim`, `test_a_held_route_share_is_sent_on_by_anyone_once_its_leg_works`,
`testFuzz_no_gas_limit_starves_a_leg` (any gas limit either reverts whole or gives every leg all of its gas),
`test_a_claim_short_of_any_legs_floor_reverts_low_gas`,
`test_legs_that_burn_their_gas_cost_the_claim_only_their_allowances`, and
`test_no_coin_contract_can_reenter_settlement_mid_claim`.

---

## 12. Building, testing and measuring gas

Foundry 1.8.5, solc 0.8.28, `via_ir`, the optimizer at 200 runs and the `cancun` EVM ([`foundry.toml`](foundry.toml)).
v4-core's PoolManager pins solc 0.8.26 and is built alone in the `v4` profile, into `out/v4`. Build it first: the
graduation, real-stack, claims and deployment suites, `DeployLean` and both artifact scripts read it from there.

```sh
cd unbrowse-settlement
FOUNDRY_PROFILE=v4 forge build                 # v4-core's PoolManager into out/v4 (tests and devnets only)
forge build                                    # everything else (via_ir: minutes cold)
forge test                                     # every suite
forge test --match-path 'test/lean/*'          # Settlement, Listings, Domains, the pools, the claims, the deployment
forge test --match-path 'test/coins/*'         # the coin contracts
forge test --match-contract SixDecimal         # the 6-decimal reruns
forge test --match-path test/lean/Claims.t.sol --match-test test_gas -vv   # the claim gas figures
forge build --sizes
```

The fork suites in `V4UnbPool.t.sol` (`V4UnbPoolForkTest`, `SettlementOnV4ForkTest`) run against Arc mainnet's UNB pool
when `UNBROWSE_ARC_MAINNET_RPC` and its companions are set, and skip otherwise; `SettlementOnV4LocalTest` runs the same
Settlement bodies on a local v4 pool.

| Suite | Covers |
|---|---|
| `test/lean/Settlement.t.sol` (`LeanSettlementTest`, `LeanSettlementSixDecimalTest`) | every Settlement function, the split and its rounding, the free-failure cap, the burn batch and the pool's failure modes (`BrokenPool`), escrow and DNSSEC proofs against a signed test zone and ENS's real 2019 chain, and HTTP witnesses (`test_http_*`) |
| `test/lean/Claims.t.sol` | claims through the real coin set: the split buying the coin, the `coin.split` fallback, calls summed per entry and payer, checks, failed lines, the gas, and the model's `pays_report` through Settlement (`ClaimsModelTest`) |
| `test/lean/ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` | the coin calls against a hostile set, and the claim's invariants on the real set |
| `test/lean/Listings.t.sol`, `ListingsInvariants.t.sol`, `Granted.t.sol` | crediting, correction windows, identities, pins, the price parser against the old court's (`OldCourtPrice`), the node's listing vectors (`ListingVectorsTest`), and keys a wallet granted |
| `test/lean/DomainWitnesses.t.sol`, `DomainPledge.t.sol`, `DomainsInvariants.t.sol` | the witness rules, the lock and its unlock wait, weights fixed at the request, the 16-hash seed |
| `test/lean/EntryLiveness.t.sol`, `SettlementAttacks.t.sol`, `DepositWithAuthorization.t.sol`, `test/regression/*` | relisting events, a line for nothing checking nobody, EIP-3009 deposits, and a blacklisted fetch never stopping a claim |
| `test/lean/Pool.t.sol`, `V4UnbPool.t.sol` | the stand-in pool; the v4 adapter's quotes against its swaps, its gas, and Settlement on a v4 pool |
| `test/lean/Invariants.t.sol` | section 11 |
| `test/lean/DeployLean.t.sol` | the deployment: a whole run, an unplanned transaction at each step caught by the nonce check or refused by the next constructor, the open values, the admin probe, the hook salt, and the deployed set working end to end |
| `test/coins/*` | the coin contracts (`src/coins/README.md`, "Tests") |

Each `*SixDecimal*` contract inherits every test of the 18-decimal one and only overrides the decimals.

**The DNSSEC fixtures.** [`test/lean/fixtures/TestZone.sol`](test/lean/fixtures/TestZone.sol) is a test zone signed for
real with RSA/SHA-256 under a test root, written by [`script/dnssec/test-zone.py`](script/dnssec/test-zone.py) from a
fixed seed with Python's standard library only (`python3 -I script/dnssec/test-zone.py > test/lean/fixtures/TestZone.sol`,
from `unbrowse-settlement`). [`RealDnssec.sol`](test/lean/fixtures/RealDnssec.sol) is ENS's own fixture: a chain signed on
the Internet in March 2019 from the root's KSK-2017 to `_ens.ethlab.xyz`.

**Sizes** (`forge build --sizes`, runtime / initcode, in bytes; EIP-170 allows 24,576 and EIP-3860 49,152):

| Contract | Runtime | Initcode | Runtime margin |
|---|---|---|---|
| `LeanSettlement` | 16,918 | 34,137 | 7,658 |
| `Domains` | 23,430 | 37,574 | 1,146 |
| `Listings` | 10,214 | 10,435 | 14,362 |
| `FailureCap` | 3,111 | 3,252 | 21,465 |
| `FixedDNSSEC` | 8,786 | 13,257 | 15,790 |
| `RouteCoins` | 12,648 | 17,434 | 11,928 |
| `RouteCoin` | 1,981 | 2,747 | 22,595 |
| `CoinStakes` | 11,032 | 12,435 | 13,544 |
| `CoinFetch` | 8,606 | 11,118 | 15,970 |
| `CoinBounties` | 12,057 | 14,206 | 12,519 |
| `CoinGraduation` | 20,509 | 26,942 | 4,067 |
| `CoinInitGuardHook` | 506 | 715 | 24,070 |
| `UnbPool` | 6,323 | 7,419 | 18,253 |
| `V4UnbPool` | 11,358 | 13,847 | 13,218 |

`LeanSettlement` was 24,367 bytes, 209 under EIP-170, before stage B removed the bond, the withholding, the vesting and
the old shares. `Listings` and `FailureCap` are inside its initcode.

**Gas.** The claim's figures and `BATCH_GAS` are in sections 3 and 2. Two scripts in [`script/gas/`](script/gas) start
their own Anvil and print every receipt's `gasUsed`; run them from the repository root.

| Script | Chain | What it measures |
|---|---|---|
| `bash unbrowse-settlement/script/gas/settlement-gas.sh` | local Anvil on port 8599 (`PORT` overrides), base fee 20 gwei | builds both profiles, deploys the set with `DeployLean` and prints each creation's gas, then each write in the shape the node sends it: fees and roots; a deposit and an agent key; `showAndClaim` and claims with no coin (owed to the lister); a launch, a stake, claims that buy the coin, check the lister and pay earlier stake; a failed line past the cap; delist and relist; `CoinStakes.claim`, `CoinFetch.withdraw`, unstaking and withdrawals; `burnBatch`; and liquidity in and out of the pool |
| `bash unbrowse-settlement/script/gas/identity-gas.sh` | local Anvil forking Arc testnet, port 8598 | the ERC-8004 identity writes, against the real registry's code |

The fork only reads code and state from Arc testnet's public RPC; every transaction goes to the local fork.

---

## 13. How the node carries the contracts

The node doesn't compile Solidity. It embeds the forge artifacts of the contracts it deploys and calls, in
[`unbrowse-node/app/contracts/`](../unbrowse-node/app/contracts): `LeanSettlement`, `Domains`, `RouteCoins`,
`CoinStakes`, `CoinFetch`, `CoinBounties`, `CoinGraduation`, `CoinInitGuardHook` (whose creation code the hook's salt is
mined against), `UNB`, `USDC`, `UnbPool` and `V4UnbPool`. `chain/` turns each into typed bindings with alloy's `sol!`.
The PoolManager is never copied there (BUSL-1.1): a devnet deploy reads a developer's build
(`UNBROWSE_DEVNET_V4_ARTIFACT`), a live network names its chain's.

`app/contracts/runtime.json` records, for each contract a deployment is made of (the twelve above less the test
tokens, plus `Listings`, `FailureCap`, `FixedDNSSEC` and `RouteCoin`), its code's size, what to blank (its immutables
and the compiler's metadata) and the SHA-256 of the rest. From the Settlement a network file names, the node walks every
contract of the deployment as the chain names them, and refuses one whose code isn't this build's or whose links and
fixed numbers aren't what this build deploys (`chain/conform.rs`). So changing a contract's code means a new deployment;
changing a comment doesn't, since only the metadata moves.

After changing a contract, rebuild and regenerate both, in this order:

```sh
python3 unbrowse-settlement/script/artifacts.py --build          # FOUNDRY_PROFILE=v4 forge build, forge build, then copy
python3 unbrowse-settlement/script/runtime-manifest.py --build   # the same builds, then write runtime.json
```

Without `--build` each uses the build already in `out/` (and refuses to run without `out/v4`). With `--check` each
writes nothing and fails, naming every artifact whose ABI or code (metadata aside) differs from the build, or every
contract whose record doesn't match. CI's settlement job runs both checks after its tests; it must run
`FOUNDRY_PROFILE=v4 forge build` before `forge test`.

---

## 14. Not built, and open decisions

**Open for the owner:**

- **`open.claims-vest`.** Nothing vests (section 9): `CoinStakes.claim` and `CoinFetch.withdraw` pay at once. Whether
  they should hold each payment for `claims.vest` (14 epochs) is open.
- **`open.witness-backing`.** What backs a witness's pledge now that route bonds are gone. The contract uses UNB locked
  in `Domains` (`lock`, `requestUnlock`, `withdrawUnlocked`, `pledgedOf`), the brief's option (a); who qualifies as a
  witness is open with it. The challenger's share of an overturn, `REPORTER_BPS` 25%, is open alongside (spec R4.15's
  note).
- **`open.coin-fraud`.** Whether a cryptographic proof of equivocation should delist an entry without slashing, or stay
  off chain. Nothing on chain reads such a proof (`fraud.none`).
- **The trade fee's recipient (brief Q3).** The curves' 1% fee accrues by pull to one immutable address,
  `RouteCoins.FEE_RECIPIENT`. The spec says "to the platform"; who that is is the owner's. `DeployLean` defaults it to
  the deployer.
- **The seed's last block.** The proposer of a draw's sixteenth block can pick among variants of its own block
  (section 6). Closing it needs a randomness beacon or a commitment from a party other than the proposer.
- **The PoolManager's licence for the node.** v4-core's PoolManager is BUSL-1.1; it is built here only for tests and
  private devnets and the node carries no copy. Whether the node's devnet use of a developer's build, and any wider use,
  is within the licence is the owner's to confirm.
- **`FailureCap.FAIL_VALUE_BPS`.** Its 10% was set as the platform's 5% and the burn's 5% that a payer paying its own
  entry through an unlinked wallet would lose. Under 65 / 30 / 5 there is no platform share, so that reasoning no longer
  holds; the value is the owner's to revisit.
- **`open.graduation`** (whether graduation stays) and **`open.licences`** (checking every adapted Clank file's SPDX
  header before mainnet). The coin contracts' other open points are in [`src/coins/README.md`](src/coins/README.md).

**Not built:**

- Proof of personhood (R1.33), which the spec uses only for shared reputation.
- What happens to escrow never claimed (R4.16, `escrow.unclaimed`, open).
- Showing a failure whose line its server never got (R4.21): a failed line counts toward its payer's cap once claimed,
  whatever the counts say, but a server can claim only the lines its payer sends it.
- Execute prices: there are none (`execute.none`), but `Domains.setSitePolicy` still stores an `executePrice`, which
  nothing pays.
- A line signed before its contributor raised its fee is judged by the fee at the claim, so it may not count
  (docs/MONEY.md §7); raise fees with notice.
- From the 2026-11-02 audit, still open: a listing's `site` is its contributor's word on chain (D-5). Nodes don't run a
  fetched body whose call goes to another site than its listing names, so no honest payer's line pays it, but a payer
  that skips the node can. Inside `CREDIT_FINAL_EPOCHS` an earlier root still takes a content's credit (R2.18), so a
  squatter with a guessed body can take an entry in its first 7 epochs (D-3).
- From the external security review round 3 (2026-11-04): wallets the chain can't link are separate parties, so
  splitting a pledge across unlinked wallets wins seats in proportion to it; and a site that controls what each witness
  fetches can make honest witnesses the losing minority, or have a re-check overturn their binding.
- `Listings.listedPrice` reads a signature as valid now and ignores pins, so after an ERC-1271 account rotates its key,
  `listedPrice` on its pinned listing reverts `BadSignature` though the credit stands. Nothing on chain calls it.

---

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors, each with its own licence file and, for the vendored-by-hand ones, an
`UPSTREAM` naming the commit and each file's hash: forge-std (MIT or Apache-2.0), OpenZeppelin Contracts (MIT), ENS's
DNSSEC oracle (`lib/ens-contracts`, MIT), ENS's Buffer library (`lib/ensdomains-buffer`, BSD-2-Clause), Clank's curve
arithmetic (`lib/clank`, MIT), Uniswap v4-core (`lib/v4-core`: MIT for the interfaces, types and libraries the coin
contracts import; BUSL-1.1 for the PoolManager and the libraries only it uses, built only for tests and private
devnets), and solmate's `Owned` (`lib/solmate`, MIT, for the PoolManager only). `src/lean/v4/` holds v4-core's swap math,
vendored under MIT ([`src/lean/v4/LICENSE`](src/lean/v4/LICENSE)).
