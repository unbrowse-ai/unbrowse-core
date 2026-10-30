# Unbrowse Settlement

The contracts a node deploys and calls. Payers deposit USDC, their agent keys sign running vouchers off chain, and
whoever a receipt line pays claims it on chain. Each fee splits five ways. A contributor's and a server's share fills
their UNB entry bond through a pool, then vests. This file covers each contract: what it holds, every external
function and who may call it, its events, its invariants and its decimals. It ends with how to build, test and measure
gas, and how the node carries the compiled contracts.

What each write costs, and where a fee goes from a node's side, is in [docs/MONEY.md](../docs/MONEY.md). How the
contracts are deployed for a network is in [docs/OPERATIONS.md](../docs/OPERATIONS.md). How the contracts fit into the
whole system is in [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md) §8.

- [1. The contracts](#1-the-contracts)
- [2. LeanSettlement](#2-leansettlement)
- [3. Bond, the bond arithmetic](#3-bond-the-bond-arithmetic)
- [4. IUnbPool and UnbPool](#4-iunbpool-and-unbpool)
- [5. UnbrowseAccount](#5-unbrowseaccount)
- [6. UNB](#6-unb)
- [7. USDC](#7-usdc)
- [8. Invariants](#8-invariants)
- [9. Build, test and measure gas](#9-build-test-and-measure-gas)
- [10. How the node carries the contracts](#10-how-the-node-carries-the-contracts)
- [11. The Phase 1 contract](#11-the-phase-1-contract)
- [12. Not built](#12-not-built)

---

## 1. The contracts

The node runs on the lean contracts in [`src/lean/`](src/lean). A network deploys them once
(`unbrowse-node chain deploy`, `chain::deploy_as` in [`unbrowse-node/app/src/chain.rs`](../unbrowse-node/app/src/chain.rs)).

| Contract | File | What it is | Deployed by `chain deploy` |
|---|---|---|---|
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, fee credit, agent keys, listings, roots, holds, claims, the split, bonds, vesting, escrow | always |
| `Bond` | [`src/lean/Bond.sol`](src/lean/Bond.sol) | a library: the bond price, target, withholding and vesting arithmetic | inlined into `LeanSettlement` |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the four calls Settlement makes of a UNB/USDC pool | (an interface) |
| `UnbPool` | [`src/lean/Pool.sol`](src/lean/Pool.sol) | a stand-in constant-product pool with a 4% fee | unless the network file names a pool |
| `UnbrowseAccount` | [`src/lean/UnbrowseAccount.sol`](src/lean/UnbrowseAccount.sol) | the EIP-7702 delegate a node's key points at, so a sponsor can pay for writes the key signed | always |
| `UNB` | [`src/lean/UNB.sol`](src/lean/UNB.sol) | a test UNB with an owner-only faucet | unless the network file names a UNB |
| `USDC` | [`src/lean/USDC.sol`](src/lean/USDC.sol) | a test USDC with an owner-only faucet and decimals set at deploy | unless the network file names a USDC |

On Arc, both networks' files name Arc's own USDC (`0x3600…0000`, `unbrowse-node/app/networks/*.json`, `existing`).
Neither names a UNB. On mainnet the operator names Unbrowse's own UNB on the deploying machine with
`UNBROWSE_ARC_MAINNET_UNB` (§6). So a testnet deploy builds the test UNB and a stand-in pool, and a mainnet deploy
builds only the pool, Settlement and the delegate.

```mermaid
flowchart LR
    node["Node's key<br/>(an EOA, delegated)"] -->|"deposit, list, claim, bond"| S["LeanSettlement"]
    sponsor["Sponsor"] -->|"execute, signed by the key"| acct["UnbrowseAccount code<br/>running at the node's address"]
    acct -->|"the same calls, as the node"| S
    sponsor -->|"grantCredit"| S
    S -->|"poolBuy: USDC in, UNB out"| pool["UNB/USDC pool<br/>(IUnbPool)"]
    S -->|"holds"| usdc["USDC<br/>(fees, credit, escrow, vesting)"]
    S -->|"holds"| unb["UNB<br/>(bonds)"]
    pool --- usdc
    pool --- unb
```

---

## 2. LeanSettlement

One contract for the whole economy (spec §27). There are no epochs to post and no Merkle roots of payouts: each payee
claims a passed receipt line with its proof and the agent's voucher signature, and is paid from the payer at once. The
epoch (24 hours on every deployment the node makes) is only a clock.

### Construction

`constructor(usdc, unb, epochLength, bondFloor, bondOpen, unbondEpochs, platform, pool)`. The deployer becomes
`admin`. It refuses a zero token or platform address, a zero epoch, an opening price below the floor, and an unbonding
period that doesn't outlast vesting (`unbondEpochs <= VEST_EPOCHS`). A non-zero pool must trade this contract's own
USDC and UNB.

The node deploys it with the values in `chain.rs` (`EPOCH`, `BOND_FLOOR`, `BOND_OPEN`, `UNBOND`), and
[`script/DeployLean.s.sol`](script/DeployLean.s.sol) uses the same ones:

| Parameter | Value |
|---|---|
| `epochLength` | 86,400 s |
| `bondFloor` | 50,000 UNB |
| `bondOpen` | 250,000 UNB |
| `unbondEpochs` | 30 |
| `platform` | the deployer, which is also `admin` |
| `pool` | the network's pool, or the stand-in deployed just before |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in `e` and `e + 1` |
| `VEST_EPOCHS` | 14 | a claim vests 14 epochs after the epoch it was made in |
| split | 55 / 30 / 5 / 5, remainder | contributor / site escrow / platform / servers / burn |
| `MAX_IMPACT_BPS` | 100 (1%) | the most a swap's own size may move the pool |
| `POOL_GAS` | 1,000,000 | the most gas one swap may use |
| `ALPHA_BPS`, `FALL_BPS` | 1,250 each | the bond price's reaction speed, and the most it may fall in an epoch |
| `MIN_MEAN_JOINS`, `JOIN_WINDOW` | 20, 30 epochs | the trailing mean join rate's floor and window |
| `MAX_CATCHUP` | 120 epochs | past this many unclosed epochs the price snaps to the floor |
| `Bond.WITHHOLD_BPS` | 5,000 | at most half a claim is withheld into a short bond |
| `BURN` | `0x…dEaD` | where burned value goes when it can't be destroyed |

Two constants are declared and never read: `FRAUD_WEIGHT` (the `Bond` library hard-codes the same 10) and
`WITHHELD_BPS` (the library's `WITHHOLD_BPS` is used). `SHARE_MULTIPLE_BPS` is 10,000, a share multiple of one.

### State

| State | What it holds |
|---|---|
| `usdc`, `unb` (immutable) | the fee token and the bond token, fixed for the deployment's life |
| `epochLength`, `bondFloor`, `bondOpen`, `unbondEpochs`, `admin`, `platform` (immutable) | the constructor's values |
| `pool` | the pool every swap goes through; zero means none |
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_credit[payer]` | the payer's fee credit |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never authorised), `expiry`, `revoked`, `revokedAt` |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-authorisation lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)` |
| `_bond[wallet]` | `filled`, `base`, `joinedEpoch`, `baseEpoch`, `joined`, `unbonding`, `unbondAt` |
| `bondPrice`, `_closeAt[epoch]`, the join window | the network bond price and its history |
| `phiBar` and the per-wallet `_phi` ring | the fee-share target's inputs (R6.22) |
| `_vesting[wallet][14]`, `_matured[wallet]` | claims still vesting, one bucket per epoch, and vested ones folded out |
| `_entries[entryId]` | `contributor`, `domainHash`, `live` |
| `feeOf[contributor]` | the contributor's fee, one price for every entry it lists |
| `holding[holder][routeId]` | a public note that a node serves a route |
| `escrow[domainHash]`, `domainOwner[domainHash]` | each domain's escrow and its bound owner |
| `_rootBlock[root]` | the block a listing root was first posted in |

### External functions

"Anyone" means any address may send it, and it acts on the sender's own record unless it says otherwise.

**Deposits and credit**

| Function | Who may call | What it does |
|---|---|---|
| `deposit(amount)` | anyone | pulls `amount` of USDC from the sender into its deposit |
| `requestWithdraw(amount)` | the payer | marks `amount` of its spendable deposit to leave; adds to anything pending and restarts the wait at `epoch() + 2` |
| `withdraw()` | the payer | pays out what is pending once the wait is over; if claims drew the balance below it, only what is left |
| `grantCredit(payer, amount)` | anyone | pulls `amount` of USDC from the sender into `payer`'s fee credit; nobody can withdraw it |
| `account(payer)` | view | `balance`, `pending`, `availableAt` |
| `spendable(payer)` | view | the deposit net of pending withdrawals; credit is not in it |
| `creditOf(payer)` | view | the fee credit unspent |

**Agent keys**

| Function | Who may call | What it does |
|---|---|---|
| `authorizeAgent(agent, capPerEpoch, expiry)` | the payer | authorises or re-authorises a key, clearing a revocation. A higher cap or later expiry applies at once; a lower one only to later epochs' vouchers, because each still-claimable epoch keeps its more generous terms (`_keep`) |
| `revokeAgent(agent)` | the payer | refuses the key's vouchers from the next epoch on; this epoch's stay claimable |
| `termsFor(payer, agent, epoch)` | view | the cap and expiry a voucher for that epoch is judged by |
| `agentOf(payer, agent)` | view | cap, expiry, revoked, and what was claimed under this epoch's vouchers |
| `revokedAt(payer, agent)` | view | the first refused voucher epoch, stored as the revoking epoch + 1; 0 if never revoked |
| `claimedOf(payer, agent, epoch)` | view | the total claimed under one voucher stream |

**Listing, fees, roots and holds**

| Function | Who may call | What it does |
|---|---|---|
| `listEntry(entryId, domain, description)` | anyone; after a delisting, only the first lister | lists an entry. The first lister of an id is its contributor, and its first listing joins the network (`_join`), fixing its bond's base price. Posts no bond. The domain is stored in canonical form, and the event is the registry |
| `delistEntry(entryId)` | the contributor | takes the entry out of the live set. Lines already signed stay claimable. Releases no bond |
| `setFee(fee)` | anyone | sets the sender's fee for every entry it contributes. Vouchers carry their own amounts; this is the published price |
| `postRoot(root)` | anyone | records the block a listing root was first posted in. Posting it again keeps the first block |
| `holdRoute(routeId)`, `releaseHold(routeId)` | anyone | a public note that the sender serves a route. Decides no payout and locks nothing |
| `entry(entryId)` | view | contributor, domain hash, the contributor's fee, live |
| `rootBlock(root)` | view | the first block, or 0 |
| `canonicalDomain(domain)` | pure | ASCII lower case without a trailing dot; letters, digits, `-` and `_` in non-empty labels, at most 253 bytes |

**Claims**

| Function | Who may call | What it does |
|---|---|---|
| `claim(voucher, agentSig, line, proof)` | anyone | claims one passed line; pays whom the line names, never the sender |
| `claimBatch(vouchers, agentSigs, lines, proofs)` | anyone | many lines in one transaction, all or nothing; a voucher repeated on consecutive items is checked once |
| `voucherDigest(voucher)` | view | the EIP-712 digest the agent key signs, domain `{name: "Unbrowse Settlement", version: "1"}` |
| `lineLeaf(line)` | pure | a line's Merkle leaf, OpenZeppelin's double hash of `(index, entryId, amount, passed, keccak256(holders))` |

A claim is checked in this order (`_verify`, `_claim`). The signature must recover to `voucher.agent`. The key must be
authorised, not revoked for that epoch, and not expired at the epoch's start. The current epoch must be inside the
voucher's window. The line must have passed, prove into `voucher.receiptsRoot`, and not have been claimed. The stream's
total must stay within `voucher.cumulative` and within the cap. The entry must exist. Then the fee is paid.

**The bond**

| Function | Who may call | What it does |
|---|---|---|
| `postBond(amount)` | anyone | pulls UNB from the sender into its own bond. Optional: the bond also fills from claims |
| `requestUnbond(amount)` | the wallet | starts taking bond above its target out; adds to anything unbonding and restarts the wait at `epoch() + unbondEpochs` |
| `unbond()` | the wallet | pays out what finished unbonding |
| `bondOf(wallet)` | view | `filled`, `base`, `target`, `joinedEpoch`, `unbonding`, `unbondAt` |
| `joinPriceNow()` | view | what a wallet joining now would pay, with the price caught up in view |
| `bondPrice`, `phiBar` | view | the network price at the running epoch's open, and the fee per filled bond at the last close |

**Earnings, escrow and the pool**

| Function | Who may call | What it does |
|---|---|---|
| `withdrawVested()` | the earner | pays every vested claim; walks 14 buckets whatever the history |
| `vestedOf(who)`, `vestingOf(who)` | view | what is withdrawable now, and what is still vesting |
| `bindDomain(domain, owner)` | `admin` only | binds a domain's escrow to an owner |
| `escrowOwnerOf(domain)` | view | the owner bound to the name, else to its nearest bound parent |
| `claimEscrow(domain)` | anyone | pays the domain's escrow to that owner |
| `setPool(pool)` | `platform` only | names the pool every swap goes through; zero stops swapping |
| `poolBuy(usdcMax, unbCap)` | this contract only | one swap, called through `try` so a failure is an answer, not a revert |
| `epoch()` | view | `block.timestamp / epochLength` |

The other public getters are `usdc`, `unb`, `epochLength`, `bondFloor`, `bondOpen`, `unbondEpochs`, `admin`,
`platform`, `pool`, `spentLine`, `feeOf`, `holding`, `escrow`, `domainOwner`, and the constants `VOUCHER_TYPEHASH`,
`WITHDRAW_DELAY`, `CLAIM_WINDOW` and `VEST_EPOCHS`.

No address can move another's balance. There is no owner, no pause and no upgrade. The admin's one power is binding
domains, and the platform's is naming the pool.

### The split

Each claimed fee splits in `_claim`:

| Share | To | How |
|---|---|---|
| 55% | the contributor, the entry's first lister | through `_earn`: withholding, then vesting |
| 30% | `escrow[domainHash]` | paid later by `claimEscrow` |
| 5% | `platform` | transferred at once |
| 5% | the servers the line names | split equally among the distinct ones (`_payHolders`), then like the contributor's share |
| the rest | burned | the 5% burn share, the servers' share when none qualifies, and rounding dust |

The burn takes the remainder, so the five parts always sum to the fee. A named server is skipped if it is the zero
address, the payer, the agent, or any key the payer has authorised, so a payer can't name itself to win the share back.
A server needs no `holdRoute` record to be paid.

### The fee credit

`grantCredit` puts USDC into a payer's credit. A claim pays the fee from the credit first and from the deposit only
for the rest, and emits `CreditSpent` with the part credit paid. It reverts `InsufficientDeposit` only when the two
together can't cover it. `requestWithdraw` and `withdraw` read the deposit alone, so credit never leaves except as a
fee. What a server can count on before serving is `spendable(payer) + creditOf(payer)`. The sponsor grants each signup
its credit this way ([docs/MONEY.md](../docs/MONEY.md) §5).

### Withholding through the pool

The contributor's and servers' shares of a call are gathered per earner (`Owed`) and settled once at the end of the
call (`_settle`).

1. For each earner whose bond is short of its target, up to half of what the call owes it is swapped for UNB
   (`_withhold`). The swap is capped at what the shortfall costs at the pool's quote (`quoteUsdcIn`), so the bond is
   filled by at most the shortfall.
2. What isn't withheld vests (`_vest`).
3. The burn share is swapped for UNB too, and the UNB is burned (`IBurnable.burn`), or sent to `0x…dEaD` if the token
   can't burn.

Every swap goes through `poolBuy`, called from `_tryBuy` with `POOL_GAS`. It approves the pool for exactly what it
sells, sets the allowance back to zero, and checks that exactly that much USDC left and at least the quoted UNB came
back. Before swapping it compares the swap's quote with a sliver's quote (one hundredth of the size, at least one unit)
on the same reserves, and refuses a swap that would cost more than 1% against it. No price feed is read.

A claim never waits on the pool. When a swap can't be made, the share is paid in full and `WithholdSkipped` says why,
or the burn share goes to `0x…dEaD` as USDC and `BurnedAsUsdc` says why. The reasons (`NoSwap`) are `NoPool`,
`NoLiquidity`, `PriceImpact` and `PoolFailed`.

### The bond

Each wallet has one entry bond in UNB (`_bond`), behind every entry it lists.

- **Joining.** A wallet joins the first time it lists (`_join`). Its base price is that epoch's join price
  (`Bond.joinPrice`), and the join counts toward the epoch's pressure.
- **The network price.** Each write that reads the price first closes the epochs since the last (`_accrue`). Each
  close moves the price with that epoch's joins against the trailing mean, never falls more than 12.5% in an epoch, and
  never goes below the floor. Past 120 unclosed epochs it snaps to the floor.
- **The base.** A wallet's base folds down to the lowest close since it joined (`_foldBase`): a rise never raises it.
- **The target.** At least the base, more when the wallet's fees over the last 14 epochs are above the fee per filled
  bond at the last close (`_targetOf`, `Bond.target`).
- **Filling.** From `postBond`, and from withholding while short of the target.
- **Unbonding.** Only bond above the target can leave. `requestUnbond` starts it and `unbond` pays it out
  `unbondEpochs` (30) later, longer than vesting, so a late fraud still finds the bond.

Proven frauds would count ten joins each in the pressure, but nothing records one: `_fraudsThisEpoch` is never
incremented, because the fraud proof isn't built (§12).

### Vesting buckets

An earner's claims wait in a ring of 14 buckets, one per epoch they were made in: epoch `e` uses slot `e % 14`
(`_vesting`). A bucket vests 14 epochs after its epoch. A slot is reused only by an epoch 14 or more later, when its
bucket has vested, so the old amount moves to `_matured` first. `withdrawVested` pays `_matured` plus every vested
bucket, and so walks 14 slots however many claims the earner made.

### Escrow

The 30% site share accrues to `escrow[keccak256(canonicalDomain(domain))]`, so every spelling of one host accrues to
one escrow. `claimEscrow(domain)` pays it to the owner bound to that name or to its nearest bound parent. Only
`admin` binds (`bindDomain`), on every deployment, live ones included. DNSSEC proofs are meant to replace that role and
aren't built. Until a domain is bound its escrow stays in the contract. Nothing expires it.

### `setPool`

The platform may name another pool at any time. `_checkPool` refuses one whose `usdc()` or `unb()` isn't this
contract's own, so a bond held in one UNB is never owed in another. Settlement leaves no allowance with a pool between
swaps, so a new pool reaches no bond. Zero stops swapping: shares are then paid in full and the burn share goes to
`0x…dEaD` as USDC.

### Events

| Event | When |
|---|---|
| `Deposited(payer, amount)` | `deposit` |
| `WithdrawRequested(payer, amount, availableAt)`, `Withdrawn(payer, amount)` | `requestWithdraw`, `withdraw` |
| `CreditGranted(payer, from, amount)` | `grantCredit` |
| `CreditSpent(payer, amount)` | a claim paid part of a fee from credit |
| `AgentAuthorized(payer, agent, capPerEpoch, expiry)`, `AgentRevoked(payer, agent)` | the agent key calls |
| `Joined(identity, epoch, joinPrice)` | a wallet's first listing |
| `BondFilled(identity, amount, filled)` | `postBond` |
| `BondWithheld(identity, usdcWithheld, unbBought, filled)` | a claim's withholding bought UNB for the bond |
| `WithholdSkipped(identity, usdcClaimed, why)` | a short bond's swap couldn't be made |
| `BoughtAndBurned(usdcIn, unbBurned)`, `BurnedAsUsdc(usdc, why)` | the burn share, swapped or not |
| `PoolSet(previous, pool)` | the constructor and `setPool` |
| `UnbondRequested(identity, amount, availableAt)`, `Unbonded(identity, amount)` | the unbonding calls |
| `BondPriceClosed(epoch, price)` | each epoch close in `_accrue` |
| `EntryListed(entryId, contributor, domain, description)` | `listEntry`; the registry of entries |
| `FeeSet(contributor, fee)` | `setFee` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always 0 |
| `HoldStarted(holder, routeId)`, `HoldReleased(holder, routeId, releaseAt)` | the hold calls; `releaseAt` is always 0 |
| `Claimed(payer, agent, entryId, amount, index)` | each line claimed |
| `Vesting(who, epoch, amount)`, `VestedWithdrawn(who, amount)` | a share starts vesting; `withdrawVested` |
| `DomainBound(domainHash, domain, owner)`, `EscrowClaimed(domainHash, owner, amount)` | `bindDomain`, `claimEscrow` |
| `RootPosted(root, poster, blockNumber)` | a root's first post |

`Released(identity, id, amount)` is declared and never emitted, and the `releaseAt` fields are always zero. They are
left from the per-route pledges that the one bond per wallet replaced ([MIGRATION.md](MIGRATION.md), increment 2).

### Decimals

USDC amounts (deposits, credit, caps, vouchers, lines, fees, escrow, vesting) are in the units of the deployment's
`usdc`: 6 for Arc's USDC as an ERC-20, 18 for the node's devnet test USDC. UNB amounts (bond, prices, floor, opening
price) are in 18. The contract never converts between them; only the pool's quote does. The forge suites run every
test on both a 6-decimal and an 18-decimal USDC (§9).

---

## 3. Bond, the bond arithmetic

[`src/lean/Bond.sol`](src/lean/Bond.sol) is a library of pure functions, matched to the machine-checked proofs in the
papers' `formal/UnbEconomy.lean` §4 (not in this repository). Shares are basis points, rounded down.

| Function | What it gives |
|---|---|
| `joinPressure(joins, frauds)` | `joins + 10 × frauds` |
| `next(floor, alpha, b, j, m)` | the price after one epoch: up or down in proportion to `j` against its mean `m`, never below the floor |
| `joinPrice(…)` | what a join pays inside an epoch: the reaction price, never below the epoch's open |
| `closePrice(…)` | the price at an epoch's close, never more than `fallBps` below its open |
| `jbarOf(minJ, mean)` | the trailing mean join rate, at least `minJ` |
| `basePrice(joined, current)` | the lower of the two |
| `fillWeight(stake, base)` | how much of its base a bond has filled, in bps, capped at one bond |
| `refFees(feesSum, weightSum)` | the fee per filled bond, `φ̄` |
| `target(b, m, fbar, fees)` | a wallet's target: at least `b`, more when its fees are above `fbar` |
| `withheld(a, p, r)`, `paidNow(a, p, r)` | half the claim, capped at the shortfall; and the rest |
| `isVested(claimEpoch, v, now)` | `claimEpoch + v <= now` |
| `capacity(k0, gamma, clean)`, `forfeit(bond, unvested)` | proved and tested, not called by `LeanSettlement` yet |

---

## 4. IUnbPool and UnbPool

**`IUnbPool`** is all Settlement asks of a pool: `usdc()`, `unb()`, `quoteUnbOut(usdcIn)`, `quoteUsdcIn(unbOut)` and
`swapUsdcForUnb(usdcIn, minUnbOut, to)`. Settlement only ever buys UNB with an exact amount of USDC. Any pool can stand
behind it through an adapter.

**`UnbPool`** is the stand-in until the real pool exists: a constant-product market maker of UNB against USDC.

| | |
|---|---|
| Fee | `FEE_BPS` 400, 4% of each swap, left in the reserves for liquidity providers |
| Reserves | `reserveUsdc`, `reserveUnb`, counted in the contract, never read from balances, so a token sent unasked changes no price |
| Shares | its own ERC-20, "Unbrowse UNB/USDC pool share" (`UNB-USDC`); the first deposit locks `MINIMUM_LIQUIDITY` (1,000) at `0x…dEaD` |
| Decimals | its share token counts in 18; each reserve in its own token's |
| Not supported | tokens that take a fee on transfer |

| Function | Who may call | What it does |
|---|---|---|
| `addLiquidity(usdcMax, unbMax, minShares, to)` | anyone | adds at the current ratio; the first deposit sets the price |
| `removeLiquidity(shares, minUsdc, minUnb, to)` | a share holder | pays out its part of both reserves, fees included |
| `swapUsdcForUnb(usdcIn, minUnbOut, to)` | anyone | the swap Settlement makes |
| `swapUnbForUsdc(unbIn, minUsdcOut, to)` | anyone | the other way |
| `quoteUnbOut`, `quoteUsdcIn`, `quoteUsdcOut` | view | quotes after the fee; `quoteUsdcIn` is `type(uint256).max` when the pool can't pay that much |
| `usdc()`, `unb()` | view | the pair |

Events: `LiquidityAdded(provider, to, usdcIn, unbIn, shares)`, `LiquidityRemoved(provider, to, usdcOut, unbOut,
shares)`, `Swapped(trader, to, usdcForUnb, amountIn, amountOut)`, and the share token's ERC-20 events.

A deploy that stands one up seeds it: a devnet with 1,000,000 of each (`POOL_SEED`), a live network with what
`chain deploy --pool <usdc> <unb>` names (§10, and [docs/OPERATIONS.md](../docs/OPERATIONS.md)).

---

## 5. UnbrowseAccount

[`src/lean/UnbrowseAccount.sol`](src/lean/UnbrowseAccount.sol) is the code a node's own key (an EOA) delegates to with
EIP-7702, so someone else can pay the gas of a batch the key signed. The key keeps its address, so its ERC-8004
identity, its Settlement record and every receipt it signed stay the same. One is deployed per network, beside
Settlement, and serves every node: it holds no state of its own and names no other contract.

**State.** Only the nonce, in the account's own storage at the ERC-7201 slot of `unbrowse.account.v1`
(`0x90dede60…46fa00`), so it can't collide with what an earlier delegate left there.

| Function | Who may call | What it does |
|---|---|---|
| `execute(calls, deadline, signature)` | anyone | runs `calls` in order as the account, when the account's own key signed exactly them at the current nonce and `deadline` hasn't passed. Spends the nonce before the first call, emits `Executed(nonce)` |
| `execute(calls)` | the account itself | runs `calls` with no signature, for a transaction the key sends to its own address |
| `nonce()` | view | the nonce the next signed `execute` must carry |
| `executeDigest(calls, nonce, deadline)` | view | the EIP-712 digest of `Execute(Call[] calls,uint256 nonce,uint256 deadline)` with `Call(address to,uint256 value,bytes data)` |
| `domainSeparator()` | view | `{name: "UnbrowseAccount", version: "1", chainId, verifyingContract: the account}`, computed on every call |
| `isValidSignature(hash, signature)` | view | ERC-1271: valid when the account's own key signed `hash` |
| `onERC721Received`, `onERC1155Received`, `onERC1155BatchReceived`, `receive()` | anyone | accepts tokens and the native coin |
| `supportsInterface(id)` | pure | ERC-165, the ERC-721 receiver and the ERC-1155 receiver |

Signatures are OpenZeppelin's `tryRecoverCalldata`: low `s` only, `v` 27 or 28. The first call that reverts reverts the
whole batch with that call's reason. Errors: `Expired`, `BadSignature`, `NotSelf`.

The receivers matter: once the key has code, the ERC-8004 registry's `register` mints the identity to it with a safe
mint, which would revert without `onERC721Received`.

What a sponsor will pay for is decided off chain, by the sponsor (the landing site's worker, `worker/sponsor.js`). The
account checks only that the key asked for it. Its tests are
[`test/lean/UnbrowseAccount.t.sol`](test/lean/UnbrowseAccount.t.sol): replay, re-entry, another key, another chain,
another account, an expired deadline, the high-`s` form, call order and values, the first revert's reason, the self
path, the namespaced slot, ERC-1271 and receiving.

Decimals: none. It moves no tokens itself.

---

## 6. UNB

UNB is the bond token: 18 decimals on every network (`chain::named` refuses a UNB that isn't).

- **Arc mainnet** uses Unbrowse's own UNB, an 18-decimal token whose source isn't in this repository. The repository
  doesn't name its address: the operator names it on the deploying machine with `UNBROWSE_ARC_MAINNET_UNB`, which
  overrides the network file's `existing.unb` (generally `UNBROWSE_<NETWORK>_<USDC|UNB|POOL>`,
  `chain::network_file` in the node). Nothing mints it, so a deploy takes the pool's UNB seed from the deployer's balance.
- **Arc testnet and devnets** use the test token in [`src/lean/UNB.sol`](src/lean/UNB.sol): "Unbrowse Test UNB"
  (`UNB`), OpenZeppelin `ERC20`, `ERC20Burnable` and `Ownable`. `faucet(to, amount)` mints and only its owner, the
  deployer, may call it. Anyone may `burn` their own.

Settlement burns the UNB its burn share buys through `burn`, and sends it to `0x…dEaD` if the token has none.

## 7. USDC

USDC is the fee token. Settlement reads its decimals once when the deployment is made, and the node records them
(`Deployment.usdc_decimals`).

- **Arc** (both networks) uses Arc's own USDC, `0x3600000000000000000000000000000000000000`: the ERC-20 interface to
  the native gas balance, 6 decimals as an ERC-20 (the native balance itself counts in 18). Fees, deposits, credit and
  gas are one balance.
- **Devnets and tests** use [`src/lean/USDC.sol`](src/lean/USDC.sol): "Devnet USDC" (`USDC`), `ERC20` and `Ownable`,
  with its decimals set in the constructor and an owner-only `faucet(to, amount)`. The node's devnet deploys it with
  18 decimals (6 with `UNBROWSE_DEVNET_USDC_DECIMALS=6`).

Neither test token is ever deployed beside a network's own: a network file that names a token is used as it is.

---

## 8. Invariants

[`test/lean/Invariants.t.sol`](test/lean/Invariants.t.sol) drives Settlement and its pool the way the network does,
from a handler (`SettlementHandler`) that deposits and withdraws, grants credit, claims batches of lines on random
entries with random servers (including the payer and its agent naming themselves, and a seeder with no hold record),
tops bonds up and unbonds, withdraws vested earnings, lets quiet epochs pass, and has third parties trade and provide
liquidity in between. The pool is a few thousand USDC deep, so some swaps are refused. Every invariant runs twice:
`SettlementInvariants` on an 18-decimal USDC and `SettlementInvariantsSixDecimals` on a 6-decimal one.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUnbCoversEveryBond` | Settlement's UNB is at least every bond filled plus everything unbonding |
| `invariant_settlementUsdcEqualsItsLiabilities` | Settlement's USDC is exactly its deposits, credit, escrow and vesting |
| `invariant_creditLeavesOnlyAsFees` | credit granted = credit left + credit spent on fees; it was spent before the deposit, and no withdrawal moved any |
| `invariant_poolReservesAreItsBalances` | the pool's reserves equal its balances |
| `invariant_settlementLeavesThePoolNoAllowance` | Settlement's allowance to the pool is zero between calls |
| `invariant_aPayerNeverEarnsTheServingShare` | a payer naming itself or its agent as server earns nothing |
| `invariant_vestingStaysWithdrawable` | `withdrawVested` takes under 300,000 gas whatever the history, and never pays a claim still vesting |

`afterInvariant` checks the run did its job: claims were made, some withheld into a bond, some named the seeder and
some named the payer, and some drew on credit. The fuzz settings are in [`foundry.toml`](foundry.toml) (`[fuzz]
runs = 512`); forge's invariant defaults apply otherwise.

The same properties are checked against a running network in the Antithesis harness
([docs/TESTING.md](../docs/TESTING.md)).

---

## 9. Build, test and measure gas

Foundry, with solc 0.8.28, `via_ir`, the optimizer at 200 runs and the `cancun` EVM ([`foundry.toml`](foundry.toml)).
`lib/` vendors forge-std and OpenZeppelin Contracts.

```sh
cd unbrowse-settlement
forge build                                  # about 2.5 minutes cold (via_ir)
forge test                                   # every suite, the Phase 1 contract's too
forge test --match-path 'test/lean/*'        # the lean contracts only
forge test --match-contract SixDecimal       # the 6-decimal runs
forge test --match-path test/lean/Invariants.t.sol
forge test --match-path 'test/lean/*' --gas-report
```

| Suite | File | Covers |
|---|---|---|
| `LeanSettlementTest`, `LeanSettlementSixDecimalTest` | `test/lean/Settlement.t.sol` | every Settlement function, the split, credit, withholding, the pool's failure modes (`BrokenPool`), vesting, escrow |
| `BondTest` | `test/lean/Bond.t.sol` | the bond arithmetic, fuzzed against the proofs |
| `UnbPoolTest`, `UnbPoolSixDecimalTest` | `test/lean/Pool.t.sol` | the stand-in pool |
| `UnbrowseAccountTest` | `test/lean/UnbrowseAccount.t.sol` | the delegate (§5) |
| `SettlementInvariants`, `SettlementInvariantsSixDecimals` | `test/lean/Invariants.t.sol` | §8 |
| `SettlementTest`, `EpochGateTest` | `test/Settlement.t.sol`, `test/EpochGate.t.sol` | the Phase 1 contract (§11) |

Each `*SixDecimal*` suite inherits every test of the 18-decimal one and only overrides `_usdcDecimals()`.

**Gas.** Three scripts in [`script/gas/`](script/gas) start their own Anvil, deploy the node's embedded artifacts and
send each write in the shape the node sends it, printing every receipt's `gasUsed`. Run them from the repository root.

| Script | Chain | What it measures |
|---|---|---|
| `bash unbrowse-settlement/script/gas/settlement-gas.sh` | plain local Anvil, port 8599 | the deploy, every Settlement, pool and token write; `USDC_DECIMALS=6` runs it on a 6-decimal test USDC |
| `bash unbrowse-settlement/script/gas/identity-gas.sh` | local Anvil forking Arc testnet, port 8598 | the six ERC-8004 identity writes, against the real registry's code |
| `bash unbrowse-settlement/script/gas/sponsored-gas.sh` | local Anvil at Prague forking Arc testnet, port 8597 | the delegation, the credit grant, and each node write relayed through `UnbrowseAccount` beside the same write sent directly |

The forks only read code and state from Arc testnet's public RPC. Every transaction goes to the local fork. The
figures, and the node-side claim test, are in [docs/MONEY.md](../docs/MONEY.md) §8.

---

## 10. How the node carries the contracts

The node doesn't compile Solidity. It embeds the forge artifacts of the five deployable contracts, copied into
[`unbrowse-node/app/contracts/`](../unbrowse-node/app/contracts): `LeanSettlement.json`, `UNB.json`, `USDC.json`,
`UnbPool.json` and `UnbrowseAccount.json`. `chain.rs` turns each into typed bindings with alloy's `sol!` macro, ABI and
bytecode included, so the node can deploy and call them.

After changing a contract, rebuild and copy the artifacts:

```sh
cd unbrowse-settlement && forge build
for c in lean/LeanSettlement.sol:LeanSettlement lean/UNB.sol:UNB lean/USDC.sol:USDC lean/Pool.sol:UnbPool \
         lean/UnbrowseAccount.sol:UnbrowseAccount; do
  cp "out/$(basename ${c%%:*})/${c##*:}.json" ../unbrowse-node/app/contracts/
done
```

On 30 October 2026 a fresh `forge build` gave bytecode identical to all five embedded artifacts. The landing site's
worker tests carry their own copy (`test/fixtures/contracts/` in unbrowse-landing), copied from the same directory.

`chain::deploy_as` deploys them in this order, signed by one key that becomes `admin` and `platform`:

1. the test USDC, unless the network file names one;
2. the test UNB, unless it names one;
3. a stand-in `UnbPool`, unless it names a pool, then mints what it can, approves and seeds it (`addLiquidity`);
4. `LeanSettlement`;
5. `UnbrowseAccount`.

A deployment records a hash of the contracts' code (`Deployment.code`, `chain::code_hash`). When the embedded
contracts change, a devnet deploys new ones by itself (`Devnet` start, `chain.rs`). On a live network a node refuses a
deployment made from other code: "Settlement on … was deployed from other contracts than this node's; update the node"
(`chain::usable`). So changing a contract means a new deployment, a new network file, and a release every node takes.

---

## 11. The Phase 1 contract

[`src/Settlement.sol`](src/Settlement.sol), [`src/lib/Split.sol`](src/lib/Split.sol) and
[`script/Deploy.s.sol`](script/Deploy.s.sol) are the earlier design: UNB credits, an epoch job that posts Merkle roots
of payouts, a council that approves each epoch (`approveEpoch`), disputes, skill bonds and a 55 / 30 / 5 / 10 split.
The node neither deploys nor calls it, and nothing in the lean contracts depends on it. It is kept with its tests
(`test/Settlement.t.sol`, `test/EpochGate.t.sol`). `forge test` still runs them.

[MIGRATION.md](MIGRATION.md) is the record of how the lean contracts moved to the current economics.

## 12. Not built

- Fraud proofs. The forfeit arithmetic is in `Bond.forfeit` and tested; nothing triggers it, and no admin can seize a
  balance in its place.
- Moving a bond when its ERC-8004 identity changes owner (R6.21).
- DNSSEC domain proofs. Until then the admin binds domains.
- The real UNB/USDC pool. `UnbPool` stands in, and `setPool` replaces it.
- Capacity limits per wallet (`Bond.capacity` is proved and not enforced).
- Relayed writes paid in UNB (spec §24.3). The sponsor pays relayed gas in native USDC instead.

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0) and OpenZeppelin Contracts (MIT), each with its
own licence file.
