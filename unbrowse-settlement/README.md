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
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, fee credit, agent keys, listings, roots, holds, claims, the split, bonds and leaving, vesting, escrow and domain proofs | always |
| `Listings` | [`src/lean/Listings.sol`](src/lean/Listings.sol) | signed listings shown at first claim: checks the listing's signature against its ERC-8004 identity and its place in a posted root, and credits its content to the earliest one shown ([docs/LISTINGS.md](../docs/LISTINGS.md)) | by Settlement's own constructor |
| `FixedDNSSEC` | [`src/lean/dnssec/FixedDNSSEC.sol`](src/lean/dnssec/FixedDNSSEC.sol) | ENS's DNSSEC oracle with its algorithms fixed and no owner: checks the domain proofs and reads the wallet a proven record names (`walletOf`) | by Settlement's own constructor |
| `FailureCap` | [`src/lean/FailureCap.sol`](src/lean/FailureCap.sol) | the free-failure cap: counts each claimed voucher's lines and says which failed lines are free (R4.20 to R4.25) | by Settlement's own constructor |
| `Bond` | [`src/lean/Bond.sol`](src/lean/Bond.sol) | a library: the bond price, target, withholding and vesting arithmetic | inlined into `LeanSettlement` |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the six calls Settlement makes of a UNB/USDC pool | (an interface) |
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
    sponsor -->|"grantCredit (no deposit asked)"| S
    S -->|"walletOf (domain proofs)"| dnssec["FixedDNSSEC<br/>(made by Settlement)"]
    S -->|"count (each claimed line)"| fc["FailureCap<br/>(made by Settlement)"]
    S -->|"poolBuy: USDC in, UNB out"| pool["UNB/USDC pool<br/>(IUnbPool)"]
    S -->|"holds"| usdc["USDC<br/>(fees, credit, escrow, vesting, burn buffer)"]
    S -->|"holds"| unb["UNB<br/>(bonds)"]
    pool --- usdc
    pool --- unb
```

---

## 2. LeanSettlement

One contract for the whole economy (spec §27), with two helpers its constructor makes. There are no epochs to post and
no Merkle roots of payouts: each payee claims a receipt line with its proof and the agent's voucher signature, and is paid from the payer at once. The
epoch (24 hours on every deployment the node makes) is only a clock.

### Construction

`constructor(usdc, unb, epochLength, bondFloor, bondOpen, unbondEpochs, platform, pool, anchors, escrowWait, identity)`. Every
address and value is fixed for the deployment's life: there is no owner, no admin and no function only one party may
call (R10.3, R1.10). The deployer is nobody to the contract. It refuses a zero token or platform address, a zero epoch,
an opening price below the floor, and an unbonding period that doesn't outlast vesting (`unbondEpochs <= VEST_EPOCHS`).
A non-zero pool must trade this contract's own USDC and UNB; zero means no swaps. It makes its DNSSEC verifier
(`new FixedDNSSEC(anchors)`) and its free-failure cap (`new FailureCap()`), so both helpers' code is part of
Settlement's own creation code. They are apart only so Settlement stays within EIP-170's 24,576 bytes. It reads the USDC's
decimals once to fix the fee-credit cap ($0.50) in its units. It makes `Listings` (`new Listings(this, identity)`),
the one contract that may credit entries from signed listings.

The node deploys it with the values in `chain.rs` (`EPOCH`, `BOND_FLOOR`, `BOND_OPEN`, `UNBOND`, `ROOT_ANCHORS`,
`ESCROW_WAIT`), and
[`script/DeployLean.s.sol`](script/DeployLean.s.sol) uses the same ones:

| Parameter | Value |
|---|---|
| `epochLength` | 86,400 s |
| `bondFloor` | 50,000 UNB |
| `bondOpen` | 250,000 UNB |
| `unbondEpochs` | 30 |
| `platform` | the deployer: it receives the 5% platform share, and nothing else |
| `pool` | the network's pool, or the stand-in deployed just before |
| `anchors` | the IANA root's DS records, KSK-2017 (20326) and KSK-2024 (38696) (`chain::ROOT_ANCHORS`) |
| `escrowWait` | 14 epochs (`chain::ESCROW_WAIT`; `escrow.wait` is OPEN in the spec) |
| `identity` | the chain's ERC-8004 IdentityRegistry, whose owners sign listings; zero on a devnet with none, where a listing names its wallet (`IDENTITY_REGISTRY` in the deploy script) |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in `e` and `e + 1` |
| `VEST_EPOCHS` | 14 | a claim vests 14 epochs after the epoch it was made in |
| split | 55 / 30 / 5 / 5, remainder | contributor / site escrow / platform / servers / burn |
| `MAX_IMPACT_BPS` | 100 (1%) | the most a swap's own size may move the pool |
| `POOL_GAS` | 1,000,000 | the most gas one swap may use |
| `BURN_BATCH_BPS` | 50 (0.5%) | the most of the pool's USDC reserve one `burnBatch` swaps (`fees.burn_batch_max_share`) |
| `RELAY_MARGIN_BPS` | 1,000 (10%) | the relayer margin over gas a `burnBatch` caller is repaid at (`relay.margin`, R1.7) |
| `BATCH_GAS` | 250,000 | the gas a `burnBatch` caller is repaid for, whatever it used (a batch through `UnbPool` takes about 182,000) |
| `ALPHA_BPS`, `FALL_BPS` | 1,250 each | the bond price's reaction speed, and the most it may fall in an epoch |
| `MIN_MEAN_JOINS`, `JOIN_WINDOW` | 20, 30 epochs | the trailing mean join rate's floor and window |
| `MAX_CATCHUP` | 120 epochs | past this many unclosed epochs the price snaps to the floor |
| `Bond.WITHHOLD_BPS` | 5,000 | at most half a claim is withheld into a short bond |
| `BURN` | `0x…dEaD` | where bought UNB goes when the token can't burn it |
| `FailureCap.FAIL_RATE_BPS` | 2,500 (25%) | ρ: the share of its lines a payer may fail for free (`refund.max_fail_rate`) |
| `FailureCap.FAIL_MIN_LINES` | 20 | N: the floor on the lines the cap is a share of, so a fresh payer fails free 5 times (`refund.min_lines`) |
| `FailureCap.FAIL_WINDOW` | 30 epochs | the voucher epochs a payer's lines are counted over, the voucher's own included (`refund.window`) |

Two constants are declared and never read: `FRAUD_WEIGHT` (the `Bond` library hard-codes the same 10) and
`WITHHELD_BPS` (the library's `WITHHOLD_BPS` is used). `SHARE_MULTIPLE_BPS` is 10,000, a share multiple of one.

### State

| State | What it holds |
|---|---|
| `usdc`, `unb` (immutable) | the fee token and the bond token, fixed for the deployment's life |
| `epochLength`, `bondFloor`, `bondOpen`, `unbondEpochs`, `platform`, `pool`, `escrowWait` (immutable) | the constructor's values; `pool` zero means none |
| `dnssec` (immutable) | the verifier the constructor made |
| `failures` (immutable) | the free-failure cap the constructor made; it holds each stream's highest counts and each payer's lines, failed lines and charged failed lines per epoch |
| `listings` (immutable) | the `Listings` contract the constructor made |
| `creditCap` (immutable) | $0.50 in the USDC's units |
| `burnBuffer` | burn shares in USDC waiting for `burnBatch` |
| `nextBurnEpoch` | the first epoch `burnBatch` may swap in: the last batch's epoch + 1; 0 before the first |
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_credit[payer]`, `_granted[payer]` | the payer's fee credit unspent, and all it was ever granted |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never authorised), `expiry`, `revoked`, `revokedAt` |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-authorisation lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)` |
| `_bond[wallet]` | `filled`, `base`, `joinedEpoch`, `baseEpoch`, `joined`, `left`, `tenure`, `unbonding`, `unbondAt` |
| `bondPrice`, `_closeAt[epoch]`, the join window | the network bond price and its history |
| `phiBar` and the per-wallet `_phi` ring | the fee-share target's inputs (R6.22) |
| `_vesting[wallet][14]`, `_matured[wallet]` | claims still vesting, one bucket per epoch, and vested ones folded out |
| `_entries[entryId]` | `contributor`, `live`, `tenure` (the contributor's tenure when listed), `domainHash` |
| `feeOf[contributor]` | the contributor's fee, one price for every entry it lists |
| `holding[holder][routeId]` | a public note that a node serves a route |
| `escrow[domainHash]`, `_sites[domainHash]` | each domain's escrow, and the wallet its DNSSEC proof named, when, and the signature's inception |
| `_rootBlock[root]` | the block a listing root was first posted in |

### External functions

"Anyone" means any address may send it, and it acts on the sender's own record unless it says otherwise.

**Deposits and credit**

| Function | Who may call | What it does |
|---|---|---|
| `deposit(amount)` | anyone | pulls `amount` of USDC from the sender into its deposit |
| `requestWithdraw(amount)` | the payer | marks `amount` of its spendable deposit to leave; adds to anything pending and restarts the wait at `epoch() + 2` |
| `withdraw()` | the payer | pays out what is pending once the wait is over; if claims drew the balance below it, only what is left |
| `grantCredit(payer, amount)` | anyone | pulls `amount` of USDC from the sender into `payer`'s fee credit, up to the $0.50 cap less all it was ever granted; no deposit is asked |
| `account(payer)` | view | `balance`, `pending`, `availableAt` |
| `spendable(payer)` | view | the deposit net of pending withdrawals: what paid lines draw on; credit is not in it |
| `creditOf(payer)` | view | the fee credit unspent: what credit lines draw on |
| `creditRoomOf(payer)` | view | how much more credit it may be granted: the cap less all it was ever granted |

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
| `creditEntry(entryId, contributor, domainHash)` | `listings` only | credits an entry to the contributor of the earliest signed listing shown for its content, for the site it names; another contributor than the one holding it becomes its contributor, live, and joins the network. Any listing shown outranks a `listEntry` |
| `Listings.showAndClaim(shown, vs, sigs, lines, proofs)`, `Listings.show(shown)` | anyone | shows signed listings (each with its signature, root, leaf index and positional proof) and credits each content to the earliest shown, then claims the lines; a listing no earlier than the credited one is skipped unchecked |
| `Listings.correctCredit(shown)` | anyone | moves a content's credit to an earlier listing; later claims pay its contributor |
| `holdRoute(routeId)`, `releaseHold(routeId)` | anyone | a public note that the sender serves a route. Decides no payout and locks nothing |
| `entry(entryId)` | view | contributor, domain hash, the contributor's fee, live |
| `rootBlock(root)` | view | the first block, or 0 |
| `canonicalDomain(domain)` | pure | ASCII lower case without a trailing dot; letters, digits, `-` and `_` in non-empty labels, at most 253 bytes |

**Claims**

| Function | Who may call | What it does |
|---|---|---|
| `claimBatch(vouchers, agentSigs, lines, proofs)` | anyone | the one claim: one line or many in one transaction, all or nothing; a voucher repeated on consecutive items is checked once; pays whom the lines name, never the sender |
| `voucherDigest(voucher)` | view | the EIP-712 digest the agent key signs, domain `{name: "Unbrowse Settlement", version: "1"}` |
| `lineLeaf(line)` | pure | a line's Merkle leaf, OpenZeppelin's double hash of `(index, entryId, amount, passed, keccak256(holders), credit)` |

A voucher is `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptsRoot }` (R3.13). `cumulative`
totals every line's amount, failed lines included, `lines` counts every line so far and `passedLines` the passed
ones. A line is `Line { index, entryId, amount, passed, holders, credit }`. `credit` marks a line paid from the payer's
fee credit (R3.14): it draws on the credit alone and pays nobody. There is no single-line `claim`: a second entry
point carried its own copy of the claim's code, and the contract has to stay inside EIP-170's 24,576 bytes (it is
23,964).

A claim is checked in this order (`_verify`, `_claim`). The signature must recover to `voucher.agent`. The key must be
authorised, not revoked for that epoch, and not expired at the epoch's start. The current epoch must be inside the
voucher's window. The line must prove into `voucher.receiptsRoot` and not have been claimed. Then `failures.count`
adds the voucher's counts and judges the line: a failed line within its payer's free-failure cap reverts `LineFailed`,
so it costs nothing, and one past the cap goes on as a passed line does. The stream's total must stay within
`voucher.cumulative` and within the cap. The entry must exist. Then a credit line is paid from the credit and any
other line from the deposit, under the same split whether it passed or failed.

**The free-failure cap.** A failed line is free while its payer's failed lines over the last `FAIL_WINDOW` voucher
epochs stay within ρ·max(n, N): the k-th is free while k·10,000 ≤ 2,500·max(n, N) (`UnbLaunch.failFree`). `n` and `f`
sum every agent key's streams of the payer, from the highest counts a claimed voucher of each stream carried; an older
voucher never lowers them. Only as many failed lines as are past the cap are charged, whichever are claimed first.
Counts saturate rather than revert, so no count a payer signs can make a passed line unclaimable. A failed credit line
is judged the same way. The counts are what the agent key signed, and nothing on chain checks them against the lines
under the root: an agent that overstates `passedLines` makes its failures free (§12).

An entry is live while it is listed and its contributor hasn't left since (`_isLive`). After its contributor leaves,
only that contributor may list it again.

**The bond**

| Function | Who may call | What it does |
|---|---|---|
| `postBond(amount)` | anyone | pulls UNB from the sender into its own bond. Optional: the bond also fills from claims |
| `requestUnbond(amount)` | the wallet | starts taking bond above its target out; adds to anything unbonding and restarts the wait at `epoch() + unbondEpochs` |
| `leave()` | the wallet | leaves (R6.14): its entries leave the live set and its whole filled bond joins its unbonding, all of it due `unbondEpochs` from now, whatever the target |
| `unbond()` | the wallet | pays out what finished unbonding |
| `bondOf(wallet)` | view | `filled`, `base`, `target`, `joinedEpoch`, `unbonding`, `unbondAt`, `left` (new, last: the wallet left and hasn't listed since) |
| `joinPriceNow()` | view | what a wallet joining now would pay, with the price caught up in view |
| `bondPrice`, `phiBar` | view | the network price at the running epoch's open, and the fee per filled bond at the last close |

**Earnings, escrow and the pool**

| Function | Who may call | What it does |
|---|---|---|
| `withdrawVested()` | the earner | pays every vested claim; walks 14 buckets whatever the history |
| `vestedOf(who)`, `vestingOf(who)` | view | what is withdrawable now, and what is still vesting |
| `claimEscrow(domain, proof)` | anyone | checks a DNSSEC proof of the TXT record at `_unbrowse.<domain>` and records the wallet it names (R4.14) |
| `releaseEscrow(domain)` | anyone | pays the domain's accrued escrow to its proven wallet, `escrowWait` epochs after that wallet was proven |
| `siteOf(domain)` | view | the proven wallet, the epoch its escrow is released from, the proof's inception |
| `poolBuy(usdcMax, unbCap)` | this contract only | one swap, called through `try` so a failure is an answer, not a revert |
| `failures.count(payer, agent, epoch, lines, passedLines, passed)` | Settlement only | counts a claimed line's voucher and charges or refuses (`LineFailed`) a failed line |
| `failures.failFree(payer, epoch)` | view | whether one more failed line of the payer would be free by the counts claimed so far (R4.21) |
| `failures.chargeableFailures(payer, agent, epoch, lines, passedLines)` | view | how many of the payer's failed lines a claim under a voucher with these counts may charge now; the node reads it before it sends a failed line |
| `failures.countsOf(payer, epoch)` | view | the payer's lines, failed lines and charged failed lines over the window ending with `epoch` |
| `burnBatch()` | anyone, once an epoch | swaps at most 0.5% of the pool's USDC reserve from the burn buffer for UNB and burns it, repaying the caller its gas plus 10% from the buffer (below) |
| `epoch()` | view | `block.timestamp / epochLength` |

The other public getters are `usdc`, `unb`, `epochLength`, `bondFloor`, `bondOpen`, `unbondEpochs`, `platform`,
`pool`, `burnBuffer`, `nextBurnEpoch`, `dnssec`, `failures`, `escrowWait`, `creditCap`, `spentLine`, `feeOf`, `holding`,
`escrow`, and the constants `VOUCHER_TYPEHASH`, `WITHDRAW_DELAY`, `CLAIM_WINDOW` and `VEST_EPOCHS`.

No address can move another's balance. There is no owner, no admin, no pause and no upgrade, and no function checks
who its caller is beyond acting on the caller's own record: `poolBuy` refuses every caller but the contract itself, so
a failed swap unwinds whole, and `FailureCap.count` every caller but Settlement, which calls it inside each claim after
the voucher, the key and the line's proof are checked. The platform's one part is receiving its share.

### The split

Each claimed fee splits in `_claim`:

| Share | To | How |
|---|---|---|
| 55% | the contributor, the entry's first lister | through `_earn`: withholding, then vesting |
| 30% | `escrow[domainHash]` | released by `releaseEscrow` once the domain's wallet is proven and its wait is over; after that paid to the wallet directly |
| 5% | `platform` | transferred at once |
| 5% | the servers the line names | split equally among the distinct ones (`_payHolders`), then like the contributor's share |
| the rest | the burn buffer, then burned by `burnBatch` | the 5% burn share, the servers' share when none qualifies, and rounding dust |

The burn takes the remainder, so the five parts always sum to the fee. A named server is skipped if it is the zero
address, the payer, the agent, or any key the payer has authorised, so a payer can't name itself to win the share back.
A server needs no `holdRoute` record to be paid.

### Fee credit

`grantCredit` puts USDC into a payer's fee credit (R9.21, spec §70). Anyone may grant, to any payer, with no deposit
asked, up to the $0.50 cap less all the credit the payer was ever granted: spending credit makes no room for more. The
sponsor checks one sign-up per person off chain (R9.17), which the contract can't.

Credit pays only credit lines. A line marked `credit` draws on the credit alone (`InsufficientCredit` past it) and pays
nobody (R3.35, R9.22): no contributor, website, server, burn or platform share. Its USDC goes whole to `platform`
(`CreditSpent`, emitted just before the line's `Claimed`), never back to whoever granted it: sent back, it would let any
wallet grant itself credit and fetch for free without end; sent to the platform, the sponsor's money returns to
Unbrowse, and a wallet that grants itself credit has only handed its USDC over. A line not marked `credit` draws on the
deposit alone, whatever credit the payer holds. Since the mark is in the line its agent signed, a server knows before it
serves whether it will be paid, and may decline (R9.22). Credit can't be withdrawn or moved to another payer:
`requestWithdraw` and `withdraw` read the deposit alone. The contract can't tell a route call from any other line (the lean contract has only detail lines),
nor an ERC-8004 identity from any address (R9.21 asks for one): those wait on the identity registry (§12).

### Withholding through the pool

The contributor's and servers' shares of a call are gathered per earner (`Owed`) and settled once at the end of the
call (`_settle`).

1. For each earner whose bond is short of its target, up to half of what the call owes it is swapped for UNB
   (`_withhold`). The swap is capped at what the shortfall costs at the pool's quote (`quoteUsdcIn`), so the bond is
   filled by at most the shortfall.
2. What isn't withheld vests (`_vest`).
3. The burn share is added to the burn buffer (`burnBuffer`, `BurnBuffered`). A claim never swaps to burn.

Every swap goes through `poolBuy`, called from `_tryBuy` with `POOL_GAS`. It approves the pool for exactly what it
sells, sets the allowance back to zero, and checks that exactly that much USDC left and at least the quoted UNB came
back. Before swapping it compares the swap's quote with a sliver's quote (one hundredth of the size, at least one unit)
on the same reserves, and refuses a swap that would cost more than 1% against it. No price feed is read.

A claim never waits on the pool. When a swap can't be made, the share is paid in full and `WithholdSkipped` says why.
The reasons (`NoSwap`) are `NoPool`, `NoLiquidity`, `PriceImpact` and `PoolFailed`.

### The burn batch (R4.6)

`burnBatch()` swaps the burn buffer for UNB once an epoch and burns the UNB (`IBurnable.burn`), or sends it to
`0x…dEaD` if the token can't burn. Anyone may call it.

1. It is refused (`TooEarly`) before `nextBurnEpoch`, so at most one batch swaps an epoch.
2. Its caller's repayment is `BATCH_GAS` gas at `block.basefee`, plus the 10% relayer margin (R1.7), counted in the
   native unit (18 decimals) and divided into the USDC token's own. It is fixed, so a caller can't raise it by sending
   more gas, and the base fee is the price a caller can't set. On Arc the gas is USDC, so no price feed enters it; on a
   chain whose gas is another token it is that token's count read as USDC, not a price. A buffer no bigger than it is
   refused (`ZeroAmount`) and waits.
3. It swaps the rest through `poolBuy`, at most `BURN_BATCH_BPS` of the pool's `reserveUsdc()`, with the same 1% impact
   guard and checks as withholding. What the cap leaves waits for a later epoch.
4. It takes the swap and the repayment off the buffer, burns the UNB, pays the caller, and reports
   `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)`; it returns `(usdcIn, unbBurned, reimbursed)`.

A batch whose swap can't be made reverts with the reason (`Refused(NoPool)`, `Refused(NoLiquidity)`,
`Refused(PriceImpact)`, `Refused(PoolFailed)`, or the pool's own), so nothing moves: the buffer waits whole, the caller
is paid nothing and the epoch's batch is still to run. No USDC is ever sent to `0x…dEaD`. The node runs the batch from
its claim loop (`chain::burn_batch`), at a point in the epoch's first half drawn from its address, so nodes don't all
send it at once. A gas estimate runs at a base fee of zero, where the batch skips the repayment's transfer and comes in
about 25,000 short, so send it with a limit of at least `BATCH_GAS`; the node sends 400,000 (`chain::BURN_BATCH_GAS`).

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
- **Unbonding.** Bond above the target can leave on request: `requestUnbond` starts it and `unbond` pays it out
  `unbondEpochs` (30) later, longer than vesting, so a late fraud still finds the bond.
- **Leaving** (R6.14). `leave` takes the whole filled bond, posted and withheld alike, out with whatever was unbonding,
  all due 30 epochs from then, whatever the target. Its entries leave the live set at once, however many: each entry
  records its contributor's tenure, and leaving starts a new one (`_isLive`). Claims still vesting go on vesting and
  vested ones stay withdrawable. Its fees leave the fee reference with it (`_dropEarner`), and it has no base or target
  until it lists again, which is a new join at that epoch's price. A line on its entries signed before it left is still
  claimed, and paid in full: there is no bond to withhold into. Once fraud proofs exist (§12), a late proof against a
  wallet that left still reaches its whole bond, waiting in `unbonding`, and every claim of its still vesting.

Proven frauds would count ten joins each in the pressure, but nothing records one: `_fraudsThisEpoch` is never
incremented, because the fraud proof isn't built (§12).

### Vesting buckets

An earner's claims wait in a ring of 14 buckets, one per epoch they were made in: epoch `e` uses slot `e % 14`
(`_vesting`). A bucket vests 14 epochs after its epoch. A slot is reused only by an epoch 14 or more later, when its
bucket has vested, so the old amount moves to `_matured` first. `withdrawVested` pays `_matured` plus every vested
bucket, and so walks 14 slots however many claims the earner made.

### Escrow and domain proofs

The 30% site share accrues to `escrow[keccak256(canonicalDomain(domain))]`, so every spelling of one host accrues to
one escrow (R4.13). A site claims it with `claimEscrow(domain, proof)` (R4.14):

- **The record.** A TXT record at `_unbrowse.<domain>`, one of whose strings is `wallet=0x` followed by the wallet's 40
  hex digits, either case. Other strings may sit beside it. Every record in the proven set must be at that name, of
  type TXT and class IN; two different wallets in it are refused. The name proven is the one claimed, exactly: a proof
  for `example.com` reaches no host under it, each of which proves its own record. Walking up to a parent would let
  whoever runs a public suffix take every unclaimed host under it with one record.
- **The proof.** `abi.encode` of the `RRSetWithSignature[]` ENS's `verifyRRSet` takes: the signed record sets from the
  root's DNSKEY set down to the TXT set, as `@ensdomains/dnsprovejs` builds them. Anyone may submit it.
- **The verifier.** `FixedDNSSEC`, ENS's `DNSSECImpl` at commit `c76c5ad` (vendored unchanged in
  [`lib/ens-contracts`](lib/ens-contracts), MIT; see its `UPSTREAM`), made by Settlement's constructor with RSA/SHA-256
  (algorithm 8), ECDSA P-256/SHA-256 (13) and the SHA-256 DS digest (2), and no owner. SHA-1 is left out (RFC 8624
  retires it). Its `walletOf(name, proof)` checks the proof and reads the record's wallet, so Settlement's `claimEscrow`
reverts with the same errors it always did (`NotTheDomainsRecord`, `NoWalletInRecord`, `TwoWalletsInRecord`,
`BadDomain`). Algorithm 13 uses the P-256 precompile at `0x100` (EIP-7951), as ENS's does; on a chain without it, a
  zone signed only with algorithm 13 can't prove a domain. The anchors are the IANA root's; a node refuses a live
  network's Settlement whose verifier has others (`chain::usable`).
- **The wait.** `escrowWait` epochs after a wallet is first proven (14 on the node's deployments; `escrow.wait` is OPEN),
  `releaseEscrow` pays it what accrued, and from then on each claim pays the site's share straight to it. A transfer
  that fails leaves that share in escrow, so no site can stop a claim. A proof naming another wallet replaces the first
  only when its signature's inception is later (serial-number order), and its wait starts again; a replayed older
  record is refused (`StaleProof`).
- **A domain that never proves.** Its escrow keeps accruing; what happens to it is OPEN (R4.16). How a domain without
  DNSSEC proves control is OPEN too (R4.15): until it can, its escrow waits.

### Events

| Event | When |
|---|---|
| `Deposited(payer, amount)` | `deposit` |
| `WithdrawRequested(payer, amount, availableAt)`, `Withdrawn(payer, amount)` | `requestWithdraw`, `withdraw` |
| `CreditGranted(payer, from, amount)` | `grantCredit` |
| `CreditSpent(payer, amount)` | a credit line, its USDC sent to the platform; just before that line's `Claimed` |
| `AgentAuthorized(payer, agent, capPerEpoch, expiry)`, `AgentRevoked(payer, agent)` | the agent key calls |
| `Joined(identity, epoch, joinPrice)` | a wallet's first listing |
| `BondFilled(identity, amount, filled)` | `postBond` |
| `BondWithheld(identity, usdcWithheld, unbBought, filled)` | a claim's withholding bought UNB for the bond |
| `WithholdSkipped(identity, usdcClaimed, why)` | a short bond's swap couldn't be made |
| `BurnBuffered(usdc, buffer)` | a claim call added its burn share to the buffer |
| `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)` | `burnBatch`; a batch that can't swap reverts |
| `UnbondRequested(identity, amount, availableAt)`, `Unbonded(identity, amount)` | the unbonding calls |
| `Left(identity, released, availableAt)` | `leave` |
| `BondPriceClosed(epoch, price)` | each epoch close in `_accrue` |
| `EntryListed(entryId, contributor, domain, description)` | `listEntry`; the registry of entries |
| `FeeSet(contributor, fee)` | `setFee` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always 0 |
| `HoldStarted(holder, routeId)`, `HoldReleased(holder, routeId, releaseAt)` | the hold calls; `releaseAt` is always 0 |
| `Claimed(payer, agent, entryId, amount, index)` | each line claimed |
| `Vesting(who, epoch, amount)`, `VestedWithdrawn(who, amount)` | a share starts vesting; `withdrawVested` |
| `DomainProven(domainHash, domain, wallet, releaseAt)` | `claimEscrow` naming a wallet the domain didn't have |
| `EscrowClaimed(domainHash, owner, amount)` | `releaseEscrow` |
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

**`IUnbPool`** is all Settlement asks of a pool: `usdc()`, `unb()`, `quoteUnbOut(usdcIn)`, `quoteUsdcIn(unbOut)`,
`swapUsdcForUnb(usdcIn, minUnbOut, to)`, and `reserveUsdc()`, which caps a burn batch. Settlement only ever buys UNB
with an exact amount of USDC. Any pool can stand behind it through an adapter.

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

Settlement burns the UNB its burn batch buys through `burn`, and sends it to `0x…dEaD` if the token has none.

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
from a handler (`SettlementHandler`) that deposits and withdraws, has two sponsors and a payer of its own grant fee credit,
to payers with a deposit and to a newcomer with none, claims batches of paid lines and of credit lines on random entries with random servers
(including the payer and its agent naming themselves, and a seeder with no hold record), tops bonds up, unbonds,
leaves and lists again, withdraws vested earnings, lets quiet epochs pass, and has third parties trade and provide
liquidity in between. The pool is a few thousand USDC deep, so some swaps are refused. Every invariant runs twice:
`SettlementInvariants` on an 18-decimal USDC and `SettlementInvariantsSixDecimals` on a 6-decimal one.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUnbCoversEveryBond` | Settlement's UNB is at least every bond filled plus everything unbonding |
| `invariant_settlementUsdcEqualsItsLiabilities` | Settlement's USDC is exactly its deposits, credit, escrow and vesting |
| `invariant_creditPaysNobodyAndGoesToThePlatform` | credit granted = credit left + credit spent; every unit spent reached the platform, none back to a sponsor or a payer that granted itself credit; a credit line paid no share and touched no deposit; a paid line touched no credit; no withdrawal moved any |
| `invariant_aWalletThatLeavesGetsBackExactlyWhatItHeld` | a wallet that leaves gets back exactly its filled bond plus its unbonding, 30 epochs later, never more, and its entries are out of the live set |
| `invariant_poolReservesAreItsBalances` | the pool's reserves equal its balances |
| `invariant_settlementLeavesThePoolNoAllowance` | Settlement's allowance to the pool is zero between calls |
| `invariant_aPayerNeverEarnsTheServingShare` | a payer naming itself or its agent as server earns nothing |
| `invariant_vestingStaysWithdrawable` | `withdrawVested` takes under 300,000 gas whatever the history, and never pays a claim still vesting |
| `invariant_freeFailuresAreNeverCharged` | a failed line within its payer's free-failure cap is never charged, and `chargeableFailures` agrees with the handler's own model of the cap |

`afterInvariant` checks the run did its job: claims were made, some withheld into a bond, some named the seeder and
some named the payer, some were credit lines, failed lines past the cap were charged and ones within it refused, and
wallets left. The fuzz settings are in [`foundry.toml`](foundry.toml) (`[fuzz]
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
| `LeanSettlementTest`, `LeanSettlementSixDecimalTest` | `test/lean/Settlement.t.sol` | every Settlement function, the split, fee credit and credit farming, leaving (with a fuzzed property), withholding, the pool's failure modes (`BrokenPool`), vesting, escrow and domain proofs against a signed test zone and ENS's real 2019 chain |
| `BondTest` | `test/lean/Bond.t.sol` | the bond arithmetic, fuzzed against the proofs |
| `UnbPoolTest`, `UnbPoolSixDecimalTest` | `test/lean/Pool.t.sol` | the stand-in pool |
| `UnbrowseAccountTest` | `test/lean/UnbrowseAccount.t.sol` | the delegate (§5) |
| `SettlementInvariants`, `SettlementInvariantsSixDecimals` | `test/lean/Invariants.t.sol` | §8 |
| `SettlementTest`, `EpochGateTest` | `test/Settlement.t.sol`, `test/EpochGate.t.sol` | the Phase 1 contract (§11) |

Each `*SixDecimal*` suite inherits every test of the 18-decimal one and only overrides `_usdcDecimals()`.

**The DNSSEC fixtures.** [`test/lean/fixtures/TestZone.sol`](test/lean/fixtures/TestZone.sol) is a test zone signed for
real with RSA/SHA-256 under a test root, written by [`script/dnssec/test-zone.py`](script/dnssec/test-zone.py)
(`python3 -I script/dnssec/test-zone.py > test/lean/fixtures/TestZone.sol`; a fixed seed and Python's standard library
only). Its records are valid from 15 days before `TestZone.T` to 400 days after. [`RealDnssec.sol`](test/lean/fixtures/RealDnssec.sol)
is ENS's own fixture: a chain signed on the Internet in March 2019 from the root's KSK-2017 to `_ens.ethlab.xyz`, which
the verifier accepts under the IANA anchors.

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
`UnbPool.json` and `UnbrowseAccount.json`. `FixedDNSSEC` and `FailureCap` need no artifact of their own: Settlement's
creation code makes them, and the node reads `FixedDNSSEC`'s `anchors()` and `FailureCap`'s `chargeableFailures` (at
Settlement's `failures()`) through one-function interfaces. `chain.rs` turns each into typed bindings with alloy's `sol!` macro, ABI and
bytecode included, so the node can deploy and call them.

After changing a contract, rebuild and copy the artifacts:

```sh
cd unbrowse-settlement && forge build
for c in lean/LeanSettlement.sol:LeanSettlement lean/UNB.sol:UNB lean/USDC.sol:USDC lean/Pool.sol:UnbPool \
         lean/UnbrowseAccount.sol:UnbrowseAccount; do
  cp "out/$(basename ${c%%:*})/${c##*:}.json" ../unbrowse-node/app/contracts/
done
```

On 31 October 2026 the five embedded artifacts were copied from a fresh `forge build`. The remappings the vendored
DNSSEC code adds change every contract's metadata hash, so all five moved. The landing site's
worker tests carry their own copy (`test/fixtures/contracts/` in unbrowse-landing), copied from the same directory.

`chain::deploy_as` deploys them in this order, signed by one key that becomes `platform` and nothing more:

1. the test USDC, unless the network file names one;
2. the test UNB, unless it names one;
3. a stand-in `UnbPool`, unless it names a pool, then mints what it can, approves and seeds it (`addLiquidity`);
4. `LeanSettlement`, whose constructor makes `FixedDNSSEC` on `ROOT_ANCHORS` and `FailureCap`;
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
- Moving a bond when its ERC-8004 identity changes owner (R6.21). `leave` is the same exit, asked for by the wallet.
- The ERC-8004 identity: fee credit goes to any address (R9.21 names a node), and the one sign-up per person is the
  sponsor's off-chain check, not the contract's.
- Domain proofs without DNSSEC (R4.15, OPEN), and what happens to escrow never claimed (R4.16, OPEN).
- The real UNB/USDC pool. `UnbPool` stands in; a deployment's pool is fixed, so the real one comes with a new deployment.
- Capacity limits per wallet (`Bond.capacity` is proved and not enforced).
- Relayed writes paid in UNB (spec §24.3). The sponsor pays relayed gas in native USDC instead.
- A check of a voucher's counts. The free-failure cap trusts the `lines` and `passedLines` the agent key signs: an agent
  that overstates `passedLines` makes every failure free. The spec leaves this to off-chain estimates (Dawid–Skene and
  the τ gate), and the Lean proofs don't cover the counts.

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0), OpenZeppelin Contracts (MIT), ENS's DNSSEC
oracle (`lib/ens-contracts`, MIT) and ENS's Buffer library (`lib/ensdomains-buffer`, BSD-2-Clause), each with its own
licence file; the two ENS ones also carry an `UPSTREAM` naming the commit and each file's hash.
