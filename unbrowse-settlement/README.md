# Unbrowse Settlement

The contracts that settle paid route calls in USDC. A payer deposits USDC and grants agent keys. A key signs running
vouchers off chain over the receipt lines of the calls it pays for, and whoever holds a passed line claims it on chain
with the voucher and a Merkle proof, paid from the payer's deposit at once. Each claimed line splits 65 / 30 / 5: the
route's share flows into the entry's route coin, the site's share goes to its domain's escrow (or to the wallet that
domain has proven), and the burn's share joins a buffer that buys UNB and burns it, at most once an epoch. Domains are
proven by DNSSEC alone: a site without it keeps its share in escrow until it signs its zone and claims. Each entry's
route coin is a fixed-supply ERC-20 on a bonding curve against UNB that holds its whole supply and never sells out,
staked by its holders, bought for payers by their own claimed lines, and offered as bounties.

No contract of the set (Settlement with its `Listings`, `Domains` with its DNSSEC verifier, the pool
adapters and the coin contracts) has an owner, an admin, a pause or an upgrade path. Every address and number is fixed
at construction (R10.3, R1.10), and the wiring is checked there too: each contract deployed after another checks that
it is named back. Changing any of it is a new deployment that peers move to by choice. The only owners in this package
are the two test tokens', whose one power is their faucet; they are deployed only where a network has no token of its
own.

This file is the reference for the whole set: what each contract holds, every external function and who may call it,
its events, its constructor and its bounds; how a claim runs; how the set is deployed; what the test suites prove; and
how to build, test and measure gas. The route-coin contracts have their own full reference, with the function tables,
the audit tables and where they depart from the spec, in [`src/coins/README.md`](src/coins/README.md); section 9 here
summarises them. [MIGRATION.md](MIGRATION.md) records what stage B removed (the bond, route stakes, the fraud court, the
old bounties and the domain witnesses) and what a node must change.

Where the money goes from a node's side is in [docs/MONEY.md](../docs/MONEY.md); how a network is deployed is in
[docs/OPERATIONS.md](../docs/OPERATIONS.md); how the contracts fit the whole system is in
[docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md). Rules are cited by their identifiers in the protocol spec
(`protocol/spec/`, `protocol/params.toml`).

- [1. The contracts](#1-the-contracts)
- [2. LeanSettlement](#2-leansettlement)
- [3. The claim, step by step](#3-the-claim-step-by-step)
- [4. Listings and ListingTerms](#4-listings-and-listingterms)
- [5. Failed lines](#5-failed-lines)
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
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, agent keys and vouchers, claims and the 65 / 30 / 5 split, entries and listing roots, each domain's escrow, the burn buffer and its batch, route shares held after a failed coin call | the deployer, last of the set (nonce n+5) |
| `Listings` | [`src/lean/Listings.sol`](src/lean/Listings.sol), with the library [`src/lean/ListingTerms.sol`](src/lean/ListingTerms.sol) | signed listings shown at first claim: checks each against its contributor's identity and its place in a posted root, and credits its content to the earliest shown ([docs/LISTINGS.md](../docs/LISTINGS.md)); the only way an entry is listed | `LeanSettlement`'s constructor |
| `Domains` | [`src/lean/Domains.sol`](src/lean/Domains.sol) | DNSSEC proofs (R4.14), the escrow's one release, site policy (R4.17) | the deployer, first of the set (nonce n), naming Settlement |
| `FixedDNSSEC` | [`src/lean/dnssec/FixedDNSSEC.sol`](src/lean/dnssec/FixedDNSSEC.sol) | ENS's DNSSEC oracle with its algorithms fixed and no owner; reads the wallet a proven record names | `Domains`' constructor; its own constructor makes ENS's two algorithm contracts and its digest contract |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the eight calls made of a UNB/USDC pool | an interface |
| `IUnbPoolMean` | [`src/coins/IUnbPoolMean.sol`](src/coins/IUnbPoolMean.sol) | the pool's mean quote, `meanQuoteUnbOut`, which `CoinBounties` requires | an interface |
| `UnbPool` | [`src/lean/Pool.sol`](src/lean/Pool.sol) | a stand-in constant-product UNB/USDC pool with a 4% fee | `DeployLean` on a devnet; the node unless the network names a pool |
| `V4UnbPool` | [`src/lean/V4UnbPool.sol`](src/lean/V4UnbPool.sol) | `IUnbPool` and `IUnbPoolMean` over UNB's own pool on Uniswap v4 (section 7) | the node, over the v4 pool the network file names |
| `Twap` | [`src/lean/Twap.sol`](src/lean/Twap.sol) | a library: the price averaged over a window of blocks | inlined into `UnbPool` and `V4UnbPool` |
| `UNB` | [`src/lean/UNB.sol`](src/lean/UNB.sol) | a test UNB with an owner-only faucet | `DeployLean`; the node unless the network names a UNB |
| `USDC` | [`src/lean/USDC.sol`](src/lean/USDC.sol) | a devnet USDC with an owner-only faucet, its decimals set at deploy, and EIP-3009 `receiveWithAuthorization` | `DeployLean`; the node unless the network names a USDC |
| `RouteCoins` | [`src/coins/RouteCoins.sol`](src/coins/RouteCoins.sol) | the factory and every coin's curve | the deployer (nonce n+1) |
| `RouteCoin` | [`src/coins/RouteCoin.sol`](src/coins/RouteCoin.sol) | one entry's coin: OpenZeppelin `ERC20`, cloned per entry | the implementation by `RouteCoins`' constructor; each coin as a clone by `launch` |
| `CoinStakes` | [`src/coins/CoinStakes.sol`](src/coins/CoinStakes.sol) | staked coins in lots, checks, and what stake is paid | the deployer (nonce n+2) |
| `CoinFetch` | [`src/coins/CoinFetch.sol`](src/coins/CoinFetch.sol) | what a claimed line's route share does: pays earlier stake, then buys the coin for the payer | the deployer (nonce n+3) |
| `CoinBounties` | [`src/coins/CoinBounties.sol`](src/coins/CoinBounties.sol) | bounties as limit orders, released by the poster's confirmation or by use | the deployer (nonce n+4) |
| `CoinMath` | [`src/coins/CoinMath.sol`](src/coins/CoinMath.sol) | a library: the curve's arithmetic, Clank's quotes fed the deployment's numbers | inlined into `RouteCoins` and `CoinBounties` |
| `CoinMarks` | [`src/coins/CoinMarks.sol`](src/coins/CoinMarks.sol) | a library: a coin's settled price, the price at the end of the block two before this one | inlined into `RouteCoins` |
| `ICoins` | [`src/coins/ICoins.sol`](src/coins/ICoins.sol) | the coin interfaces, and `ICoinSettlement`, the Settlement views the coin contracts read | interfaces |

The deployer is `script/DeployLean.s.sol` on a local devnet and `unbrowse-node chain deploy` on a network (section 10).

```mermaid
flowchart LR
    payer["Payer and its agent keys"] -->|"deposit, authorizeAgent, requestWithdraw"| S["LeanSettlement"]
    node["Any submitter"] -->|"claimBatch, burnBatch, sendHeld"| S
    node -->|"showAndClaim, show, correctCredit"| L["Listings<br/>(made by Settlement)"]
    L -->|"creditEntry, claimBatch"| S
    S -->|"payee (view)"| D["Domains"]
    D -->|"payEscrow"| S
    D -->|"walletOf"| X["FixedDNSSEC<br/>(made by Domains)"]
    S -->|"1. onCountingLine"| B["CoinBounties"]
    S -->|"2. USDC, then onLine"| FE["CoinFetch"]
    S -->|"3. noteLine"| ST["CoinStakes"]
    FE -->|"payHolders, stakeFor"| ST
    FE -->|"USDC for UNB"| P["UNB/USDC pool<br/>(IUnbPool)"]
    FE -->|"buy"| RC["RouteCoins"]
    S -->|"burnBatch: USDC for UNB"| P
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
| (derived) | the route leg's gas (private) | `fetch.FETCH_GAS() + FETCH_GAS / 16 + ROUTE_OVERHEAD`: 2,093,750 at the deployed `FETCH_GAS` of 1,500,000 |
| (derived) | the gas unit (private) | `10^(18 − usdc.decimals())`: what turns gas counted in 18 decimals into USDC's own units |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in epochs `e` and `e + 1` |
| split (private) | 65 / 30, and the remainder | `⌊0.65·p⌋` to the route (`fees.contributor`), `⌊0.30·p⌋` to the site (`fees.website`), the rest to the burn (`fees.burn`); `fees.server` and `fees.platform` are zero (R4.1, `decide.one-part-to-stake`) |
| `COUNT_GAS` | 300,000 | the gas `CoinBounties.onCountingLine` gets for one entry and payer |
| `NOTE_GAS` | 1,400,000 | the gas `CoinStakes.noteLine` gets for one line: twice the dearest note measured (audit round 3 L-1) |
| `ROUTE_OVERHEAD` | 500,000 | what the route leg gets beyond the fetch's own buy allowance |
| `BATCH_GAS` (private) | 450,000 | the gas a `burnBatch` caller is repaid for, whatever it used |
| `BATCH_MARGIN_BPS` (private) | 1,000 (10%) | the margin over that gas (`fees.batch_margin`, R4.6) |
| `BURN_BATCH_BPS` (private) | 50 (0.5%) | the most of the pool's USDC reserve one batch swaps (`fees.burn_batch_max_share`) |
| `MAX_IMPACT_BPS` (private) | 100 (1%) | the most a swap's own size may cost it against a sliver of it on the same reserves |
| `IMPACT_PROBE` (private) | 100 | the sliver is the swap divided by this, and at least one unit |
| `BURN` (private) | `0x…dEaD` | where bought UNB goes when the token can't burn it |
| `VOUCHER_TYPEHASH` | `Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)` | what an agent key signs |

`BATCH_GAS` is a little over what one batch takes with every account cold, the transaction's own 21,000 included:
401,656 through the v4 adapter and 327,547 through the stand-in pool (`Settlement.t.sol:
test_burnBatchRepaysItsCallerGasPlusTheMargin`, which asserts it stays under 450,000). The v4 figure was measured on a
v4 pool built locally (`V4UnbPool.t.sol: test_aBurnBatchsGasThroughThePool`), a suite that now runs only on a fork of
the network UNB trades on. The earlier 250,000 was measured on a warm pool and under-repaid the caller of a batch sent
as its own transaction.

### State

| State | What it holds |
|---|---|
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never granted), `expiry` (a block number, zero for none), `revoked`, `revokedAt` (the revoking epoch + 1), `used` (the key has signed a voucher of the payer's that was claimed) |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-grant lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `_up`, `_below` | the controller sets: a union-find over every claimed (payer, key) pair, joined by size |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)`, so two payers' identical lines never collide |
| `_entries[entryId]` | `contributor`, `live`, `used` (the content's credit window is open: `Listings.creditPaid` answered so, and Settlement stops asking), `domainHash`, and its price: `price` from epoch `priceFrom`, `prior` from `priorFrom`, `oldest` before that (`priceAt`) |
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
| `depositWithPermit(owner, amount, nonce, deadline, sig)` | anyone | `deposit` for `owner`, pulled through Permit2 (`arc.permit2`) under `owner`'s signature bound to its account and the amount; credited only once exactly `amount` arrived (audit K2-1). One Permit2 nonce space per owner is shared by every `...WithPermit` function; anyone may submit the signature, up to its deadline (audit K2-4, K2-5) |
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

**Entries, prices and listing roots**

| Function | Who may call | What it does |
|---|---|---|
| `delistEntry(entryId)` | the entry's contributor | takes the entry out of the live set (`NotContributor`, `EntryNotLive`). Lines already signed stay claimable |
| `relistEntry(entryId)` | the entry's contributor | puts its delisted entry back in the live set (R2.16); reverts `EntryNotLive` when the entry is already live |
| `creditEntry(entryId, contributor, domainHash, price)` | `Listings` only | credits an entry to the contributor of the earliest listing shown for its content, for the site that listing names, at the price its signed terms list. A first credit prices every epoch; a move to another contributor prices it from the next epoch, and this epoch and the last at the lower of the two (audit K1 F1). A new contributor takes it live; the contributor already holding it keeps it as it was, live or delisted |
| `repriceEntry(entryId, price, lower)` | `Listings` only | the entry's price from the next epoch; this epoch and the last keep theirs (`lower` false, `Listings.relist`) or take the lower of theirs and `price` (`lower`, a newer version shown) (`UnknownEntry`) |
| `postRoot(root)` | anyone | records the block a listing root was first posted in (R2.17); posting it again keeps the first block (`ZeroRoot` for zero). No bond and no fee |
| `entry(entryId)` | view | contributor, domain hash, the price for a voucher of this epoch, live. The coin contracts read this (`ICoinSettlement.entry`) |
| `priceAt(entryId, epoch)` | view | the price a voucher of `epoch` is held to: a passed line counts only when it pays at least this, and at least one unit (R4.33). A voucher's epoch is its payer's word, so a raise listed for N+1 binds a payer acting against it from N+2 (audit K1 F2) |
| `rootBlock(root)` | view | the first block, or zero |
| `escrow(domainHash)`, `spentLine(key)` | view | the public mappings above |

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
| `payEscrow(domainHash, to, amount)` | `Domains` only | pays `amount` of a domain's escrow to `to`: the one way escrow leaves (`Domains.releaseEscrow`, R4.14) |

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
| `EntryPriced(entryId, price, from)` | `creditEntry` and `repriceEntry`: the price from epoch `from` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always zero |
| `EntryRelisted(entryId, contributor)` | `relistEntry` |
| `RootPosted(root, poster, blockNumber)` | a root's first post |
| `Claimed(payer, agent, entryId, amount, index, passed)` | each passed line claimed, so `passed` is always true. A failed line emits none |
| `BurnBuffered(usdc, buffer)` | a claim call added its burn shares to the buffer (once per call) |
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
when it passed, paid more than nothing, paid at least the entry's price for the voucher's epoch (`priceAt`), and was paid by a payer not of
its contributor's party (`controllerOf(payer) != controllerOf(contributor)`). A line the contributor's own party paid
moves money between one party's pockets (R6.38): it is paid and split like any line, but counts for nothing. It checks
nobody, adds no bounty use and nothing towards the credit window (`SelfPaidUse.t.sol`).

**3. A failed line** (`decide.failed-fetch-always-free`, section 5). A passed line is always paid. A failed line is
spent and pays nobody, whatever share of its payer's lines fail: nothing leaves the deposit or the key's cap, no site,
burn or route share is owed, and no `Claimed` is emitted. It is still noted in step 6, which records nothing for
it: the chain keeps no failure record.

**4. The payment.** The stream's total must stay within `voucher.cumulative` (`OverCumulative`) and the key's cap for
that epoch (`OverCap`). The whole deposit backs signed vouchers, pending withdrawals included (`InsufficientDeposit`);
the line is drawn from it and pending is clamped to what is left.

**5. The split** (R4.1, R4.2). Of a line of price `p`:

| Share | Amount | Where |
|---|---|---|
| site | `⌊0.30·p⌋` | to the wallet `Domains.payee(domainHash)` names, once its DNSSEC proof's wait is over (R4.14); otherwise, or when the share is zero, or when the transfer fails, to `escrow[domainHash]` (R4.13). No site can stop a claim |
| route | `⌊0.65·p⌋` | owed to the entry's coin, summed per entry and payer and sent in step 6 (`coin.fetch-pays`, `coin.split`) |
| burn | `p − site − route` | to the burn buffer, once per call (R4.6) |

The burn takes the remainder, so the three always sum to `p`, the burn is at least `0.05·p` (the floors only ever leave
it more), and any positive price burns at least one unit (`testFuzz_the_split_conserves_and_burns_at_least_a_twentieth`,
`testFuzz_theSplitConserves`). A counting line adds its price to its content's paid use (`Listings.creditPaid`), until
that reaches `CREDIT_OPEN_USDC`, 5 whole USDC, and opens the credit's correction window, if a correction hasn't opened
it already (R2.18, section 4). The line's `Claimed` event is emitted.

**6. The coin calls.** Only once every line of the call has settled its own books (spent, debited, site paid or
escrowed, burn buffered) does Settlement call the coin contracts, in this order:

1. For each entry and payer of the call, in the order they first appear, the summed price of its counting lines:
   `CoinBounties.onCountingLine(entryId, payer, usdc)` with `COUNT_GAS` (`coin.bounty-by-use`).
2. For the same entry and payer, its summed route shares: `sendRoute`, a self-call that transfers the USDC to
   `CoinFetch` and calls `CoinFetch.onLine(entryId, payer, usdc)`, with the route leg's gas. The fetch pays earlier
   checked stake its part of the fixed supply in USDC (`coin.fetch-pays`), then swaps the rest to UNB and buys the
   entry's coin for the payer, staked for it (`coin.fetch-buys`, `coin.fetch-stakes`); with no coin yet, or a part too
   small to buy anything, the share is owed to the credited contributor (`coin.split`).
3. For every line, failed ones included: `CoinStakes.noteLine(entryId, payer, server, epoch, passed, counting)` with
   `NOTE_GAS`, where `server` is the line's first holder, or the payer when it names none (`coin.check`,
   `rank.counted-stake`).

Each call into the coin contracts is made from one internal function, so a change to a coin interface touches one
place in Settlement: `_countUse` (`onCountingLine`), `_payRoute` and `sendRoute` (`onLine`), and `_noteLine`
(`noteLine`).

**The rule every call follows.** Before each call Settlement requires `gasleft() ≥ g + g/32`, where `g` is the call's
allowance, or the whole claim reverts `LowGas`. The call is then sent with exactly `g`, which EIP-150's 1/64 holdback
always leaves room for. So nobody can send a claim that starves a call to change what it does, and a gas estimate, which
finds the least gas that succeeds, always covers every call in full. Whatever the call does with its gas (succeeds,
reverts, burns all of it, returns a large payload), the claim stands: the failure is caught and reported (`LegFailed`).
A route share whose call failed waits in Settlement (`routeHeld`, `heldRoute`) for anyone to send on with `sendHeld`.
With the deployed `FETCH_GAS` the floors are 309,375 (count), 2,159,179 (route) and 1,443,750 (note). Inside the route
leg, `CoinFetch` starts its swap and buy only with `FETCH_GAS + FETCH_GAS/32 + PARK_GAS` (1,576,875) left, or reverts
`LowGas` and the share waits in `routeHeld`; the leg's 2,093,750 leaves the rest for the transfer, the payout to earlier
stake and the call's own work (`invariant_no_leg_of_the_real_set_fails`).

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
21,000 or its calldata, with the least gas limit one line, and two lines on two entries, succeed at in the same test
(`ClaimLegs.t.sol: test_a_claim_short_of_any_legs_floor_reverts_low_gas` shows that one unit below the least limit is
`LowGas`, never a starved leg):

| What | Gas |
|---|---:|
| the call | 227,359 |
| each line | 55,160 |
| each entry and payer it pays | 264,695 |
| least gas limit, one line | 2,329,070 |
| least gas limit, two lines on two entries | 2,642,675 |
| least gas limit, one line, against `HostileCoins` with every leg well behaved | 2,467,124 |

The least limit is far above what a claim uses, because each coin call's floor must be available when it is reached,
the route leg's 2,159,179 above all. The node sends a claim at its estimate plus a margin.

---

## 4. Listings and ListingTerms

`Listings` learns a listing when someone shows it: the listing, its contributor's signature, and its place in a posted
root. It credits the listing's content to the contributor of the earliest listing shown (R2.18) and tells Settlement,
which pays that contributor from then on. Settlement makes it in its constructor and is the only contract it credits.

**What it holds.** For each entry, where its credited listing sits (`_place`: the root's block, the leaf's index, and
the epoch its correction window opened), the paid use counted towards opening that window (`paidUse`), and the
signatures pinned for wallets with code (`pinned`). No tokens.

**Constructor and immutables.** `constructor(settlement, identity)`, called only by Settlement's constructor.
`settlement`, and `identity`, the ERC-8004 IdentityRegistry whose owners sign listings (zero on a chain with none,
where a listing names its wallet as `0x` and forty hex digits). Constants: `LISTING_TYPEHASH`, `MAX_DEPTH` 24 (a root
of at most sixteen million leaves), `CREDIT_FINAL_EPOCHS` 7, `CREDIT_OPEN_USDC` 5 (whole USDC).

A listing is `Listing { routeId, site, contentId, agentId, version, supersedes, terms }`, signed as EIP-712 typed data
under Settlement's own domain, so its signature holds for one deployment on one chain. Its entry id is
`keccak256("unbrowse/content/" ‖ contentId)` (`entryIdOf`), and that is also its coin's key (`coin.per-entry`). Roots
are positional Merkle trees: a leaf's index is the path its proof takes. The earliest listing is the one in the root
posted at the lowest block, ties broken by the leaf's index.

| Function | Who may call | What it does |
|---|---|---|
| `show(shown, terms)` | anyone | shows listings; each content is credited to its listing when it is the earliest shown so far and the credit isn't final, at the price its terms list. `terms` has one entry per listing (`LengthMismatch`), the canonical bytes its signed `terms` hash commits to (`BadTerms` otherwise). A listing no earlier than the credited one changes nothing and isn't checked, unless it is a newer version of the credited contributor's own, which prices the entry anew |
| `correctCredit(shown, terms)` | anyone | moves a content's credit to an earlier listing of it, within `CREDIT_FINAL_EPOCHS` of its window opening (`NotEarlier`, `NotCredited`). Later claims pay the new contributor, at the listing's price from the next epoch; claims made stay paid |
| `showAndClaim(shown, terms, vs, agentSigs, lines, proofs)` | anyone | `show`, then `LeanSettlement.claimBatch`, in one transaction. `terms` as in `show`: one entry per listing shown (`LengthMismatch`), each the listing's own signed terms, so junk terms revert the whole call (`BadTerms`) |
| `relist(shown, terms)` | anyone | prices a credited entry anew from a newer listing of it by its contributor, from the next epoch; this epoch and the last keep theirs (`NotCredited`, `NotNewer`, `NotPosted`, `BadProof`, `NotContributor`, `NotThisEntry`, `BadTerms`) |
| `creditPaid(entryId, amount)` | Settlement only (`NotCredited`) | adds a counting line's `amount` to the content's `paidUse` while its window is shut, and opens the window once that reaches `CREDIT_OPEN_USDC` whole USDC; returns whether the window is open, which Settlement keeps as the entry's `used` |
| `pin(wallet, digest, sig)` | anyone | records that `sig` over `digest` is `wallet`'s now (`BadSignature` otherwise), so a smart account's listing stays its own after it rotates its key |
| `placeOf(entryId)` | view | contributor, root block and leaf of the credited listing |
| `entryIdOf(contentId)`, `digest(listing)`, `leafOf(digest)`, `rootOf(leaf, index, proof)` | view or pure | what a listing is on chain: its entry id, the digest its contributor signs, its leaf (hashed twice), the root a positional proof climbs to |
| `walletOf(agentId)` | view | the wallet that speaks for an identity: its registry owner now, or the address itself on a chain with no registry (`BadIdentity`) |
| `signedFor(wallet, digest, sig)`, `pinKey(wallet, digest, sig)` | view, pure | whether a signature is the wallet's own (an EOA's with low `s`, or ERC-1271 for a wallet with code; never a key it granted, issue #184), and the key a pin is kept under |
| `listedPrice(entryId, listing, sig, terms)` | view | the price an entry's own signed listing lists, read from its terms in full (`NotThisEntry`, `BadTerms`, `BadSignature`). Nothing on chain calls it |
| `versionOf(entryId)` | view | the version of its contributor's listing the entry's price was last read from |
| `priceOf(terms)` | pure | the price canonical terms list, in USDC's smallest unit (`BadTerms` when they list none) |
| `paidUse(entryId)`, `pinned(key)` | view | |

Every listing must name the site its route calls (`skills.none`): one that names none is refused (`NoSite`), and its
site's canonical form keys the entry's escrow. A credited listing of a wallet with code is pinned as it is credited.

**The credit window** (R2.18). A content's credit goes final `CREDIT_FINAL_EPOCHS` after its window opens; until then
an earlier listing of it takes the credit back (`correctCredit`). The window opens when a contest first moves the credit,
or once counting lines (section 3: passed, at least the entry's price for the voucher's epoch, paid by a payer not of the contributor's
party) have paid `CREDIT_OPEN_USDC`, 5 whole USDC, for the content, however they were claimed. A `show` opens nothing,
since it costs nothing. The sum is the protocol's, not the entry's price: a copier that listed its own price at one unit
and paid it from a second wallet would otherwise start its own clock for almost nothing (Argus M21,
`test_aCopiersOwnFeeFloorNeverStartsItsCreditClock`). A copier can still pay the 5 USDC itself through a wallet the
chain can't link. Under 65 / 30 / 5 the route's 65% comes back to the copier's side (to its coin's stakers, or to it
while the entry has no coin), so the 5 USDC costs it the 30% site share and the 5% burn, about 1.75 USDC, or only the
burn, about 0.25 USDC, if it also holds the site's wallet. The original's node then has `CREDIT_FINAL_EPOCHS` to
contest. Whether that price is enough is open for the owner (section 14).

Events: `Credited(entryId, contributor, root, rootBlock, leaf, previous)`, the chain's registry of entries;
`Pinned(wallet, digest)`; `Relisted(entryId, contributor, version, price)`.

`ListingTerms` is an internal library compiled into `Listings`, moved unchanged from the retired fraud court:
`signedFor` (OpenZeppelin `SignatureChecker`), `pinKey` (`keccak256(abi.encode(wallet, digest, keccak256(sig)))`) and
`price`, which reads `{"description":"…","price":{"amount":"<digits>","currency":"USDC",…},…}` from the canonical JSON
the node signs: digits only, no leading zero, at most 38 of them.

---

## 5. Failed lines

A failed line costs its payer nothing, whatever share of its lines fail (`decide.failed-fetch-always-free`, the owner's
decision of 12 Nov 2026). Settlement charges no failed line and keeps no count of failures: it marks the line spent,
pays nobody, and notes it (section 3). A voucher's `lines` and `passedLines` are the payer's own signed counts; the
contract reads neither, and a server may judge the payer by them against the lines it holds.

**The cost, accepted.** The payer signs pass or fail itself. A payer that signs "failed" for every fetch keeps every
body unpaid, and nothing on chain bounds it (`attack.fail-keep-body`). A server is paid nothing for a failed fetch, and
may stop serving a payer from what it saw itself. That is each server's own choice, with no record on chain to read.

---

## 6. Domains and FixedDNSSEC

`Domains` keeps who a domain's escrow and site powers belong to. A domain is bound by a DNSSEC proof and by nothing
else. Settlement holds the escrow and pays the site share wherever `payee` says. It has no owner and no admin. It is a
contract of its own because Settlement had no room for it under EIP-170.

**A site without DNSSEC.** Its domain can't be proven, so `payee` names nobody and every site share of its routes
accrues in its escrow (`invariant_aDomainWithoutDnssecOnlyAccrues`,
`test_escrow_aDomainWithoutDnssecCannotBeProvenAndItsShareWaits`). To claim, its owner signs its zone with DNSSEC and
publishes the TXT record below; `escrowWait` epochs after the proof, the whole escrow is released to the wallet it
names. Domains were once also provable by drawn HTTP witnesses; the owner removed them on 11 November 2026, and
[MIGRATION.md](MIGRATION.md) lists what went.

**What it holds.** Each domain's wallet, the epoch of the proof that named it and that proof's signature inception;
each domain's site policy. No tokens: escrow is Settlement's.

### Constructor, immutables and constants

`constructor(settlement, anchors, escrowWait, epochBlocks)`. It makes `FixedDNSSEC` on `anchors`.

| Argument | Immutable | Bound | Deployed with |
|---|---|---|---|
| `settlement` | `settlement` | not zero (`ZeroAddress`); Settlement checks it is named | the address Settlement will have |
| `anchors` | (in `dnssec`) | | the IANA root's DS records, KSK-2017 (20326) and KSK-2024 (38696) |
| `escrowWait` | `escrowWait` | | 14 epochs (`escrow.wait`) |
| `epochBlocks` | `epochBlocks` | not zero (`ZeroAmount`); Settlement checks it is its own | 24 hours of the chain's blocks |
| (made here) | `dnssec` | | `new FixedDNSSEC(anchors)` |

One constant: `HOSTS_MAX`, 64 (`routes.site_hosts_max`).

### The proof (R4.14)

`claimEscrow(domain, proof)`, by anyone. The proof is `abi.encode` of the `RRSetWithSignature[]` ENS's `verifyRRSet`
takes: the signed record sets from the root's DNSKEY set down to a TXT set at `_unbrowse.<domain>`, one string of which
is `wallet=0x` and the wallet's 40 hex digits, either case. Every record in the set must be at that name, of type TXT
and class IN, and two different wallets in it are refused. The name proven is the one claimed, exactly: each host under
a domain proves its own.

- A first proof names the domain's wallet, and its wait starts (`DomainProven`).
- A proof naming another wallet replaces it only when its signature's inception is later, in DNSSEC's serial-number
  order (`StaleProof` otherwise). Its wait starts again, and the old wallet's site policy is cleared.
- A later proof of the same wallet only moves the inception on: it restarts nothing and keeps the policy.

**What `escrow.wait` is now.** `escrowWait` epochs counted from the proof that named the current wallet. Until they
pass, `payee` names nobody, so the site share accrues in escrow, and `releaseEscrow` refuses (`TooEarly`). From then on
`releaseEscrow`, by anyone, pays the wallet the whole escrow (`DomainUnproven`, `ZeroAmount`), and each claim pays the
site share straight to it. A wallet the transfer can't reach (one its token issuer blocks) leaves the share in escrow,
so no site can stop a claim (Settlement, section 3).

**`FixedDNSSEC`** is ENS's `DNSSECImpl` (vendored unchanged in `lib/ens-contracts`, see its `UPSTREAM`), made by
`Domains`' constructor with RSA/SHA-256 (algorithm 8), ECDSA P-256/SHA-256 (algorithm 13) and the SHA-256 DS digest
(digest 2), after which it sets its owner to zero, so no one can add, swap or remove an algorithm. SHA-1 is left out
(RFC 8624). Algorithm 13 uses the P-256 precompile at `0x100` (EIP-7951); on a chain without it, a zone signed only with
algorithm 13 can't prove a domain. Its functions: `walletOf(name, proof)` (the wallet and the signature's inception),
`canonicalDomain(domain)` (ASCII lower case without a trailing dot; letters, digits, `-` and `_` in non-empty labels; at
most 253 bytes), and ENS's own `verifyRRSet`, `anchors()`, and `owner()`, which answers zero.

### Functions

| Function | Who may call | What it does |
|---|---|---|
| `claimEscrow(domain, proof)` | anyone | proves the domain's wallet (above) |
| `releaseEscrow(domain)` | anyone | pays the proven wallet the whole escrow once the wait has passed (`DomainUnproven`, `TooEarly`, `ZeroAmount`) |
| `setSitePolicy(domain, floor, delisted, hosts)` | the proven wallet only (`NotTheOwner`), from its proof on | stores a floor on the price of the domain's routes, a delisting, and up to `HOSTS_MAX` hosts its routes call (R2.27 (b)): each an exact host in lowercase ASCII, optionally with a path prefix that starts with `/`, never `*` (`BadHost`). Clients honour it (R4.17) |
| `payee(domainHash)` | view | the wallet Settlement pays the site share to: the proven wallet once its wait has passed, else zero |
| `siteOf(domain)` | view | the wallet, the epoch its escrow is released from, and the proof's inception; zeros for a domain not proven |
| `policyOf(domain)` | view | the floor, delisting and hosts |
| `epoch()` | view | `block.number / epochBlocks` |

The other public getters are the immutables and `HOSTS_MAX`.

| Event | When |
|---|---|
| `DomainProven(domainHash, domain, wallet, releaseAt)` | `claimEscrow` naming a wallet the domain didn't have |
| `EscrowClaimed(domainHash, owner, amount)` | `releaseEscrow` |
| `SitePolicySet(domainHash, floor, delisted, hosts)` | `setSitePolicy` |

Errors: `DomainUnproven`, `TooEarly`, `ZeroAmount`, `ZeroAddress`, `StaleProof`, `NotTheOwner`, `BadHost`.

---

## 7. The UNB/USDC pool: IUnbPool, UnbPool, V4UnbPool, Twap

Every swap the contracts make of USDC for UNB goes through the one pool named at construction (R9.27): the burn batch's
and the fetch's. They only ever buy UNB with an exact amount of USDC.

**`IUnbPool`**: `usdc()`, `unb()`, `reserveUsdc()`, `quoteUnbOut(usdcIn)`, `quoteUsdcIn(unbOut)`,
`steadyReserveUsdc()`, `steadyQuoteUnbOut(usdcIn)`, `swapUsdcForUnb(usdcIn, minUnbOut, to)`. Settlement sizes and
guards its swap with the steady views; `CoinFetch` buys at no less than `steadyQuoteUnbOut` and reads `quoteUnbOut`
only to tell a part too small to buy from an unsteady pool. `steadyQuoteUnbOut` is zero when the price now gives a
buyer of UNB less than the pool's mean over its window by more than its `MAX_DRIFT_BPS`, or when there is no mean yet;
`steadyReserveUsdc` is the reserve as it stood in an earlier block, or now if that is less. So a transaction that moves
the pool first can neither push the price the contracts buy at nor raise how much they buy.

Both pools here also answer **`meanQuoteUnbOut(usdcIn)`** (`IUnbPoolMean`, outside `IUnbPool`): the UNB `usdcIn`
buys at the pool's mean price over its window, with no fee and no price impact, and zero while there is no mean.
`UnbPool` computes it as `usdcIn · meanPrice() / 2^64` and `V4UnbPool` as `usdcIn · meanPrice() / 2^96`, each in its
own fixed point. `CoinBounties` values a bounty's release by use at the lower of the steady quote and this mean
(audit round 2 M-1), and its constructor, like `DeployCoins.validate`, refuses a pool that can't answer it.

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
| `quoteUnbOut`, `quoteUsdcIn`, `quoteUsdcOut`, `steadyQuoteUnbOut`, `steadyReserveUsdc`, `meanPrice`, `meanQuoteUnbOut`, `startOfBlock`, `reserveUsdc`, `reserveUnb`, `usdc`, `unb` | view | |

Events: `LiquidityAdded(provider, to, usdcIn, unbIn, shares)`, `LiquidityRemoved(provider, to, usdcOut, unbOut,
shares)`, `Swapped(trader, to, usdcForUnb, amountIn, amountOut)`, and the share token's.

**`V4UnbPool`**, `IUnbPool` over UNB's own UNB/USDC pool in the chain's Uniswap v4 PoolManager (`arc.unb`). The swap
runs through the manager's `unlock`; the quotes step v4's own swap math (`src/lean/v4/`, vendored from v4-core under
MIT) over the pool's ticks, read with `extsload`, so a quote is what the swap pays at the same state. It holds nothing
between calls.

`constructor(manager, key, usdc, inFeeBps, lpFee)`: `manager` and `usdc` not zero, neither currency zero
(`ZeroAddress`); one currency is `usdc` (`NotInPool`); `inFeeBps` below 10,000 and `lpFee` below 1,000,000 pips
(`FeeTooHigh`); the key names an initialised pool (`NotInPool`). Immutables `manager`, `poolId`, `inFeeBps` (the share
of a buy's USDC UNB's pool takes before the swap, rounded up) and `lpFee` (the fee the swap runs at, in pips).
Constants `MAX_DRIFT_BPS` 100, `WINDOW_BLOCKS` 900, `SAMPLE_BLOCKS` 112 (an eighth of the window).

| Function | Who may call | What it does |
|---|---|---|
| `swapUsdcForUnb(usdcIn, minUnbOut, to)` | anyone | exact USDC in, through `unlock`; the swap must take all of it (`PartialFill`) |
| `unlockCallback(data)` | the PoolManager only (`NotManager`) | the swap inside the unlock |
| `poke()` | anyone | samples the pool's price and liquidity; a swap does too, and the node pokes when `sampleDue` |
| `quoteUnbOut`, `quoteUsdcIn`, `steadyQuoteUnbOut`, `steadyReserveUsdc`, `reserveUsdc` (the depth `L·√P` or `L/√P`), `meanPrice`, `meanQuoteUnbOut`, `seenBefore`, `sampleDue`, `poolKey`, `usdc`, `unb` | view | |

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

The full reference is [`src/coins/README.md`](src/coins/README.md): every function, the numbers and their accepted
ranges, the model tests, the audit tables, and where the contracts depart from the spec or the Quint model
(`spec/coins/coins.qnt`). This section is its summary. Amounts: USDC in its own units; UNB and coins in 18 decimals;
prices in UNB per coin scaled by 1e18. Epochs are Settlement's; the snipe window, exit delays and price windows are in
seconds. Every contract is ownerless, every number a constructor immutable, every payout pulled, and every entry point
that moves tokens behind `ReentrancyGuardTransient`.

The whole supply of every coin sits on its curve, nothing is held back, and the curve is the coin's market for good.
(Graduation into a pool was removed by the owner on 11 November 2026; [MIGRATION.md](MIGRATION.md) has the note.)

### RouteCoins and RouteCoin

**Holds** each curve's real UNB and its coins, and the trade fees accrued to `FEE_RECIPIENT`, all counted, never read
from balances. A coin is `None` before its launch and `Trading` from then on, for good: with the whole supply on the
curve it never sells out. There is no expiry and no refund (`coin.no-expiry`).

| Function | Who | What |
|---|---|---|
| `launch(entryId, unbIn, minCoins, deadline, to)` | the live entry's credited contributor | `coin.launch`: deploys the coin at `predict(entryId)`, mints the supply to the curve, and makes the first buy, free of the snipe tax |
| `launchWithPermit(owner, entryId, unbIn, minCoins, deadline, nonce, sig)`, `buyWithPermit(owner, coin, unbIn, minCoins, deadline, nonce, sig)` | anyone, with `owner`'s Permit2 signature | `launch` (by the entry's contributor) and `buy` paid through Permit2 (`arc.permit2`), bound to what they buy; the coins go to `owner`. One Permit2 nonce space per owner is shared by every `...WithPermit` function; anyone may submit the signature, up to its deadline (audit K2-4, K2-5) |
| `buy(coin, unbIn, minCoins, deadline, to)`, `sell(coin, coinsIn, minUnbOut, deadline, to)` | anyone, with its own tokens | curve trades with a deadline and a minimum (CL-03), paying the trade fee and, on a buy within the snipe window, the snipe tax (burned) |
| `withdrawFees()` | anyone, for itself | the trade fees accrued to it |
| `predict`, `coinOf`, `entryOf`, `stateOf`, `curveOf`, `quoteBuy`, `quoteUnbForCoins`, `quoteSell`, `snipeTaxBps`, `priceOf`, `observe`, `lastTradeAt`, `settledPriceOf`, `feesOf` | view | where a coin is, its state and reserves, quotes, `rank.score`'s time-weighted price record, and the settled price (the end of the block two before this one, `CoinMarks`) the fetch's drift bound reads |

Events: `Launched`, `Bought`, `Sold`, `FeesWithdrawn`.

`constructor(Config)`: `unb`, `settlement`, `bounties`, `feeRecipient` not zero (`ZeroAddress`); supply and virtual UNB
in (0, 2^128); trade fee in [1, 1,000] bps; snipe start at most 9,000 bps with fee plus tax under 10,000; snipe window
at most a day, zero exactly when the tax is (`BadConfig`). Deployed at `route_coin.*`: supply 1e9 coins, all of them on
the curve, virtual UNB 30M, trade fee 1%, snipe start 50% over 300 s. Immutables: `UNB`, `SETTLEMENT`, `BOUNTIES`,
`FEE_RECIPIENT`, `IMPLEMENTATION`, `SUPPLY`, `VIRTUAL_UNB`, `TRADE_FEE_BPS`, `SNIPE_START_BPS`, `SNIPE_WINDOW`; constants
`MAX_AMOUNT` (2^128 − 1), `MAX_TRADE_FEE_BPS` 1,000, `MAX_SNIPE_START_BPS` 9,000, `MAX_SNIPE_WINDOW` one day.

`RouteCoin` is OpenZeppelin's `ERC20` unchanged, cloned at `CREATE2(RouteCoins, salt = entryId)` with the entry id as
its one immutable argument (`build.oz-erc20`). `initialize(supply)`, by its `FACTORY` once, mints the whole supply to
`RouteCoins`, which holds the curve (`NotFactory`, `AlreadyMinted`). `entryId()`, `name()` ("Unbrowse route " and the
id's first four bytes in upper-case hex), `symbol()` ("UR" and the same), `FACTORY()`. No mint after that, no burn, no
owner.

### CoinStakes

**Holds** staked and unstaking coins, and USDC paid to stake and not yet claimed, plus rounding dust.

| Function | Who | What |
|---|---|---|
| `stake(coin, amount, delay)` | anyone, its own coins | stakes into its lot of exit `delay` (at most `MAX_LOTS` 8 lots a coin) |
| `stakeWithPermit(owner, coin, amount, delay, nonce, deadline, sig)` | anyone, with `owner`'s Permit2 signature | `stake` for `owner` through Permit2 (`arc.permit2`), bound to the coin, amount and delay; staked only once exactly `amount` arrived (audit K2-1). One Permit2 nonce space per owner is shared by every `...WithPermit` function; anyone may submit the signature, up to its deadline |
| `stakeFor(coin, wallet, amount)` | `CoinFetch`, `CoinBounties` | stakes coins it holds for `wallet` in its fetch-delay lot; with eight other lots, sends them unstaked |
| `setFetchDelay(delay)` | anyone, for itself | the delay a fetch's or a bounty's stake for it uses (`coin.fetch-stakes`) |
| `requestUnstake(coin, delay, amount)`, `withdraw(coin, delay)` | anyone, its own lot | newest coins first, earning nothing from then; back after the lot's own delay |
| `noteLine(entryId, payer, server, epoch, passed, counting)` | Settlement only | `rank.counted-stake` and `coin.check` (section 3) |
| `payHolders(coin, routeShare)` | anyone, its own USDC | `coin.fetch-pays`: takes `⌊routeShare · e / SUPPLY⌋`, `e` the staked, checked coins earning now, into the coin's running sum |
| `claim(coin)` | anyone, for itself | `coin.claims`: pays the USDC its stake was paid, at once |
| `lotsOf`, `checked`, `totalStaked`, `earningOf`, `owedOf`, `fetchDelayOf` | view | what a client ranks with |

Events: `Staked`, `UnstakeRequested`, `Withdrawn`, `FetchDelaySet`, `Checked`, `HoldersPaid`, `Claimed`. There is no failure record on chain (`decide.failures-reported-off-chain`): a failure moves rank by the payer's own unstake (`coin.unstake-on-fail`).
`constructor(coins, usdc, settlement, fetch, defaultDelay)`: addresses not zero, USDC has code, `defaultDelay` in
(0, 2^32 − 1] s (`BadDelay`), `RouteCoins` names this Settlement, `fetch` is neither `RouteCoins` nor its bounties
(`NotWired`). Deployed with `DEFAULT_DELAY` 86,400 s (`route_coin.unstake_delay`). Immutables `COINS`, `USDC`,
`SETTLEMENT`, `FETCH`, `BOUNTIES`, `SUPPLY`, `DEFAULT_DELAY`; constants `MAX_LOTS` 8 and `MAX_DELAY` 2^32 − 1 s.

`noteLine` records nothing for a failed line; it checks the
payer, and the server when it is the entry's credited contributor, only on a counting passed line served by another
party than the payer's (`controllerOf`). Since Settlement counts no line a contributor's own party paid (section 3), no
wallet is ever checked by a line of its own party.

### CoinFetch

**Holds** USDC parked per (coin, payer) and owed per contributor, exactly `accounted`; never UNB or coins at rest.

| Function | Who | What |
|---|---|---|
| `onLine(entryId, payer, usdc)` | Settlement only, after sending `usdc` | pays earlier stake (`payHolders`), then, as one self-call with `FETCH_GAS`, swaps the rest to UNB at no less than the steady quote, buys the coin on its curve at no fewer coins than its quote, and stakes them for `payer`. A buy that can't run now parks: an unsteady pool, a price more than `MAX_DRIFT_BPS` from the coin's mean or its settled price, a pool that fails. No coin, or too small a part, is owed to the credited contributor (`coin.split`). Beyond its caller and funding checks (`NotFunded`) it reverts only `LowGas`, when fewer than `FETCH_GAS + FETCH_GAS/32 + PARK_GAS` remain |
| `completeBuy(coin, payer)` | the payer, or anyone at a price no higher than the settled one (`Refused(Drift)`) | finishes a parked buy, staked for `payer`; the caller gets nothing |
| `poke(coin)` | anyone | marks the coin's price record for the drift bound |
| `withdraw()` | a contributor, for itself | takes what `coin.split` owes it, at once |
| `buyFor(coin, payer, usdcIn)` | this contract only | the swap, buy and stake as one unit |
| `parked`, `owedOf`, `accounted`, `referenceOf` | view | |

Events: `LinePaid`, `BuyParked`, `BuyCompleted`, `ContributorOwed`, `ContributorPaid`. `constructor(Config)`: addresses
not zero; the pool trades this USDC against `RouteCoins`' UNB (`BadConfig`); `CoinStakes.FETCH` is itself and
`CoinStakes` and `RouteCoins` read the same Settlement and USDC (`NotWired`); `WINDOW` in [snipe window, 1 day];
`FETCH_GAS` in [300,000, 10,000,000]; `MAX_DRIFT_BPS` in [1, 1,000]. Deployed with `WINDOW` 900 s, `MAX_DRIFT_BPS` 100
and `FETCH_GAS` 1,500,000, numbers `params.toml` does not have. Immutables `SETTLEMENT`, `COINS`, `STAKES`, `POOL`,
`USDC`, `UNB`, `FETCH_GAS`, `MAX_DRIFT_BPS`, `WINDOW`; constants `MIN_FETCH_GAS`, `MAX_FETCH_GAS`,
`MAX_DRIFT_LIMIT_BPS`, `MAX_WINDOW`, and the private `PARK_GAS` 30,000.

### CoinBounties

**Holds** every bounty's unspent UNB and what posters may take back, exactly.

| Function | Who | What |
|---|---|---|
| `post(site, amount, limitPrice, deadline)` | anyone, its own UNB | `coin.bounty-launch`, `coin.bounty-limit`: a limit per coin, fees and tax included; zero for market |
| `postWithPermit(owner, site, amount, limitPrice, deadline, nonce, permitDeadline, sig)` | anyone, with `owner`'s Permit2 signature | `post` for `owner` through Permit2 (`arc.permit2`), bound to the site, amount, limit and deadline; posted when it runs, so a late submission shortens the window. One Permit2 nonce space per owner is shared by every `...WithPermit` function; anyone may submit the signature, up to its deadline |
| `confirm(id, entryId, deadline, maxCost)` | the poster, before the bounty's deadline | `coin.bounty-confirm`: once its own counting line on the live entry was claimed since posting, buys on the curve of the entry's coin at once within the limit (an entry with no coin reverts `NoCoin`: a bounty never launches a coin; a coin in its snipe window reverts `Unsteady`); `LISTER_SHARE_BPS` of the coins staked for the contributor, the rest for the poster. Above `maxCost`, its average price per coin, it reverts `CostAboveMax` (red L-2); the node fixes its `maxCost` when the owner allows the confirmation (red L-4) |
| `onCountingLine(entryId, payer, usdc)` | Settlement only | `coin.bounty-by-use`: counts the USDC per entry and site while a bounty for the site is open, unless the payer is the contributor's own party |
| `settle(id)` | anyone, after the deadline | fixes the release by use: at most `USE_CAP_BPS` of the USDC the site's counting lines paid, in UNB at the lower of the pool's steady quote and its mean, never more than the bounty. A pool pushed against UNB buyers, or with no mean yet, defers it (`Unsteady`) A pool that can't answer a quote within `QUOTE_GAS` (2,000,000) holds nothing: the cap is then valued at the pool's mean (audit round 4) |
| `releaseByUse(id, entryId)` | anyone, after `settle` | the entry's share in proportion to its lines' USDC, bought only at a steady price (`CoinFetch.steadyPrice`, else `Unsteady`); what the limit doesn't fill stays the entry's for a later call (`shareLeftOf`), never the poster's. The share of an entry that had no coin when the bounty was settled goes to the poster (refundable), even if its coin launched since (`coinAtSettle`). A lister has to launch by the bounty's deadline to get the share. |
| `refund(id)` | the poster | takes back what is its own |
| `bountyOf`, `refundableOf`, `bountyCount`, `useOf`, `openUntil`, `lastCounted`, `releasedFor`, `coinAtSettle` | view | |

Events: `Posted`, `Released`, `Settled`, `Refunded`. `constructor(coins, stakes, settlement, pool, listerShareBps,
useCapBps)`: addresses not zero; the pool's UNB is `RouteCoins`' and the pool answers `meanQuoteUnbOut`
(`BadConfig`); `RouteCoins.BOUNTIES` and
`CoinStakes.BOUNTIES` are itself, `CoinStakes.COINS` is `RouteCoins`, `RouteCoins` reads this Settlement (`NotWired`);
`listerShareBps` at most 10,000; `useCapBps` in (0, 10,000]. Deployed at 5,000 (`route_coin.bounty_lister_share`) and
500 (`route_coin.bounty_use_cap`). Immutables `COINS`, `STAKES`, `SETTLEMENT`, `POOL`, `UNB`, `LISTER_SHARE_BPS`,
`USE_CAP_BPS`.

**The 5% use cap.** A bounty's release by use is at most `USE_CAP_BPS`, 500 (5%), of the USDC its site's counting lines
paid: the burn's part of each line, the one part of a line a self-dealing payer can't get back.

### Every share is paid at its claim

No share waits on a schedule (owner's decision of 11 November 2026). The site share goes to its escrow under
`escrow.wait` (R4.13, R4.14) or to its proven wallet, and the burn share to the buffer. The route share's two payouts,
`CoinStakes.claim` (staker USDC) and `CoinFetch.withdraw` (the `coin.split` fallback to the credited contributor), pay
at once. A wait on earnings existed so that a fraud forfeit could reach earnings not yet paid out; there is no forfeit
and no bond (`fraud.none`, `bond.none`), so there is nothing for a wait to protect.

---

## 10. Deployment

The set is deployed from one key with nothing sent between its six creations. Every contract names the Settlement
predicted at n+5, and Settlement, deployed last, checks that each names it back (`NotWired`). A transaction sent in
between moves every later address and fails the next check.

| Nonce | Contract | Names | Checks at construction |
|---|---|---|---|
| n | `Domains` | Settlement (n+5); makes `FixedDNSSEC` | settlement not zero, epoch not zero |
| n+1 | `RouteCoins` | `CoinBounties` (n+4), Settlement (n+5), the fee recipient, UNB; makes the `RouteCoin` implementation | every number in its bounds; the whole supply on the curve |
| n+2 | `CoinStakes` | `CoinFetch` (n+3), Settlement; reads its bounties and supply from `RouteCoins` | `RouteCoins` names its Settlement; its fetch is neither `RouteCoins` nor the bounties; USDC has code; the default delay in bounds |
| n+3 | `CoinFetch` | Settlement, `RouteCoins`, `CoinStakes`, the UNB pool, USDC | `CoinStakes` names it as its fetch; `CoinStakes` and `RouteCoins` read the same Settlement and USDC; the pool trades this USDC against this UNB |
| n+4 | `CoinBounties` | `RouteCoins`, `CoinStakes`, Settlement, the UNB pool | `RouteCoins` and `CoinStakes` name it as their bounties; `CoinStakes` reads this `RouteCoins`; `RouteCoins` names this Settlement |
| n+5 | `LeanSettlement` | `Domains`, `CoinFetch`, `CoinStakes`, `CoinBounties`, the pool; makes `Listings` | `Domains` names it with its epoch length; the fetch, stakes, bounties and `RouteCoins` name it; the fetch names these stakes, this USDC and this pool; the stakes name this fetch and these bounties; the bounties name this pool; the coins' UNB is its UNB |

**`script/DeployLean.s.sol`** is the one deployment script, for a local devnet. It inherits `DeployCoins.s.sol`, an
abstract module with the coin set's numbers and its `validate`, `planFrom`, `deployCoins`, `check`, `noAdmin`, `print`
and `artifact` ([`script/README-coins.md`](script/README-coins.md)); the module has no entry of its own. `DeployLean`
refuses any chain but 31337 (Anvil, Hardhat) and 1337 (geth's dev mode), whatever else is named, because it deploys test
tokens with open faucets and a stand-in pool. A fresh deployer sends 8 transactions before the set: the test USDC
(18 decimals), the test UNB and an `UnbPool`, two faucet mints, two approvals, and the pool's seed of 1,000,000 of each.
It then validates the coin set's inputs (UNB in 18 decimals; a pool that trades this USDC for this UNB and answers its
mean) and deploys the six contracts above, checking the key's nonce before each (`_expectNonce`). Afterwards it checks
every link and number, that the DNSSEC verifier's owner is zero, that every contract is within EIP-170, and that no
contract of the set answers an owner, admin, role, pause or proxy view, dispatches a function that moves such a power,
or keeps an ERC-1967 slot (`check`, `checkLean`, `noAdmin`), and prints every address and the `coins` object for the
network file (`printLean`). Its epoch is 86,400 blocks and its `escrowWait` 14.

| Environment | Required | What |
|---|---|---|
| `IDENTITY_REGISTRY` | no | the chain's ERC-8004 IdentityRegistry; unset, a listing names its contributor by wallet |
| `COINS_FEE_RECIPIENT` | no | who the curves' 1% trade fee accrues to (brief Q3, open); unset, the deployer |

```sh
cd unbrowse-settlement
forge build
forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
```

**A live network** is deployed by the node, `unbrowse-node chain deploy` (`chain::deploy_as`), in the same order, on
the network's own USDC and UNB, and its pool or the `V4UnbPool` adapter over UNB's v4 pool;
[docs/OPERATIONS.md](../docs/OPERATIONS.md) has the steps. `Domains` takes no open values any more: its constructor is
`(settlement, anchors, escrowWait, epochBlocks)`.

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
| `invariant_aFailedLineIsNeverCharged` | no failed line, however many its payer has, draws on the deposit or the key's cap |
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

**`test/lean/DomainsInvariants.t.sol`** (64 runs, depth 150): lines claimed on two domains' routes, DNSSEC proofs for
the first domain naming one wallet or another, releases, and quiet epochs. The second domain has no DNSSEC and is never
proven.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUsdcEqualsItsLiabilities` | with domain proofs in play, Settlement's USDC is still exactly what it owes, and every route share left for the fetch |
| `invariant_escrowIsWhatAccruedLessWhatWasReleased` | each domain's escrow is every site share claimed while it had no payee, less what was released |
| `invariant_aReleasePaysAllAndDomainsHoldsNothing` | a release pays the proven wallet all of the escrow, never before the wait is over, and `Domains` holds no USDC or UNB |
| `invariant_aDomainWithoutDnssecOnlyAccrues` | a domain with no DNSSEC proof is never paid: every share it earned waits in its escrow |

**`test/lean/ListingsInvariants.t.sol`** (64 runs, depth 40): `invariant_theEarliestListingShownIsCredited` (each
content is credited to the earliest listing shown, and Settlement pays its signer) and
`invariant_eachWalletEarnsOnlyWhatItWasCreditedFor` (a wallet is owed exactly the route share of the claims made while
it held the credit, and none is held back).

**The coin suites** (`test/coins/`):

| Suite | Invariants |
|---|---|
| `RouteCoinsInvariants.t.sol` | `invariant_unb_is_conserved`, `invariant_coin_supply_is_fixed`, `invariant_every_curve_can_pay_its_holders`, `invariant_the_curve_product_never_falls`, `invariant_no_stranger_lowers_anothers_holdings`, `invariant_the_curve_never_runs_out` |
| `StackInvariants.t.sol` | `invariant_the_fetch_holds_only_what_it_owes`, `invariant_usdc_is_conserved`, `invariant_stakes_hold_what_they_owe_plus_dust`, `invariant_coin_supply_is_fixed_and_stakes_hold_theircoinList`, `invariant_bounties_hold_exactly_what_they_owe`, `invariant_every_curve_can_pay_its_holders`, `invariant_no_holding_falls_by_anothers_act`, `invariant_no_exit_is_lengthened_by_anothers_act` |
| `RealStackInvariants.t.sol` (every coin contract real, a mock Settlement) | the same, less the supply one, plus `invariant_nothing_leaves_but_the_strangers_own` |
| `audit2/PropertyStateMachine.t.sol` (audit round 2's state machine) | `invariant_fetch_holds_exactly_parked_plus_owed`, `invariant_stakes_solvent_per_token`, `invariant_stake_books_match_lots`, `invariant_bounties_hold_amount_plus_refundable`, `invariant_curve_holds_its_reserves`, `invariant_no_exit_lengthened_or_coins_moved_for_another`, `invariant_release_by_use_stays_live`, `invariant_release_by_use_reads_only_the_bounty_site` |

**The claim's legs** (`test/lean/ClaimLegs.t.sol`, against `HostileCoins`, a coin set that misbehaves on purpose):
`test_no_leg_failing_any_way_stops_the_claim`, `test_a_held_route_share_is_sent_on_by_anyone_once_its_leg_works`,
`testFuzz_no_gas_limit_starves_a_leg` (any gas limit either reverts whole or gives every leg all of its gas),
`test_a_claim_short_of_any_legs_floor_reverts_low_gas`,
`test_legs_that_burn_their_gas_cost_the_claim_only_their_allowances`, and
`test_no_coin_contract_can_reenter_settlement_mid_claim`.

**Deep runs.** Beyond the default depths above, the release candidate's invariants were run deeper, each on one fixed
seed:

All on seed `0x20261111`, at head `7f6a47334`, with no failure and no reverted call:

| Suite | Runs × depth | Calls | Invariants |
|---|---|---:|---|
| `RealStackInvariants.t.sol` (every coin contract real) | 256 × 300 | 76,800 | its eight, in the coin table above |
| `ClaimsInvariants.t.sol` (the real set behind Settlement) | 256 × 300 | 76,800 | its six, above |
| `Invariants.t.sol`, `SettlementInvariants` and `SettlementInvariantsSixDecimals` | 512 × 500 each (its usual depth) | 256,000 each | every invariant of section 11's first table |

The deeper runs of the two coin suites use a subclass that sets only the depth, made for the run and deleted after it.

---

## 12. Building, testing and measuring gas

Foundry 1.8.5, solc 0.8.28, `via_ir`, the optimizer at 200 runs and the `cancun` EVM ([`foundry.toml`](foundry.toml)).
Building is `forge build` alone: nothing in the set needs a second profile.

```sh
cd unbrowse-settlement
forge build                                    # via_ir: minutes cold
forge test                                     # every suite
forge test --match-path 'test/lean/*'          # Settlement, Listings, Domains, the pools, the claims, the deployment
forge test --match-path 'test/coins/*'         # the coin contracts
forge test --match-contract SixDecimal         # the 6-decimal reruns
forge test --match-path test/lean/Claims.t.sol --match-test test_gas -vv   # the claim gas figures
forge build --sizes
```

The fork suites in `V4UnbPool.t.sol` (`V4UnbPoolForkTest`, `SettlementOnV4ForkTest`) run against Arc mainnet's UNB pool
when `UNBROWSE_ARC_MAINNET_RPC` and its companions are set, and skip otherwise; Settlement on a v4 pool runs only there.
The adapter's own checks (`V4UnbPoolTest`, `V4QuoteGasTest`) run against stand-in managers.

| Suite | Covers |
|---|---|
| `test/lean/Settlement.t.sol` (`LeanSettlementTest`, `LeanSettlementSixDecimalTest`) | every Settlement function, the split and its rounding, failed lines free whatever their share, the burn batch and the pool's failure modes (`BrokenPool`), escrow and DNSSEC proofs against a signed test zone and ENS's real 2019 chain, site policy (`test_domains_*`, `test_policy_*`), and `Domains`' own terms |
| `test/lean/Claims.t.sol` | claims through the real coin set: the split buying the coin, the `coin.split` fallback, calls summed per entry and payer, checks, failed lines, the gas, and the model's `pays_report` through Settlement (`ClaimsModelTest`, on `coins_current`: coins1 129,498, coins2 83,549, listerPaid 58 and 58, firstPayerPaidBySecond 83, paid1 68, paid2 152) |
| `test/lean/ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` | the coin calls against a hostile set, and the claim's invariants on the real set |
| `test/lean/SelfPaidUse.t.sol` | a line the contributor's own party pays is paid but counts for nothing; another identity's line counts |
| `test/lean/Controllers.t.sol` | `controllerOf`: reciprocal and chained agent keys have one controller |
| `test/lean/Listings.t.sol`, `ListingsInvariants.t.sol`, `Granted.t.sol` | crediting, correction windows and the paid use that opens them, identities, pins, the price parser against the old court's (`OldCourtPrice`), the node's listing vectors (`ListingVectorsTest`), and keys a wallet granted |
| `test/lean/DomainsInvariants.t.sol` | escrow and its release with DNSSEC proofs in play, and a domain without DNSSEC that only accrues |
| `test/lean/EntryLiveness.t.sol`, `SettlementAttacks.t.sol`, `DepositWithAuthorization.t.sol`, `test/regression/*` | relisting events, a line for nothing checking nobody, EIP-3009 deposits, and a blacklisted fetch never stopping a claim |
| `test/lean/Pool.t.sol`, `V4UnbPool.t.sol` | the stand-in pool; the v4 adapter's quotes against its swaps, its gas, and Settlement on a v4 pool (on a fork) |
| `test/lean/Invariants.t.sol` | section 11 |
| `test/lean/DeployLean.t.sol` | the deployment: a whole run, the devnet gate, an unplanned transaction at each step caught by the nonce check or refused by the next constructor, inputs that can't carry the set (a pool without its mean), the admin probe, and the deployed set working end to end |
| `test/coins/*` | the coin contracts (`src/coins/README.md`, "Tests") |

Each `*SixDecimal*` contract inherits every test of the 18-decimal one and only overrides the decimals.

**Test counts**, as `forge test` ran them at this commit:

| Suite file | Tests |
|---|---:|
| `test/lean/ClaimLegs.t.sol` | 7 |
| `test/lean/Claims.t.sol` | 10 |
| `test/lean/ClaimsInvariants.t.sol` | 1 |
| `test/lean/Controllers.t.sol` | 2 |
| `test/lean/DeployLean.t.sol` | 17 |
| `test/lean/DepositWithAuthorization.t.sol` | 7 |
| `test/lean/DomainsInvariants.t.sol` | 1 |
| `test/lean/EntryLiveness.t.sol` | 2 |
| `test/lean/Granted.t.sol` | 4 |
| `test/lean/Invariants.t.sol` | 2 |
| `test/lean/Listings.t.sol` | 52 |
| `test/lean/ListingsInvariants.t.sol` | 1 |
| `test/lean/Pool.t.sol` | 20 |
| `test/lean/SelfPaidUse.t.sol` | 3 |
| `test/lean/Settlement.t.sol` | 236 |
| `test/lean/SettlementAttacks.t.sol` | 1 |
| `test/lean/V4UnbPool.t.sol` | 9 (+2 skipped without an RPC) |
| `test/coins/CoinBounties.t.sol` | 24 |
| `test/coins/CoinFetch.t.sol` | 19 |
| `test/coins/CoinStakes.t.sol` | 26 |
| `test/coins/QuintCoinsTraces.t.sol` | 19 |
| `test/coins/RealStackInvariants.t.sol` | 1 |
| `test/coins/RouteCoins.t.sol` | 26 |
| `test/coins/RouteCoinsAttacks.t.sol` | 10 |
| `test/coins/RouteCoinsFuzz.t.sol` | 8 |
| `test/coins/RouteCoinsHardening.t.sol` | 10 |
| `test/coins/RouteCoinsInvariants.t.sol` | 1 |
| `test/coins/RouteCoinsModel.t.sol` | 12 |
| `test/coins/StackHardening.t.sol` | 9 |
| `test/coins/StackInvariants.t.sol` | 1 |
| `test/coins/StackModel.t.sol` | 12 |
| `test/coins/audit2/BountyCrossSiteRelease.t.sol` | 4 |
| `test/coins/audit2/BountyFarDeadline.t.sol` | 2 |
| `test/coins/audit2/BountySameTimestamp.t.sol` | 1 |
| `test/coins/audit2/BountySettleCheapUnb.t.sol` | 2 |
| `test/coins/audit2/FetchDropSandwich.t.sol` | 8 |
| `test/coins/audit2/FetchGasReserve.t.sol` | 1 |
| `test/coins/audit2/MutantKillers.t.sol` | 8 |
| `test/coins/audit2/ParentChecks.t.sol` | 2 |
| `test/coins/audit2/PropertyStateMachine.t.sol` | 1 |
| `test/regression/PlatformBlacklistClaim.t.sol` | 119 |
| `test/regression/PlatformBlacklistPayout.t.sol` | 120 |
| **All** (42 files, 71 suites) | **821** passed, 2 skipped |

An invariant contract counts as one test however many invariants it holds (forge runs them in one campaign).

**The DNSSEC fixtures.** [`test/lean/fixtures/TestZone.sol`](test/lean/fixtures/TestZone.sol) is a test zone signed for
real with RSA/SHA-256 under a test root, written by [`script/dnssec/test-zone.py`](script/dnssec/test-zone.py) from a
fixed seed with Python's standard library only (`python3 -I script/dnssec/test-zone.py > test/lean/fixtures/TestZone.sol`,
from `unbrowse-settlement`). [`RealDnssec.sol`](test/lean/fixtures/RealDnssec.sol) is ENS's own fixture: a chain signed on
the Internet in March 2019 from the root's KSK-2017 to `_ens.ethlab.xyz`.

**Sizes** (`forge build --sizes`, runtime / initcode, in bytes; EIP-170 allows 24,576 and EIP-3860 49,152):

| Contract | Runtime | Initcode | Runtime margin |
|---|---:|---:|---:|
| `LeanSettlement` | 16,508 | 30,815 | 8,068 |
| `Listings` | 10,634 | 10,855 | 13,942 |
| `Domains` | 4,817 | 18,661 | 19,759 |
| `FixedDNSSEC` | 8,786 | 13,257 | 15,790 |
| `RouteCoins` | 8,664 | 12,403 | 15,912 |
| `RouteCoin` | 1,981 | 2,747 | 22,595 |
| `CoinStakes` | 9,611 | 10,748 | 14,965 |
| `CoinFetch` | 8,567 | 11,100 | 16,009 |
| `CoinBounties` | 12,289 | 14,324 | 12,287 |
| `UnbPool` | 6,467 | 7,563 | 18,109 |
| `V4UnbPool` | 11,410 | 13,899 | 13,166 |
| `UNB` | 2,311 | 3,203 | 22,265 |
| `USDC` | 4,133 | 5,492 | 20,443 |

`LeanSettlement` was 24,367 bytes, 209 under EIP-170, before stage B removed the bond, the withholding, the wait on
earnings and the old shares. `Listings` is inside its initcode, and `FixedDNSSEC` inside `Domains`'.

**Gas.** The claim's figures and `BATCH_GAS` are in sections 3 and 2. Two scripts in [`script/gas/`](script/gas) start
their own Anvil and print every receipt's `gasUsed`; run them from the repository root.

| Script | Chain | What it measures |
|---|---|---|
| `bash unbrowse-settlement/script/gas/settlement-gas.sh` | local Anvil on port 8599 (`PORT` overrides), base fee 20 gwei | builds, deploys the set with `DeployLean` and prints each creation's gas, then each write in the shape the node sends it: fees and roots; a deposit and an agent key; `showAndClaim` and claims with no coin (owed to the lister); a launch, a stake, claims that buy the coin, check the lister and pay earlier stake; a failed line, which pays nobody; delist and relist; `CoinStakes.claim`, `CoinFetch.withdraw`, unstaking and withdrawals; `burnBatch`; and liquidity in and out of the pool |
| `bash unbrowse-settlement/script/gas/identity-gas.sh` | local Anvil forking Arc testnet, port 8598 | the ERC-8004 identity writes, against the real registry's code |

The fork only reads code and state from Arc testnet's public RPC; every transaction goes to the local fork.

---

## 13. How the node carries the contracts

The node doesn't compile Solidity. It embeds the forge artifacts of the contracts it deploys and calls, in
[`unbrowse-node/app/contracts/`](../unbrowse-node/app/contracts): `LeanSettlement`, `Domains`, `RouteCoins`,
`CoinStakes`, `CoinFetch`, `CoinBounties`, `UNB`, `USDC`, `UnbPool` and `V4UnbPool`. `chain/` turns each into typed
bindings with alloy's `sol!`.

`app/contracts/runtime.json` records, for each contract a deployment is made of (the ten above less the test
tokens, plus `Listings`, `FixedDNSSEC` and `RouteCoin`), its code's size, what to blank (its immutables
and the compiler's metadata) and the SHA-256 of the rest. From the Settlement a network file names, the node walks every
contract of the deployment as the chain names them, and refuses one whose code isn't this build's or whose links and
fixed numbers aren't what this build deploys (`chain/conform.rs`). So changing a contract's code means a new deployment;
changing a comment doesn't, since only the metadata moves.

After changing a contract, rebuild and regenerate both, in this order:

```sh
python3 unbrowse-settlement/script/artifacts.py --build          # forge build, then copy
python3 unbrowse-settlement/script/runtime-manifest.py --build   # forge build, then write runtime.json
```

Without `--build` each uses the build already in `out/`. With `--check` each writes nothing and fails, naming every
artifact whose ABI or code (metadata aside) differs from the build, or every contract whose record doesn't match. CI's
settlement job runs both checks after its tests.

The node's code that drove the domain witnesses (its witness duty, and the `domain_prove_http`, `domain_recheck`,
`witness_lock` and `witness_unlock` commands) is gone with them, and its embedded artifacts are these contracts'.

---

## 14. Not built, and open decisions

**Open for the owner:**

- **The credit window's price.** A content's credit window opens once others' counting lines have paid
  `CREDIT_OPEN_USDC`, 5 whole USDC (section 4). A copier paying that itself through a wallet the chain can't link gets
  the route's 65% back, so opening its own clock costs it about 1.75 USDC (the site's 30% and the burn's 5%), or about
  0.25 USDC if it also holds the site's wallet. The original's node then has `CREDIT_FINAL_EPOCHS` (7) to contest. A
  larger sum, or a sum counted only from payers the chain has seen pay others, would raise that price.
- **`open.coin-fraud`.** Whether a cryptographic proof of equivocation should delist an entry without slashing, or stay
  off chain. Nothing on chain reads such a proof (`fraud.none`).
- **The trade fee's recipient (brief Q3).** The curves' 1% fee accrues by pull to one immutable address,
  `RouteCoins.FEE_RECIPIENT`. The spec says "to the platform"; who that is is the owner's. `DeployLean` defaults it to
  the deployer.
- **`open.licences`**: checking every adapted Clank file's SPDX header before mainnet. The coin contracts' other open
  points are in [`src/coins/README.md`](src/coins/README.md).

Nothing in the set draws at random any more, so Arc's `prevrandao` (zero) is read nowhere.

**Not built:**

- Proof of personhood (R1.33), which the spec uses only for shared reputation.
- What happens to escrow never claimed (R4.16, `escrow.unclaimed`, open). A site that never signs its zone with DNSSEC
  never claims its escrow, so its shares wait there for good.
- A raise listed for epoch N+1 binds a payer acting against it only from N+2, since a voucher's epoch is its payer's word
  (audit K1 F2, `LeanSettlement.priceAt`).
- From the 2026-11-02 audit, still open: a listing's `site` is its contributor's word on chain (D-5). Nodes don't run a
  fetched body whose call goes to another site than its listing names, so no honest payer's line pays it, but a payer
  that skips the node can. Inside `CREDIT_FINAL_EPOCHS` an earlier root still takes a content's credit (R2.18), so a
  squatter with a guessed body can take an entry in its first 7 epochs (D-3).
- `Listings.listedPrice` reads a signature as valid now and ignores pins, so after an ERC-1271 account rotates its key,
  `listedPrice` on its pinned listing reverts `BadSignature` though the credit stands. Nothing on chain calls it.

---

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors, each with its own licence file and, for the vendored-by-hand ones, an
`UPSTREAM` naming the commit and each file's hash: forge-std (MIT or Apache-2.0), OpenZeppelin Contracts (MIT), ENS's
DNSSEC oracle (`lib/ens-contracts`, MIT), ENS's Buffer library (`lib/ensdomains-buffer`, BSD-2-Clause) and Clank's
curve arithmetic (`lib/clank`, MIT). `src/lean/v4/` holds the parts of Uniswap v4-core's swap math `V4UnbPool` quotes
with, vendored under MIT ([`src/lean/v4/LICENSE`](src/lean/v4/LICENSE)).
