# Unbrowse Settlement

The contracts a node deploys and calls. Payers deposit USDC, their agent keys sign running vouchers off chain, and
whoever a receipt line pays claims it on chain. Each fee splits five ways, and the contributor's share all goes to the
stake on its route ([docs/STAKE-ROUTES.md](../docs/STAKE-ROUTES.md), not yet decided); while no stake counts there it
buys UNB for the route's bounty. Every earner is paid in full in USDC: there is no bond, no withholding, no vesting and
no fraud proof. Stake bought as a position (`RoutePositions`) can be sold. This file covers each contract: what it holds, every external
function and who may call it, its events, its invariants and its decimals. It ends with how to build, test and measure
gas, and how the node carries the compiled contracts.

What each write costs, and where a fee goes from a node's side, is in [docs/MONEY.md](../docs/MONEY.md). How the
contracts are deployed for a network is in [docs/OPERATIONS.md](../docs/OPERATIONS.md). How the contracts fit into the
whole system is in [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md) §8.

- [1. The contracts](#1-the-contracts)
- [2. LeanSettlement](#2-leansettlement)
- [3. Bond, the route pool arithmetic](#3-bond-the-route-pool-arithmetic)
- [3a. RouteStakes, RoutePool and Checks: stake, checks and the pools](#3a-routestakes-routepool-and-checks-stake-checks-and-the-pools)
- [4. IUnbPool and UnbPool](#4-iunbpool-and-unbpool)
- [5. No account contract](#5-no-account-contract)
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
(`unbrowse-node chain deploy`, `chain::deploy_as` in [`unbrowse-node/app/src/chain/deploy.rs`](../unbrowse-node/app/src/chain/deploy.rs)).

| Contract | File | What it is | Deployed by `chain deploy` |
|---|---|---|---|
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, agent keys, entries credited from listings, roots, claims, the split, wallets' UNB and earnings, each domain's escrow, collecting from route pools, the burn batch and a route's held income bought for its bounty | always |
| `Domains` | [`src/lean/Domains.sol`](src/lean/Domains.sol) | who a domain's escrow and site powers belong to: DNSSEC proofs (R4.14), HTTP witnesses (R4.15), the one escrow release, and site policy (R4.17) | always, just before Settlement, naming it |
| `RouteStakes` | [`src/lean/RouteStakes.sol`](src/lean/RouteStakes.sol) | stake on routes, checks, the early weight, and each route's pool (R6.24 to R6.27, R6.38): the books, over `RoutePool` | always, just before Settlement, naming it |
| `FailureCap` | [`src/lean/FailureCap.sol`](src/lean/FailureCap.sol) | the free-failure cap (R4.20 to R4.25): each payer's lines and failed lines over 30 voucher epochs, from its vouchers' counts; a failed line within ρ·max(n, N) is refused (`LineFailed`) and so free, one past it pays as a passed line | by Settlement's own constructor (`LeanSettlement.failures`) |
| `RoutePositions` | [`src/lean/RoutePositions.sol`](src/lean/RoutePositions.sol) | sellable stake (docs/STAKE-ROUTES.md rule 10): an ERC-721 per position of new UNB on one route, each with its own minimal-proxy `PositionWallet`, the staker of record in `RouteStakes`; mint, increase, decrease, withdraw, collect, burn; fees not collected go with the token | by `DeployLean.s.sol`, after Settlement, naming it (not yet by the node) |
| `Bounties` | [`src/lean/Bounties.sol`](src/lean/Bounties.sol) | bounties (spec §80, §84): UNB stakes on an intent, released only by the poster's named call, a paid call to a reported entry whose line names the stake and the report, as Settlement claims it; split to the builder's stake and the poster's route stake; and each route's fund, bought with its held income, for its next repair bounty (§2b) | always, just before Settlement, naming it (R8.11, decided 4 November 2026) |
| `Checks` | [`src/lean/Checks.sol`](src/lean/Checks.sol) | a payer's check of a route at the entry's listed price, from a fresh payer wallet (`check`) or a first claim (`showChecks`), and whose signature speaks for a wallet (`signedFor`) (R6.27, R6.29, §73.5 items 2 and 5) | by RouteStakes's own constructor |
| `Listings` | [`src/lean/Listings.sol`](src/lean/Listings.sol) | signed listings shown at first claim: checks the listing's signature against its ERC-8004 identity and its place in a posted root, and credits its content to the earliest one shown ([docs/LISTINGS.md](../docs/LISTINGS.md)); the only way an entry is listed. Every listing names a site. | by Settlement's own constructor |
| `FixedDNSSEC` | [`src/lean/dnssec/FixedDNSSEC.sol`](src/lean/dnssec/FixedDNSSEC.sol) | ENS's DNSSEC oracle with its algorithms fixed and no owner: checks the DNSSEC proofs, and reads the wallet a proven record names and a domain's canonical form (`walletOf`, `canonicalDomain`) | by `Domains`'s own constructor |
| `Bond` | [`src/lean/Bond.sol`](src/lean/Bond.sol) | a library: the route pool's running sum and the capacity (the name stays for the proofs that cite it) | inlined into `LeanSettlement` and `RouteStakes` |
| `RoutePool` | [`src/lean/RoutePool.sol`](src/lean/RoutePool.sol) | a library: the route pools' books, checks, the early weight, the warm-up, cooling and each route's held income | inlined into `RouteStakes` |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the six calls Settlement makes of a UNB/USDC pool | (an interface) |
| `UnbPool` | [`src/lean/Pool.sol`](src/lean/Pool.sol) | a stand-in constant-product pool with a 4% fee | unless the network file names a pool |
| `UNB` | [`src/lean/UNB.sol`](src/lean/UNB.sol) | a test UNB with an owner-only faucet | unless the network file names a UNB |
| `USDC` | [`src/lean/USDC.sol`](src/lean/USDC.sol) | a test USDC with an owner-only faucet and decimals set at deploy | unless the network file names a USDC |

On Arc, both networks' files name Arc's own USDC (`0x3600…0000`, `unbrowse-node/app/networks/*.json`, `existing`).
Neither names a UNB. On mainnet the operator names Unbrowse's own UNB on the deploying machine with
`UNBROWSE_ARC_MAINNET_UNB` (§6). So a testnet deploy builds the test UNB and a stand-in pool, and a mainnet deploy
builds only the pool, the route stakes, the domain proofs, the bounties and Settlement.

```mermaid
flowchart LR
    node["Node's key<br/>(an EOA)"] -->|"deposit, claim, show, collect, withdraw, fundBounty"| S["LeanSettlement"]
    node -->|"stakeOn, unstakeFrom, release"| RS["RouteStakes"]
    node -->|"check"| FC["Checks<br/>(made by RouteStakes)"]
    S -->|"line, collect, takeIdle, stakeFor, bounty"| RS
    RS -->|"unbOf, topUp"| S
    FC -->|"checkFor"| RS
    FC -->|"claimBatch (a fresh payer's check)"| S
    S -->|"fund (a route's held income, as UNB)"| B["Bounties"]
    B -->|"bounty (stake in a builder's or poster's name)"| S
    node -->|"claimEscrow, requestDomain, enlist, commit, reveal, settle, recheck, releaseEscrow"| D["Domains"]
    S -->|"payee"| D
    D -->|"payEscrow, stake reads"| S
    D -->|"verifyRRSet (DNSSEC proofs)"| dnssec["FixedDNSSEC<br/>(made by Domains)"]
    S -->|"_buy: USDC in, UNB out"| pool["UNB/USDC pool<br/>(IUnbPool)"]
    S -->|"holds"| usdc["USDC<br/>(deposits, escrow, earnings, pools, burn buffer)"]
    S -->|"holds"| unb["UNB<br/>(stake)"]
    pool --- usdc
    pool --- unb
```

---

## 2. LeanSettlement

One contract for the whole economy (spec §27). There are no epochs to post and no Merkle roots of payouts: each payee
claims a passed receipt line with its proof and the agent's voucher signature, and is paid from the payer at once, in
full, in USDC. The epoch (24 hours on every deployment the node makes) is only a clock. There is no bond, no
withholding, no vesting, no fraud proof and no skill line (Lewis, 8 November 2026; [docs/STAKE-ROUTES.md](../docs/STAKE-ROUTES.md)).

### Construction

`constructor(usdc, unb, epochLength, unbondEpochs, platform, pool, identity, stakes, domains, bounties)`. Every
address and value is fixed for the deployment's life: there is no owner, no admin and no function only one party may
call (R10.3, R1.10). The deployer is nobody to the contract. It refuses a zero token or platform address, a zero epoch
and a zero unbonding period. A non-zero pool must trade this contract's own USDC and UNB; zero means no swaps. It takes
the domain proofs (`domains`) already deployed, and refuses them (`WrongStakes`) unless they name this contract and
its epoch length; it reads its `dnssec` from them. It makes `Listings` (`new Listings(this, identity)`), the one
contract that may credit entries from signed listings. It takes the route stakes' books (`stakes`) already deployed,
and refuses them (`WrongStakes`) unless they name this contract and its epoch length: the deployer makes `RouteStakes`
and then `Domains`, both naming the address its contract after them will have, then Settlement (§3a). `bounties` is
zero for none, or the bounties deployed just before Settlement and naming it (refused with `WrongStakes` otherwise).

[`script/DeployLean.s.sol`](script/DeployLean.s.sol) deploys it with these values. The values the papers leave OPEN
(owner) have no default anywhere: the script takes them as required variables (`DOMAIN_DEPOSIT`, `DOMAIN_WITNESS_FEE`,
in smallest units, and `DOMAIN_MINORITY_LOSS_BPS`) and the constructors refuse zero (`Domains.ZeroAmount`,
`Domains.BadShare` above 10,000 bps). The node's `chain::deploy_as` still deploys the phase 1 contracts (§10).

| Parameter | Value |
|---|---|
| `epochLength` | 86,400 s |
| `unbondEpochs` | 1: stake taken off a route stops earning at once and is withdrawable one epoch later (Lewis, 8 November 2026) |
| `platform` | the deployer: it receives the 5% platform share, and nothing else |
| `pool` | the network's pool, or the stand-in deployed just before |
| `identity` | the chain's ERC-8004 IdentityRegistry, whose owners sign listings; zero on a devnet with none, where a listing names its wallet (`IDENTITY_REGISTRY` in the deploy script) |
| `stakes` | the `RouteStakes` the same key deployed just before, naming this Settlement |
| `domains` | the `Domains` the same key deployed just before, naming this Settlement, made with `anchors`, the IANA root's DS records, KSK-2017 (20326) and KSK-2024 (38696), and `escrowWait` 14 epochs (`escrow.wait`) |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in `e` and `e + 1` |
| `MAX_SERVERS` | 16 | the most entries of a line's `holders` the split considers; the rest of the serving share burns |
| split | 55 / 30 / 5 / 5, remainder | the route's pool / site escrow / platform / servers / burn |
| `MAX_IMPACT_BPS` | 100 (1%) | the most a swap's own size may move the pool |
| `BURN_BATCH_BPS` | 50 (0.5%) | the most of the pool's USDC reserve one swap takes: a burn batch, or a route's held income bought for its bounty (`fees.burn_batch_max_share`) |
| `BATCH_MARGIN_BPS` | 1,000 (10%) | the margin over gas a `burnBatch` caller is repaid at (`fees.batch_margin`, R4.6; there is no relayer, spec §79) |
| `BATCH_GAS` | 250,000 | the gas a `burnBatch` caller is repaid for, whatever it used (a batch through `UnbPool` takes about 182,000) |
| `BURN` | `0x…dEaD` | where bought UNB goes when the token can't burn it |

### State

| State | What it holds |
|---|---|
| `usdc`, `unb` (immutable) | the fee token and the stake token, fixed for the deployment's life |
| `epochLength`, `unbondEpochs`, `platform`, `pool` (immutable) | the constructor's values; `pool` zero means none |
| `dnssec`, `domains` (immutable) | the domain proofs, checked by the constructor, and the verifier they made |
| `listings`, `failures` (immutable) | the `Listings` and `FailureCap` contracts the constructor made |
| `stakes` (immutable) | the `RouteStakes` books, checked by the constructor |
| `bounties` (immutable) | the bounties, or zero |
| `burnBuffer` | burn shares in USDC waiting for `burnBatch` |
| `nextBurnEpoch` | the first epoch `burnBatch` may swap in: the last batch's epoch + 1; 0 before the first |
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never authorised), `expiry`, `revoked`, `revokedAt`, `used` (the key has signed a voucher of the payer's that was claimed; kept across a re-authorisation unless the key was revoked) |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-authorisation lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)` |
| `unbOf[wallet]` | the wallet's own UNB held here: its stake on routes in `RouteStakes`, cooling included, and UNB that has cooled off and is free to withdraw |
| `earnedOf[wallet]` | USDC its claims' shares and pool earnings paid it, in full, withdrawable now |
| `_entries[entryId]` | `contributor`, `live`, `used` (a claim has paid a use of it: its credit's window is open), `domainHash` (every entry names a site), `route` (the route whose pool its lines feed) |
| `feeOf[contributor]` | the contributor's fee, one price for every entry it lists |
| `escrow[domainHash]` | each domain's escrow; who it is paid to is `Domains`'s |
| `_rootBlock[root]` | the block a listing root was first posted in |

### External functions

"Anyone" means any address may send it, and it acts on the sender's own record unless it says otherwise.

**Deposits**

| Function | Who may call | What it does |
|---|---|---|
| `deposit(amount)` | anyone | pulls `amount` of USDC from the sender into its deposit |
| `depositWithAuthorization(from, to, amount, validBefore, salt, sig)` | anyone | a deposit pulled under USDC's EIP-3009 `receiveWithAuthorization` (Arc's USDC has it), crediting the account the authorisation's nonce, `keccak256(abi.encode(to, salt))`, names |
| `requestWithdraw(amount)` | the payer | marks `amount` of its spendable deposit to leave; adds to anything pending and restarts the wait at `epoch() + 2` |
| `withdraw()` | the payer | pays out what is pending once the wait is over; if claims drew the balance below it, only what is left |
| `account(payer)` | view | `balance`, `pending`, `availableAt` |
| `spendable(payer)` | view | the deposit net of pending withdrawals: what lines draw on |

**Agent keys**

| Function | Who may call | What it does |
|---|---|---|
| `authorizeAgent(agent, capPerEpoch, expiry)` | the payer | authorises or re-authorises a key, clearing a revocation. A higher cap or later expiry applies at once; a lower one only to later epochs' vouchers, because each still-claimable epoch keeps its more generous terms (`_keep`) |
| `revokeAgent(agent)` | the payer | refuses the key's vouchers from the next epoch on; this epoch's stay claimable |
| `termsFor(payer, agent, epoch)` | view | the cap and expiry a voucher for that epoch is judged by |
| `agentOf(payer, agent)` | view | cap, expiry, revoked, and what was claimed under this epoch's vouchers |
| `linked(payer, agent)` | view | whether the key is the payer's party now (R1.3): `used`, not revoked and not expired. `Domains.draw` reads this |
| `revokedAt(payer, agent)` | view | the first refused voucher epoch, stored as the revoking epoch + 1; 0 if never revoked |
| `claimedOf(payer, agent, epoch)` | view | the total claimed under one voucher stream |

**Listing, fees and roots**

| Function | Who may call | What it does |
|---|---|---|
| `relistEntry(entryId)` | the contributor | puts its own entry back in the live set after it delisted it (R2.16). There is no `listEntry`: this deployment learns of every entry from the claim that first shows its signed listing (R2.15, R2.18), so a wallet lists with no transaction of its own and nothing staked |
| `delistEntry(entryId)` | the contributor | takes the entry out of the live set. Lines already signed stay claimable |
| `setFee(fee)` | anyone | sets the sender's fee for every entry it contributes. Vouchers carry their own amounts; this is the published price |
| `postRoot(root)` | anyone | records the block a listing root was first posted in. Posting it again keeps the first block |
| `creditEntry(entryId, contributor, domainHash, route)` | `listings` only | credits an entry to the contributor of the earliest signed listing shown for its content, for the site it names; another contributor than the one holding it becomes its contributor, live, and the entry serves `route` (`Listings.routeKeyOf(listing.routeId)`). Credit pays nothing (docs/STAKE-ROUTES.md rule 1): it names who built the entry, which a bounty pays |
| `Listings.showAndClaim(shown, terms, vs, sigs, lines, proofs)`, `Listings.show(shown)` | anyone | shows signed listings (each with its signature, root, leaf index and positional proof) and credits each content to the earliest shown, then claims the lines; a listing no earlier than the credited one is skipped unchecked, and one that names no site is refused (`NoSite`). A listing shown with its terms in full makes the lines on its entry paid at its listed price checks for their payers (`Checks.showChecks`, from this call's own calldata) |
| `Listings.correctCredit(shown)` | anyone | moves a content's credit to an earlier listing, within `CREDIT_FINAL_EPOCHS` (7) of the content's window opening. After that the credit is final, through `show` too (audit D-3). The window opens at the first claim that pays a use of the entry (`creditPaid`), or when its credit first moves to an earlier listing; a `show` opens nothing |
| `RouteStakes.holdRoute(routeId)`, `RouteStakes.releaseHold(routeId)`, `RouteStakes.holding(holder, id)` | anyone | a public note that the sender serves an entry. Decides no payout and locks nothing |
| `entry(entryId)` | view | contributor, domain hash, the contributor's fee, live |
| `entryRoute(entryId)` | view | the route the entry serves |
| `payEscrow(domainHash, to, amount)` | `Domains` only | pays `amount` of a domain's escrow to `to`, for `Domains.releaseEscrow`, the one way escrow leaves |
| `burnFromDomains(amount)` | `Domains` only | adds what is left of a failed or expired HTTP domain request's deposit to the burn buffer |
| `rootBlock(root)` | view | the first block, or 0 |

**Claims**

| Function | Who may call | What it does |
|---|---|---|
| `claimBatch(vouchers, agentSigs, lines, proofs)` | anyone | the one claim: one line or many in one transaction, all or nothing; a voucher repeated on consecutive items is checked once; pays whom the lines name, never the sender |
| `voucherDigest(voucher)` | view | the EIP-712 digest the agent key signs, domain `{name: "Unbrowse Settlement", version: "1"}` |
| `lineLeaf(line)` | pure | a line's Merkle leaf, OpenZeppelin's double hash of `(index, entryId, amount, passed, keccak256(holders), bounty)` |

A voucher is `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptsRoot }` (R3.13): `cumulative`
totals every line's amount, failed ones included, and `lines` and `passedLines` count every line so far and the passed
ones, the counts the free-failure cap is judged by. A line is `Line { index, entryId, amount, passed, holders, bounty }`;
`bounty` is zero, or names a bounty stake and a report on it when the line is the poster's named call (§2b, R3.14).

`holders` is the payer's array and the leaf covers all of it, so naming more than `MAX_SERVERS` (16) entries is legal;
the split considers only the first 16 and the serving share they don't take burns, as it does when a line names nobody.
A claim's work is bounded by what its submitter chose (one line), never by an array the payer wrote.

A claim is checked in this order (`_verify`, `_claim`). The signature must recover to `voucher.agent`. The key must be
authorised, not revoked for that epoch, and not expired at the epoch's start. The current epoch must be inside the
voucher's window. The line must prove into `voucher.receiptsRoot` and not have been claimed. `FailureCap.count` then
records the voucher's counts and, for a failed line, refuses it (`LineFailed`) while its payer is within ρ·max(n, N)
over the window (ρ = 25%, N = 20, 30 voucher epochs, `refund.*`): a free failure never touches the deposit or the
key's cap. One past it is charged like a passed line. The stream's total must stay within `voucher.cumulative` and
within the cap. The entry must exist. Then the line is paid from the payer's deposit.

**Free failures** (R4.20 to R4.25). `failures()` is the `FailureCap` this Settlement made. Its views:
`failFree(payer, epoch)`, `chargeableFailures(payer, agent, epoch, lines, passedLines)` and `countsOf(payer, epoch)`.
Its one write, `count`, is Settlement's. A charged failure pays as a passed one but is never a check (R6.27).

**Stake's UNB and earnings**

| Function | Who may call | What it does |
|---|---|---|
| `topUp(who, amount)` | the route stakes only | takes in a top-up the wallet's `RouteStakes.stakeOn` names (R6.23) |
| `bounty(who, amount, from, to, builder)` | the bounties only | stakes bounty UNB on a route in a wallet's name (a builder's part, R8.10, or a poster's rest, R8.27), or takes a poster's bounty stake off a failed route back to the bounties (R8.5) |
| `withdrawUnb(amount)` | the wallet | pays out its own UNB off its routes: stake that cooled one epoch and was freed (`RouteStakes.release`), with no second wait (R6.24); `AboveFree` past that |
| `unbOf(wallet)`, `freeUnbOf(wallet)` | view | its UNB held here, and the part of it off its routes and free to withdraw |
| `collectPool(route)` | the staker | takes what its stake earned from the route's pool, all of it the staker's (spec §89), into `earnedOf`; `ZeroAmount` (from the route stakes) when there is nothing |
| `withdrawEarned()` | the earner | pays out everything `earnedOf` holds for it; `NothingEarned` when nothing |
| `fundBounty(route)` | anyone | buys UNB with what `route`'s pool holds because no stake counted there (`RouteStakes.idleOf`), at most 0.5% of the pool's USDC reserve at a time, and adds it to the route's bounty fund (`Bounties.fund`, docs/STAKE-ROUTES.md rule 6) |
| `burnBatch()` | anyone, once an epoch | swaps at most 0.5% of the pool's USDC reserve from the burn buffer for UNB and burns it, repaying the caller its gas plus 10% from the buffer (below) |
| `epoch()` | view | `block.timestamp / epochLength` |

No address can move another's balance. There is no owner, no admin, no pause and no upgrade. The platform's one part
is receiving its share.

### The split

Each claimed fee splits in `_claim`:

| Share | To | How |
|---|---|---|
| 55% | the stake on the entry's route | all of it to the route's pool in `RouteStakes` (§3a, docs/STAKE-ROUTES.md rule 1); a pool where no stake counts holds it (`idleOf`) for the route's bounty (rule 6). The entry's lister is paid nothing for the line |
| 30% | `escrow[domainHash]` | paid straight to the wallet `Domains.payee` names, once its 14-epoch wait is over and no re-check is open; else it accrues, and `Domains.releaseEscrow` pays it out |
| 5% | `platform` | transferred at once |
| 5% | the servers the line names | split equally among the distinct ones (`_payHolders`), each paid in full into `earnedOf` |
| the rest | the burn buffer, then burned by `burnBatch` | the 5% burn share, the servers' share when none qualifies, and rounding dust |

The burn takes the remainder, so the five parts always sum to the fee (`split_conserves`,
`testFuzz_split_theSharesSumToTheFee`). A named server is skipped if it is the zero address, the payer, the agent, or
any key the payer has authorised, so a payer can't name itself to win the share back. A server needs no `holdRoute`
record to be paid. Every entry names a site: a listing with none is refused, so no line skips a site's escrow.

### The pool and the swaps

Every swap goes through `_buy`. It takes at most `BURN_BATCH_BPS` of the pool's USDC reserve, approves the pool for
exactly what it sells, sets the allowance back to zero, and checks that exactly that much USDC left and at least the
quoted UNB came back. Before swapping it compares the swap's quote with a sliver's quote (one hundredth of the size, at
least one unit) on the same reserves, and refuses a swap that would cost more than 1% against it. No price feed is
read. A swap that can't be made reverts with the reason (`Refused(NoPool)`, `Refused(NoLiquidity)`,
`Refused(PriceImpact)`, `Refused(PoolFailed)`), so nothing moves. A claim never swaps.

**The burn batch (R4.6).** `burnBatch()` swaps the burn buffer for UNB once an epoch and burns the UNB
(`IBurnable.burn`), or sends it to `0x…dEaD` if the token can't burn. Anyone may call it. It is refused (`TooEarly`)
before `nextBurnEpoch`. Its caller's repayment is `BATCH_GAS` gas at `block.basefee`, plus the 10% batch margin,
counted in the native unit (18 decimals) and divided into the USDC token's own; a buffer no bigger than it is refused
(`ZeroAmount`) and waits. It reports `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)`. The node runs
it from its claim loop (`chain::burn_batch`); send it with a limit of at least `BATCH_GAS`.

**A route's held income (docs/STAKE-ROUTES.md rule 6).** `fundBounty(route)` buys UNB with the USDC a route's pool holds
because no stake counted there when it was paid, through `_buy`, and sends it to the bounties for that route
(`Bounties.fund`), where it waits for the next repair bounty posted on the route (§2b). It is batched: one swap for
everything held, capped as above, and the rest waits for the next call. Anyone may call it. `_toBounty`, the one path
USDC takes to a route's bounty, is the one the repair slice (rule 7, not built) will use.

### Stake's UNB

A wallet's UNB held here (`unbOf`) is its stake on routes in `RouteStakes`, all of it its own, cooling included, and
what has cooled off. There is no bond: listing needs nothing staked, nothing is withheld, and stake is what wallets buy
(`RouteStakes.stakeOn`, R6.23; `RoutePositions`) and what bounties pay (R8.10, R8.27). Stake taken off a route
(`unstakeFrom`) stops earning at once and cools `unbondEpochs` (one); then `release` frees it and `withdrawUnb` pays it
out (R6.24). `RouteStakes` holds no UNB (spec §89).

### Escrow and domain proofs

The 30% site share accrues to `escrow[keccak256(canonicalDomain(domain))]`, so every spelling of one host accrues to
one escrow (R4.13). Who it is paid to is decided in `Domains` (§2a); Settlement asks `Domains.payee` at each claim and
pays out only through `payEscrow`.

### Events

| Event | When |
|---|---|
| `Deposited(payer, amount)` | `deposit`, `depositWithAuthorization` |
| `WithdrawRequested(payer, amount, availableAt)`, `Withdrawn(payer, amount)` | `requestWithdraw`, `withdraw` |
| `AgentAuthorized(payer, agent, capPerEpoch, expiry)`, `AgentRevoked(payer, agent)` | the agent key calls |
| `UnbIn(wallet, amount, held)` | a top-up or a bounty's UNB came in to be staked |
| `UnbWithdrawn(wallet, amount)` | `withdrawUnb` |
| `BurnBuffered(usdc, buffer)` | a claim call, or Domains, added to the burn buffer |
| `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)` | `burnBatch`; a batch that can't swap reverts |
| `BountyFunded(route, usdcIn, unbOut)` | `fundBounty` |
| `Listings.Credited(entryId, contributor, root, rootBlock, leaf, previous)` | a claim or `show` credited an entry to a listing: the chain's registry of entries |
| `FeeSet(contributor, fee)` | `setFee` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always 0 |
| `EntryRelisted(entryId, contributor)` | `relistEntry` |
| `HoldStarted(holder, routeId)`, `HoldReleased(holder, routeId, releaseAt)` | the hold calls; `releaseAt` is always 0 |
| `Claimed(payer, agent, entryId, amount, index, passed)` | each line claimed; `passed` false for a failed line claimed past its payer's free-failure cap (R4.22, R5.2) |
| `PoolCollected(wallet, route, amount)`, `EarnedWithdrawn(who, amount)` | `collectPool`, `withdrawEarned` |
| `RootPosted(root, poster, blockNumber)` | a root's first post |

### Decimals

USDC amounts (deposits, caps, vouchers, lines, fees, escrow, earnings) are in the units of the deployment's `usdc`: 6
for Arc's USDC as an ERC-20, 18 for the node's devnet test USDC. UNB amounts are in 18. The contract never converts
between them; only the pool's quote does. The forge suites run every test on both a 6-decimal and an 18-decimal USDC
(§9).

---

## 2a. Domains: DNSSEC proofs, HTTP witnesses, the release and site policy

`constructor(settlement, anchors, escrowWait, epochLength)`, deployed just before Settlement and naming it; it makes
`FixedDNSSEC` on `anchors`. It moved out of Settlement, DNSSEC proof and release included, when Settlement had 117 bytes
left under EIP-170 and HTTP witnesses needed room. Like Settlement it has no owner and no admin.

**DNSSEC (R4.14).** `claimEscrow(domain, proof)`:

- **The record.** A TXT record at `_unbrowse.<domain>`, one of whose strings is `wallet=0x` followed by the wallet's 40
  hex digits, either case. Other strings may sit beside it. Every record in the proven set must be at that name, of
  type TXT and class IN; two different wallets in it are refused. The name proven is the one claimed, exactly: a proof
  for `example.com` reaches no host under it, each of which proves its own record. Walking up to a parent would let
  whoever runs a public suffix take every unclaimed host under it with one record.
- **The proof.** `abi.encode` of the `RRSetWithSignature[]` ENS's `verifyRRSet` takes: the signed record sets from the
  root's DNSKEY set down to the TXT set, as `@ensdomains/dnsprovejs` builds them. Anyone may submit it.
- **The verifier.** `FixedDNSSEC`, ENS's `DNSSECImpl` at commit `c76c5ad` (vendored unchanged in
  [`lib/ens-contracts`](lib/ens-contracts), MIT; see its `UPSTREAM`), made by `Domains`'s constructor with RSA/SHA-256
  (algorithm 8), ECDSA P-256/SHA-256 (13) and the SHA-256 DS digest (2), and no owner. SHA-1 is left out (RFC 8624
  retires it). Algorithm 13 uses the P-256 precompile at `0x100` (EIP-7951), as ENS's does; on a chain without it, a
  zone signed only with algorithm 13 can't prove a domain. The anchors are the IANA root's; a node refuses a live
  network's Settlement whose verifier has others (`chain::usable`).
- **The wait.** `escrowWait` epochs (14, `escrow.wait`) after a wallet is first proven, `releaseEscrow` pays it what
  accrued, and from then on each claim pays the site's share straight to it. A transfer that fails leaves that share in
  escrow, so no site can stop a claim. A proof naming another wallet replaces the first only when its signature's
  inception is later (serial-number order), and its wait starts again; a replayed older record is refused
  (`StaleProof`). An HTTP binding counts as signed when it was bound (`_bind` records the time as its inception): a
  proof replaces it when it names the bound wallet, or when it was signed after the binding, and its wait starts from
  it; an older proof naming another wallet is `StaleProof` (audit D-1).

**HTTP witnesses (R4.15, spec §85 item 6).** A round is a request (`requestDomain(domain, wallet)`, a deposit of
`deposit` USDC, `domain.deposit`, OPEN and fixed at deployment) or a re-check (`recheck(domain)`, a deposit of `RECHECK`
(1) times the largest answer deposit the first witnesses still hold, in UNB, plus its witnesses' fees in USDC):

| Step | Function | Who | What happens |
|---|---|---|---|
| enlist | `enlist(pledge, routes)`, `unenlist()` | a wallet whose own stake counts (R6.27, spec §91) on `routes`, ascending, to at least `pledge` (`ownCounted`), not left or marked | joins the witness list pledging that stake, or changes its pledge, or leaves. The list is a run of tickets that only grows: a pledge above the wallet's largest adds a ticket for the rise, any other (and coming back) reuses its tickets, so cycling adds no dead weight (audit D-2). It records the epoch the stake it enlisted with lapses at (`until`). The bond is only read, never moved |
| request | `requestDomain`, `recheck` | anyone | takes the deposit (USDC; a re-check's UNB and fees); fixes the seed block, `SEED_DELAY` (8) blocks ahead, and the list's tickets and weight |
| draw | `draw(id)` | anyone, once the seed block is mined | `WITNESSES` (5) wallets by the seed block's hash (`blockhash`, else EIP-2935's history of 8,191 blocks), each probe a point of the list's weight as it stood at the request, so a wallet's chance follows its pledge: enlisted then and still, not enlisted again since the request, its pledge reaching the point, its stake still on routes and not cooling off them (the bond less what is cooling) covering it, holding and having allowed its answer deposit, not marked, not the requester, the wallet or a live agent key of either that has signed for it (`LeanSettlement.linked`; a grant alone, which needs nothing of the key, excludes nobody), and for a re-check none of the first witnesses nor the first requester; `MAX_PROBES` (64) tries. Too few ends the round with the deposit back; a hash that is gone ends it with the deposit burned |
| commit | `commit(id, commitment(id, witness, found, salt), routes)` | a drawn witness, within an epoch of the draw | takes an answer deposit of `answerDeposit(pledge)` (`STAKE_BPS`, 10% of the pledge it was drawn with) from the witness's own UNB into `Domains` (`locked`); its own stake must still count on `routes` to that pledge, and is never touched |
| reveal | `reveal(id, found, salt)` | a witness that committed, once all have or the commit epoch is over, within the next epoch | counts its answer; `found` zero is none |
| settle | `settle(id)` | anyone, after the reveal epoch or once all five revealed | a request: `MAJORITY` (3) naming the wallet bind it (`Bound`; the backlog is the escrow then), fewer fail (`Failed`), or a DNSSEC proof came first (`Superseded`). A re-check: 3 reveals not naming the wallet overturn it (`Overturned`), else it `Stands`. Each revealer is paid `witnessFee` USDC (`domain.witness_fee`, OPEN) from the round's USDC. Answer deposits come back, except those of the witnesses who named a bound wallet. Spec §87, in both kinds of round: when 3 reveals name one wallet (the settled answer), each reveal naming another wallet loses `minorityLossBps` (`domain.minority_loss`, OPEN) of its answer deposit, burned, and has the rest back at once; a reveal of none and a witness that didn't reveal lose nothing |
| release | `release(id)` | anyone | returns the answer deposits a bound request still holds once its binding has seasoned (`SEASONING`, 90 epochs) with no re-check open, or the domain is no longer bound by it |

A re-check may be asked for until the binding seasons, and a new request for an HTTP-bound domain only once it has
(`InWindow` before). On `Overturned` the domain is unbound and its policy cleared; each first witness who named the
wallet loses its answer deposit, held here; `REPORTER_BPS` (25%) of what they lose goes to the challenger and the rest
is burned; the challenger has its UNB deposit back. No bond is touched. Shares paid to the wallet before an overturn
stay paid; later ones follow the new result. On `Stands` the challenger's UNB deposit goes in equal parts to the first
witnesses whose answer deposits are still held. Whatever the outcome, the fees a re-check's witnesses didn't take go
back to the challenger. A `Bound` or `Superseded` request returns its deposit less the fees; `Failed` and `Expired` burn
the rest: the USDC joins Settlement's burn buffer (`burnFromDomains`, R4.6). The constructor refuses a witness fee that
five times over exceeds the deposit (`FeesOverDeposit`), a zero fee or minority loss (`ZeroAmount`), and a minority
loss above the whole answer deposit (`BadShare`); every deploy names all three (no default).

**Payment.** `payee(domainHash)` is the domain's wallet once `escrowWait` epochs have passed since its proof or binding
and no re-check is open, else zero. `releaseEscrow(domain)` pays a DNSSEC-proven wallet the whole escrow, and an
HTTP-bound one only what accrued after its binding: `escrow − backlog`. The backlog waits for a DNSSEC proof.

**Site policy (R4.17).** `setSitePolicy(domain, floor, executePrice, delisted, hosts)`, by the domain's wallet only:
`hosts` at most `HOSTS_MAX` (64), each an exact lowercase host with an optional path prefix and no `*` (`BadHost`). An
HTTP-bound wallet sets an execute price or hosts only once `seasoned`: `SEASONING` (90) epochs since its binding with
no re-check open (`NotSeasoned`). `policyOf(domain)` reads it back; a change of wallet or an overturn clears it.

**Views.** `siteOf(domain)` (wallet, release epoch, DNSSEC inception, zero for HTTP), `bindingOf(domain)` (`http`,
the binding round, `backlog`, `checking`, `seasoned`), `roundOf(id)`, `depositsOf(id)` (pledges, answer deposits, USDC
and UNB in), `openOf(domainHash)`, `rounds`, `tickets(i)`, `ticketCount`, `weight`, `witnessOf(wallet)` (pledge,
capacity, last enlisting block, `until`, on), `ownCounted(wallet, routes)`, `answerDeposit(pledge)`, `locked`,
`deposit`, `witnessFee`, `epoch()`, and the constants above.

| Event | When |
|---|---|
| `DomainProven(domainHash, domain, wallet, releaseAt)` | `claimEscrow` naming a wallet the domain didn't have, or replacing an HTTP binding |
| `EscrowClaimed(domainHash, owner, amount)` | `releaseEscrow` |
| `Enlisted(witness, pledge, capacity)`, `Unenlisted(witness)` | the witness list |
| `Requested(id, domainHash, domain, wallet, by, seedBlock, recheck)` | `requestDomain`, `recheck` |
| `Drawn(id, witnesses, commitEnd, revealEnd)`, `Committed(id, witness)`, `Revealed(id, witness, found)` | the round |
| `Settled(id, domainHash, outcome)` | the round's end, whatever ended it |
| `DomainBound(domainHash, domain, wallet, releaseAt, backlog)`, `Unbound(domainHash, wallet)` | an HTTP binding, an overturn |
| `Slashed(id, witness, amount)` | a witness's answer deposit taken by re-check `id`, or `minorityLossBps` of it burned at round `id`'s settle for naming a wallet off the settled answer (spec §87) |
| `SitePolicySet(domainHash, floor, executePrice, delisted, hosts)` | `setSitePolicy` |

**Sizes** (`forge build --sizes`, runtime / creation code, in bytes; EIP-170 allows 24,576 and EIP-3860 49,152):
`LeanSettlement` 17,191 / 31,321 (7,385 bytes of room under EIP-170); `Domains` 22,020 / 36,106; `Listings` 9,001 / 9,215
(inside Settlement's creation code); `RouteStakes` 11,016 / 20,910 (its creation code carries `Checks`', 9,383 / 9,584);
`Bounties` 10,491 / 18,693; `RoutePositions` 6,267 / 12,307 with `PositionWallet` 4,202 / 4,803 (8 November 2026).

---

## 2b. Bounties: bounty stakes (spec §80, §84)

As spec §80 and §84 and chapter 8 (R8.1 to R8.31) have them in lekt9/unbrowse-papers staging. §84 replaced the
release the first audit fix built (a separate approval by the poster) with the poster's named call. UNAUDITED. No
owner, admin, reserve, founder path, oracle, price feed or swap.

`constructor(settlement, unb)`, deployed just before the Settlement it names. The adopted parameters are constants:
`BUILDER_SHARE_BPS` 5,000 (`bounty.builder_share` 0.5), `BURN_BPS` and `PLATFORM_BPS` 500 each (`bounty.burn`,
`bounty.platform`, of the stake, out of the builder's part, so the builder nets 40%), `UNIT` 1,000 UNB
(`bounty.minimum`), `RESPOND_WINDOW` 30 epochs (`bounty.respond_window`), `VEST_EPOCHS` 14 (`claims.vest`); the
withdrawal wait is Settlement's `unbondEpochs` (`claims.unbond`, 30).

| Function | Who | What |
|---|---|---|
| `post(text, amount)` | any UNB holder | locks `amount`, a multiple of `UNIT` (1,000 UNB), on intent `keccak256(text)`; no fee, no deadline; stakes stack, one id each (R8.1 to R8.3) |
| `report(id, entryId)` | the entry's builder | files its live entry against open stake `id`; nobody checks it (R8.4). A builder holds one live report per stake (`LiveReport`) and may report several stakes on an intent, one each; a (builder, route) pair a reopen barred is refused (`Failed`) |
| *(a named call)* | the poster, by its own paid call | a receipt line whose `bounty` field is `naming(id, rid)`, the stake in the high 128 bits and the report in the low (R3.14). The leaf covers it, so the voucher's signature does. When Settlement claims the line it calls `named(payer, epoch, entryId, amount, passed, bounty)` here, under `try` with `BOUNTY_GAS`. The stake is released only if all of these hold: it is open and `payer` is its poster; the report is filed against it and live; the line pays the reported entry; `epoch >= report.at`; and the line counts: passed, at least `max(entry fee, 1 unit)` (R8.26, R4.33). A release splits the stake (`split`): β·x to the builder less 5% of x burned (`BURN_BPS`) and 5% to the platform (`PLATFORM_BPS`), staked whole on the reported route in the builder's name as its ordinary stake (`LeanSettlement.bounty(…, builder)`, `RouteStakes.stakeFor`, R8.10, R8.11); the rest is staked on the entry's route as the poster's bounty stake (`RouteStakes.bounty`). If the entry is no longer its builder's live entry, or the pair is barred, the report is answered as `Called` and nothing is paid. Any other line releases nothing, and every line is paid as it says |
| `requestWithdraw(id)`, `withdraw(id)` | the poster | an open stake comes back in full `unbondEpochs` (1) after the request, once every report filed before the request is answered by a batch decline; reports filed after it neither hold it nor can burn it; a release before then still pays (R8.6) |
| `reopen(id)` | anyone | a released stake whose route failed (`failureOf`: entry dark, or moved to an earlier lister): what is still on that route comes off it uncooled, back to the bounty as an open stake; the failed (builder, route) pair is barred on it and every earlier report is void (R8.5). The next named call releases what remains, paid as any: a 20,000 stake leaves 10,000, then 5,000, 2,500, 1,250, each next builder netting 40% of it (sim table 4) |
| `decline(rid)`, `declineThrough(id, rid)` | the poster | free, public and final (`Declined(id, rid, batch)`, R8.28, R8.31): one live report, or every live report on stake `id` filed up to `rid`, one transaction however many |
| `burnSilent(rid)` | anyone | the whole open stake burned when live report `rid`, filed before any withdrawal request, got neither a claimed named call nor a decline within `RESPOND_WINDOW` (30) epochs (R8.28) |
| `statusOf(rid)` | anyone | Live, Declined, Void (filed before the last reopen), Called or Released |
| `fund(route, amount)` | Settlement only | `amount` UNB, bought with what `route`'s pool held while no stake counted there (`LeanSettlement.fundBounty`, docs/STAKE-ROUTES.md rule 6), waits on the route (`fundOn`). The next repair bounty posted naming a break report on that route takes all of it (`postRepair`, `fund` in its record); on that bounty's release the fund is staked whole for the builder on the reported route, beside the builder's part. It never goes to a poster: a withdrawn or burned repair bounty gives it back to wait on its route. `Funded`, `FundTaken` |

Settlement's hook: `bounty(who, amount, from, to, builder)`, only `bounties`, stakes `amount` UNB drawn from them on `to`
in `who`'s name, as its ordinary stake for a builder and as bounty stake for a poster, both at the route's early weight
then; with `from` set it takes `who`'s bounty stake off the failed route `from` and sends that UNB back to the bounties
(R8.5). The route stakes keep `bountyOn[route][wallet]`, the bounty part of a wallet's stake: `unstakeFrom` takes it off
first, so stake staked later can't shelter under it.
Self-dealing only moves the poster's own UNB less the 10% burn and platform (R8.29, `Unb.bounty_self_dealing_loses`).

The claim's hook is the call in `_claim`, made for a line whose `bounty` is set. It runs `try Bounties.named{gas:
BOUNTY_GAS}(…)` after checking `gasleft() >= BOUNTY_GAS + BOUNTY_GAS / 32`. `BOUNTY_GAS` is 1,000,000, about twice a
release on cold storage (`test_theReleaseFitsItsGas`: 512k).
- Nothing `named` does can stop the line being paid. It returns early on every line that doesn't release, and the `try`
  catches anything else.
- The claim's sender can't starve the release while the line is still paid. A claim sent with less gas reverts whole
  (`LowGas`, `test_aNamedClaimStarvedOfGasRevertsWhole`). Without that check, a claimer could send just enough gas for
  the inner call to run out and the claim to succeed, and `eth_estimateGas` would find that amount.

## 2c. Breaks: the staker who leaves proves the break (spec §96, PROPOSED)

As spec §96 proposes it (lekt9/unbrowse-papers PR #91, not adopted). UNAUDITED. `Bounties`' constructor makes it
(`breaks`), so no deploy script changes. It holds no token and moves none. The constants are the proposed values of
parameters that are OPEN in spec §96.4: `VOID_WINDOW` 30 epochs (`break.void_window`), `MIN_EXIT` 1,000 UNB
(`break.min_exit`) and, in `Bounties`, `PROVER_SHARE_BPS` 1,000 (`break.prover_share`).

| Function | Who | What |
|---|---|---|
| `reportBreak(v, sig, line, proof)` | a verifier that left the route | the caller checked the route through the entry (`RouteStakes.checkedAtOf`), has none of its stake on it (`stakeOf`) and at least `MIN_EXIT` cooling from it (`checkOf`), and shows a failed line of its own voucher on another identity's entry, at least the entry's fee, inside Settlement's claim window. One open report per entry (`openOn`). The line is checked against `voucherDigest`, the agent's grant (`termsFor`, its expiry and `revokedAt`) and `lineLeaf`; nothing is claimed, spent or charged (R4.34, R8.36) |
| `voidBreak(id, v, sig, line, proof)` | anyone | a passed counting line on the entry, of a voucher epoch no earlier than the report's, paid by an identity other than the entry's contributor, within `VOID_WINDOW` of the report: the report is void, final (R8.37) |
| `confirm(id, v, sig, line, proof)` | a poster | its own failed counting line on the entry, while the report is not void (`confirmedBy`, R8.38) |
| `standing(id)`, `breakOf(id)`, `openOn(entry)` | anyone | what clients demote by (R5.23) |

`Bounties.postRepair(text, amount, brk)` posts a bounty stake naming a standing report. Its poster's named call
releases it only after `confirmedBy(brk, poster)`, and never on the broken entry; until then the call answers nothing
and the report stays live. On release, `PROVER_SHARE_BPS` of the stake goes in UNB to the report's reporter, out of the
poster's kept part, once per repair bounty (`proverPaid`); the builder still nets 40%. A void after a confirmation does
not stop that poster's release.

Events: `BreakReported`, `BreakVoided`, `BreakConfirmed`, `Bounties.RepairPosted` and `Bounties.ProverPaid`.
`RouteStakes` emits `RouteStake(route, counted, warming)` after every stake, unstake, release or bounty move (R8.40).

Tests: `test/lean/Breaks.t.sol`, including a false report and two washes (§96.2): against an honest poster the owner
of the reporter and the builder recovers nothing; an owner that is also the poster gets back 90% of what it posted.

## 3. Bond, the route pool arithmetic

[`src/lean/Bond.sol`](src/lean/Bond.sol) is a library of pure functions, matched to the machine-checked proofs in the
papers' `formal/UnbPool.lean` (not in this repository). It keeps its name for the proofs that cite it: there is no bond,
withholding, vesting or forfeit any more, and their functions are gone. Shares are basis points, rounded down.

| Function | What it gives |
|---|---|
| `capacity(k0, gamma, clean)` | proved and tested, not called by `LeanSettlement` yet |
| `accStep(p, total)`, `accPay(s, delta)` | the running sum's step `⌊p·10³⁶/total⌋` (zero with no stake: then the route holds `p` for its bounty), and a stake's earnings `⌊s·delta/10³⁶⌋` (`UnbPool.accPay`, `acc_payouts_within_pool`) |

---

## 3a. RouteStakes, RoutePool and Checks: stake, checks and the pools

Spec §71, §73 and §91, rules R6.24 to R6.29 and R6.38, and [docs/STAKE-ROUTES.md](../docs/STAKE-ROUTES.md). Picks don't
change: clients pick by results and no client reads stake. Every rule here moves money, so every rule here is in the
contract. There is no fraud proof, forfeit, freeze, mark, takedown, juror or vote (Lewis, 8 November 2026): a staker's
only risk is the route's demand.

**Stake (R6.24).** A wallet stakes UNB on any route, entry or not, with `RouteStakes.stakeOn(route, amount)`: its own
UNB Settlement holds first, then a top-up it sends (R6.23). Settlement stakes a builder's part of a released bounty
(`stakeFor`, R8.10) and a poster's rest (`bounty`, R8.27) on the bounty's route. What a wallet has assigned (`assigned`:
staked and cooling) is all its own UNB. A route is keyed as the node keys it, `keccak256("unbrowse/entry/" ‖ routeId)`
(`Listings.routeKeyOf(routeId)`), whatever body serves it.

**Cooling.** `unstakeFrom` stops the stake earning at once and moves it to `cool` for `claims.unbond` epochs (one);
`release` frees it after, and `LeanSettlement.withdrawUnb` pays it out. A removal made while an earlier one cools
restarts the wait for both.

**Checks (R6.27, R6.29, §73.5 item 2).** A claimed passed line on a route is a check for its contributor when another
identity paid it (Settlement passes the line's route, contributor and payer to `line`). It is a check for its payer only
when the claim carries the entry's signed listing and its terms in full, and the line paid another identity's entry at
least the price those terms list: `Checks.check`, or `Listings.showAndClaim` with each listing's terms beside it
(`Checks.showChecks`). `Checks.listedPrice(entry, listing, sig, terms)` checks the listing is the entry's, signed by the
entry's contributor, and that `keccak256(terms)` is the listing's `terms` hash, then reads the price (`priceOf`) from
the canonical JSON the node signs (`listing.rs`). A line under `MIN_CHECK_CENTS` (one cent) is never a check (audit
R-8). A check counts the wallet's stake on the route until it is taken off (spec §91): no timer, no refresh. Each
wallet's first check through each entry is kept (`checkedAtOf`): a break report reads it (§2c, R8.36). Stake staked
before a check warms and counts from that epoch's close; a wallet stakes and then checks.

**Fresh payer wallets (§73.5 item 5).** `Checks.check(voucher, agentSig, line, proof, staker, stakerSig, listing,
listingSig, terms)` lets a payer wallet claim its own line, carrying the staker's EIP-191 signature over
`Checks.payerDigest(staker, payer)` (it names the route stakes' address, as it did when the court held it); the line
checks the route for the staker. Only the payer may send it. A position's wallet answers ERC-1271 for this digest alone
(`PositionWallet.isValidSignature`).

**The early weight (R6.38, spec §93, rule 4).** The pool pays counted weight: `a · earlyMult(paid) / B`, where `paid` is
the route's paid use (the prices of its claimed counting lines), `M` 12x and `H` 693 USDC (`EARLY_MULTIPLIER_BPS`,
`EARLY_HALFLIFE_USDC`). A stake's weight is fixed once: for stake staked before the wallet's first check on the route,
at that check, when it starts to count (`pend` until then, weighing its UNB); for stake added after it, when added; and
for bounty stake, staked for a builder or poster who may never have paid for the route, when staked. Taking stake off
removes weight in proportion. `weightOf` reads a wallet's weight, the route's paid use and the multiplier now.

**The pool and the warm-up (R6.26, rules 1 and 6).** The whole of each line's contributor share goes to the route's
pool, paid pro rata to counted weight through one running sum per route, rounding down, the dust staying in `held`.
While no weight counts on the route, the pool holds what it is paid (`idle`, part of `held`, `idleOf`) for the route's
bounty: `LeanSettlement.fundBounty` buys UNB with it and takes it out (`takeIdle`). No stake that counts later is paid it.
Stake added or warmed in epoch `t` counts from the close of `t`, so no claim made in `t` pays stake added in `t`. A
claim on a route idle a thousand or a million epochs costs the same (`test_aRouteIdleForAThousandEpochsClaimsInBoundedGas`).
`LeanSettlement.collectPool(route)` pays the earnings in full.

**No delegation (spec §89).** UNB enters stake only as the wallet's own: what it stakes, a bounty release's builder part
and a poster's rest. There is no vault, no commission and no delegators' part.

**Why `Checks` is its own contract.** RouteStakes makes it in its constructor, as it made the court, so the deploy order
and Settlement's address checks are unchanged; `Checks.check` calls Settlement's `claimBatch` and then the route stakes'
`checkFor`, which only it may call.

| `RouteStakes` | Who may call | What it does |
|---|---|---|
| `stakeOn`, `unstakeFrom`, `release` | the wallet | stakes; takes it off to cool; frees cooled stake. `Staked(wallet, route, delta, staked, assigned)`, `RouteStake(route, counted, warming)` |
| `line(...)`, `collect(route, who)`, `stakeFor(...)`, `bounty(...)`, `takeIdle(route, amount)` | Settlement only | a claimed line's pool part and checks; a collection; bounty stake; a route's held income bought for its bounty |
| `checkFor(route, staker, entry, payer)` | `Checks` only | a payer's check |
| `holdRoute`, `releaseHold`, `holding` | anyone | a public note that a node serves an entry |
| `stakeOf`, `checkOf`, `checkedAtOf`, `weightOf`, `heldOn`, `routePool`, `idleOf`, `assigned`, `cooling`, `bountyStakeOf`, `earlyHalflife` | view | the books |

| `Checks` | Who may call | What it does |
|---|---|---|
| `check(...)` | anyone when the staker is the payer (spec §76.2 item 2); the payer wallet otherwise | a check for a staker, carrying the entry's signed listing and terms |
| `showChecks(...)` | `Listings` only | the checks of a `showAndClaim` |
| `listedPrice(entry, listing, sig, terms)`, `priceOf(terms)` | view | the price an entry's signed listing lists |
| `signedFor(wallet, digest, sig, live)` | view | whether a signature speaks for a wallet: its own (ERC-1271 for one with code), or an agent key it granted in Settlement (spec §76.2 item 1); live, as a listing's first claim needs, or ever granted, as the listed price takes it |
| `payerDigest(staker, payer)` | view | what a staker signs for a fresh payer's checks |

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

## 5. No account contract

There was one, `UnbrowseAccount`, an EIP-7702 delegate whose only job was letting a sponsor pay the gas of writes a
node's key signed. With the sponsor removed (spec §76) it is gone too. A node's key is a plain EOA, and it batches its
own writes through Arc's Multicall3From, which keeps the key as each call's sender (`rpc::batch`).

## 6. UNB

UNB is the stake token: 18 decimals on every network (`chain::named` refuses a UNB that isn't).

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
  the native gas balance, 6 decimals as an ERC-20 (the native balance itself counts in 18). Fees, deposits and gas are
  one balance.
- **Devnets and tests** use [`src/lean/USDC.sol`](src/lean/USDC.sol): "Devnet USDC" (`USDC`), `ERC20` and `Ownable`,
  with its decimals set in the constructor and an owner-only `faucet(to, amount)`. The node's devnet deploys it with
  18 decimals (6 with `UNBROWSE_DEVNET_USDC_DECIMALS=6`).

Neither test token is ever deployed beside a network's own: a network file that names a token is used as it is.

---

## 8. Invariants

[`test/lean/Invariants.t.sol`](test/lean/Invariants.t.sol) drives Settlement and its pool the way the network does,
from a handler (`SettlementHandler`) that deposits and withdraws, claims batches of paid lines from three payers on
random entries with random servers (including the payer and its agent naming themselves, and a seeder with no hold
record), buys stake, takes it off and withdraws the UNB that cooled, delists and relists entries, withdraws earnings,
lets quiet epochs pass, and has third parties trade and provide liquidity in between, and wallets stake on the three
routes and collect from their pools. The first contributor starts with stake on its own route, a verifier with no entry
stakes on the second route and checks routes by paying for lines and claiming them itself, and the main payer tops its
deposit up when it runs low, so every run gets stake checked and earning. Every invariant runs twice:
`SettlementInvariants` on an 18-decimal USDC and `SettlementInvariantsSixDecimals` on a 6-decimal one.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUnbCoversEveryBond` | Settlement's UNB is at least every wallet's own UNB, staked or cooled off |
| `invariant_settlementUsdcEqualsItsLiabilities` | Settlement's USDC is exactly its deposits, escrow, earnings not yet withdrawn, burn buffer and what the route pools hold, for their stakers and for each route's bounty |
| `invariant_aClaimDrawsExactlyItsLinesFromTheDeposit` | a claim draws on its payer's deposit exactly the lines' total |
| `invariant_aWalletWithdrawsExactlyWhatItHeld` | a wallet withdraws exactly the own UNB that cooled off its routes, and exactly what it earned, never more |
| `invariant_poolReservesAreItsBalances` | the pool's reserves equal its balances |
| `invariant_settlementLeavesThePoolNoAllowance` | Settlement's allowance to the pool is zero between calls |
| `invariant_aPayerNeverEarnsTheServingShare` | a payer naming itself or its agent as server earns nothing |
| `invariant_theBurnBatchesOnceAnEpochWithinItsCap` | a burn batch swaps at most 0.5% of the pool's USDC, never twice an epoch, and one that can't swap moves nothing |
| `invariant_routePoolsPayWithinThePool` | on every route, what the stakers can collect is never more than the pool holds |
| `invariant_stakeStaysWithinTheBond` | what a wallet has assigned is the sum of its route stakes and its cooling stake, its stake is never more than the UNB it holds, and collecting pays exactly what it had earned |
| `invariant_freeFailuresAreNeverCharged` | a failed line is charged only past the free-failure cap, and every one past it can be |
| `invariant_theRouteStakesHoldNoUnb` | the route stakes hold no UNB at all: every stake is in Settlement, as the wallet's own |

`afterInvariant` checks the run did its job: claims were made, some named the seeder and some named the payer,
contributors delisted, wallets withdrew earnings, the burn batch ran, wallets staked, some collected from a pool, the
verifier checked routes, and failed lines were charged past the cap and refused within it. The fuzz settings are in
[`foundry.toml`](foundry.toml) (`[fuzz] runs = 512`); forge's invariant defaults apply otherwise.

[`test/lean/DomainsInvariants.t.sol`](test/lean/DomainsInvariants.t.sol) drives the domain proofs the same way
(`DomainsHandler`, on a 6-decimal USDC): lines claimed on two domains' routes, HTTP requests whose five witnesses answer
honestly, falsely or not at all, re-checks, DNSSEC proofs naming one wallet or another (the verifier's answer stood in
for), releases, witnesses unstaking, and quiet epochs.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUsdcEqualsItsLiabilities` | with domain proofs in play, Settlement's USDC is still exactly its deposits, escrow, earnings, burn buffer and route pools |
| `invariant_escrowIsWhatAccruedLessWhatWasReleased` | each domain's escrow is every site share claimed while it had no payee, less what was released |
| `invariant_witnessingNeverTouchesABond` | no request, draw, answer, settle, re-check or release ever moves a witness's own UNB in Settlement |
| `invariant_theBacklogMovesOnlyOnDnssec` | an HTTP-bound domain's escrow never falls below its backlog, and a release to an HTTP-bound wallet leaves exactly the backlog |
| `invariant_domainsHoldsExactlyTheOpenDeposits` | `Domains` holds exactly the deposits of open rounds and the answer deposits still at stake, and nothing else |

The same properties are checked against a running network in the Antithesis harness
([docs/TESTING.md](../docs/TESTING.md)).

---

## 9. Build, test and measure gas

Foundry, with solc 0.8.28, `via_ir`, the optimizer at 200 runs and the `cancun` EVM ([`foundry.toml`](foundry.toml)).
`lib/` vendors forge-std and OpenZeppelin Contracts.

```sh
cd unbrowse-settlement
forge build                                  # about 2.5 minutes cold (via_ir)
forge test                                   # every suite
forge test --match-path 'test/lean/*'        # the lean contracts only
forge test --match-contract SixDecimal       # the 6-decimal runs
forge test --match-path test/lean/Invariants.t.sol
forge test --match-test http                 # the HTTP domain proofs
forge test --match-path 'test/lean/*' --gas-report
```

| Suite | File | Covers |
|---|---|---|
| `LeanSettlementTest`, `LeanSettlementSixDecimalTest` | `test/lean/Settlement.t.sol` | every Settlement function, the split (fuzzed: `testFuzz_split_theSharesSumToTheFee`), earnings paid in full, a delegated node writing with no gas of its own, the burn batch and the pool's failure modes (`BrokenPool`), the route pools and checks, escrow and DNSSEC proofs against a signed test zone and ENS's real 2019 chain, and HTTP witnesses (`test_http_*`, `testFuzz_http_*`) |
| `BondTest` | `test/lean/Bond.t.sol` | the pool's running sum and the capacity, fuzzed against the proofs |
| `RoutePoolTest`, `EarlyWeightTest` | `test/lean/RoutePool.t.sol`, `test/lean/EarlyWeight.t.sol` | the route pools' books on their own: checks fuzzed against a model that pays every claim to every counted stake by a loop (with idle stretches of 1,000 epochs) and holds the rest for the bounty, bounded gas on a route idle 1,000 or 1,000,000 epochs, self-paid and unpriced lines, cooling, the first check through each entry; and the early weight, fixed at the first check, when added after it, or when staked for bounty stake |
| `ListingsCheckTest` | `test/lean/Listings.t.sol` | checks at the listed price: a dust-priced copy, canonical terms, fresh-payer checks |
| `RoutePositionsTest` | `test/lean/RoutePositions.t.sol` | positions: mint, check, count, collect, transfer, cooling and withdrawing, the weight at the first check, bounty stake kept out |
| `BreaksTest` | `test/lean/Breaks.t.sol` | break reports, repair bounties, and a route's held income bought for its next repair bounty |
| `UnbPoolTest`, `UnbPoolSixDecimalTest` | `test/lean/Pool.t.sol` | the stand-in pool |
| `SettlementInvariants`, `SettlementInvariantsSixDecimals` | `test/lean/Invariants.t.sol` | §8 |
| `DomainsInvariants` | `test/lean/DomainsInvariants.t.sol` | §8, the domain proofs |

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

The forks only read code and state from Arc testnet's public RPC. Every transaction goes to the local fork. The
figures, and the node-side claim test, are in [docs/MONEY.md](../docs/MONEY.md) §8.

---

## 10. How the node carries the contracts

The node doesn't compile Solidity. It embeds the forge artifacts of the deployable contracts, copied into
[`unbrowse-node/app/contracts/`](../unbrowse-node/app/contracts): `LeanSettlement.json`, `RouteStakes.json`, `Domains.json`,
`UNB.json`, `USDC.json`, `UnbPool.json`, `V4UnbPool.json` (the adapter a mainnet deploy puts over UNB's v4 pool) and
`Bounties.json` (deployed with every Settlement, and called as the bounties its Settlement names). There is no leak
verifier any more: `artifacts.py` no longer copies the two SP1 artifacts, and `runtime-manifest.py` records `Checks` in
the court's place. `FixedDNSSEC` needs no artifact of its own: `Domains`'s creation code makes
it, and the node reads its `anchors()` through a one-function interface. `chain/` turns each into typed bindings with alloy's `sol!` macro, ABI and
bytecode included, so the node can deploy and call them.

After changing a contract, rebuild and copy the artifacts:

```sh
cd unbrowse-settlement && forge build
python3 script/artifacts.py          # copies every artifact the node embeds (its list is the one place they're named)
python3 script/runtime-manifest.py   # and what their deployed code must be
```

CI runs `script/artifacts.py --check`: an embedded artifact whose ABI or code isn't this build's fails it.

On 3 November 2026 `Bounties`, `Domains`, `LeanSettlement` and `RouteStakes` were copied again for the audit fixes,
and again for spec §87 and the open values' constructor checks (`Domains`, `RouteStakes`; `Bounties` and
`LeanSettlement` change only in metadata).
On 4 November 2026 `RouteStakes`, `LeanSettlement` and `Domains` were copied again for spec §89 (no delegation), `Bounties` with them (metadata only).
On 5 November 2026 `Bounties` (which now carries `Breaks`' creation code) and `RouteStakes` were copied again for spec §96 (proposed).
On 5 November `LeanSettlement` was copied again for held withholding (`stakeHeld`, spec §92 item D9).
On 5 November 2026 `RouteStakes` and `LeanSettlement` were copied again for spec §93 (early earned stake weighs more).
On 7 November 2026 `LeanSettlement` and `RouteStakes` were copied again for stake routes, phase 1 ([docs/STAKE-ROUTES.md](../docs/STAKE-ROUTES.md), not yet decided): the whole contributor share to the route's pool, the early weight for every stake. `RoutePositions` has no artifact yet: the node doesn't deploy it.
On 8 November 2026 `LeanSettlement`, `RouteStakes`, `Bounties` and `Domains` were copied again for phase 2 (no fraud, no
skills, no bond, a one-epoch unbond, the weight at the first check, held income to the route's bounty). The node's
`chain::deploy_as` and `chain/conform.rs` still deploy and read the old set (a leak verifier, `FraudCourt`): they change
with the node's phase 2 work.
The others are unchanged since 31 October, when the artifacts were copied from a fresh `forge build` for the route
pools (spec §71). The landing site's
worker tests carry their own copy (`test/fixtures/contracts/` in unbrowse-landing), copied from the same directory.

`chain::deploy_as` deploys them in this order, signed by one key that becomes `platform` and nothing more:

1. the test USDC, unless the network file names one;
2. the test UNB, unless it names one;
3. a stand-in `UnbPool`, unless it names a pool, then mints what it can, approves and seeds it (`addLiquidity`);
4. *(until the node's phase 2 work: the leak proof's verifier, which this build no longer has)*;
5. `RouteStakes`, naming the address the key's third contract from here will have;
6. `Domains`, naming the same address, whose constructor makes `FixedDNSSEC` on `ROOT_ANCHORS`;
7. `Bounties`, naming the same address (every deployment ships them, R8.11);
8. `LeanSettlement`, whose constructor checks that all three name it.

A deployment records a hash of the contracts' code (`Deployment.code`, `chain::code_hash`). When the embedded
contracts change, a devnet deploys new ones by itself (`Devnet` start, `chain/`).

On a live network that record decides nothing: the node reads what runs there (`chain/conform.rs`). From the Settlement
the network file names, it walks every contract the deployment is made of, as the chain names them: Listings,
FailureCap, RouteStakes, FraudCourt and its leak verifier, Domains, FixedDNSSEC, Bounties, Breaks and the pool (until the
node's phase 2 work reads `Checks` in the court's place, with no verifier). Each must
hold this build's code, and they must name each other. The verifier must be Groth16's, on the pinned leak program, and
unbonding must be `UNBOND` epochs. A deployment that fails is refused: "… was deployed from other contracts than this
node's; update the node". So changing a contract's code means a new deployment, a new network file, and a release every
node takes. A change to a comment doesn't: it only moves the compiler's metadata, which the check leaves out.

The code each contract must have is in `app/contracts/runtime.json`: its size, what to blank (its immutables and the
metadata) and the SHA-256 of the rest. Write it after copying the artifacts; CI holds it to the sources:

```sh
cd unbrowse-settlement && forge build && python3 script/runtime-manifest.py
```

The check doesn't reach storage a modified constructor wrote, which only the creation transaction shows, or the values a
deploy chooses (Settlement's platform address and the open values). On mainnet UNB is the network's own token, held only
to the pool's pair.

Before a release, run `cargo test -p unbrowse-node-app shipped_networks -- --ignored`: it reads each network the build
ships and fails if its contracts are older than the build's.

---

## 11. The Phase 1 contract

The earlier design (UNB credits, an epoch job posting Merkle roots of payouts, a council approving each epoch, disputes,
skill bonds and a 55 / 30 / 5 / 10 split) was never deployed by the node and nothing depended on it. It was removed;
`git show df2ae10b:unbrowse-settlement/src/Settlement.sol` has its last version, with `src/lib/Split.sol`,
`script/Deploy.s.sol` and its tests beside it.

[MIGRATION.md](MIGRATION.md) is the record of how the lean contracts moved to the current economics.

## 12. Not built

- The reserve never staking or funding another wallet's stake (R10.9): the contract has no reserve address to refuse. Delegation was retired by spec §89.
- Moving stake when its ERC-8004 identity changes owner (R6.21).
- Proof of personhood (R1.33), which the spec uses only for shared reputation.
- What happens to escrow never claimed (R4.16, OPEN).
- The real UNB/USDC pool. `UnbPool` stands in; a deployment's pool is fixed, so the real one comes with a new deployment.
- Capacity limits per wallet (`Bond.capacity` is proved and not enforced). When they are, clean fees count the full
  contributor share of a wallet's lines, whatever the route pool took (R6.12, R6.26).
- Checking the free-failure counts (R4.21): `lines` and `passedLines` are the payer's own signed word. A payer that
  signs a high `passedLines` hides its failures; only clients' estimates (R5.11) and servers declining such payers
  (the τ gate) bound it.
- Paying execute prices (R4.11). `Domains.setSitePolicy` stores a site's price; an execute line, a site's own price,
  has no entry kind here yet. There are no skill lines (Lewis, 8 November 2026).
- The repair slice (docs/STAKE-ROUTES.md rule 7): its 50% isn't decided. `LeanSettlement._toBounty` is the path it will
  take.
- Relayed writes paid in UNB (spec §24.3). There is no relayer or sponsor: every write is its writer's, in USDC (spec §76),
  and spec §79 retired the relayer and pay on fetch outright.
- The node posts, reports, verifies, declines and withdraws bounty stakes (`unbrowse-node bounty …`), but nothing on it
  calls `reopen`, `burnSilent` or `collect` yet: anyone may, by hand.
- From the 2026-11-02 audit, still open: a listing's `site` is the contributor's word on chain (D-5). Nodes don't run
  a fetched body whose call goes to another site than its listing names (`recipe::into_route`), so no honest payer's
  line pays it, but a payer that skips the node can; closing it on chain needs a proof that binds a route's hosts to
  its site. Inside `CREDIT_FINAL_EPOCHS` an earlier root still takes a content's credit (R2.18 as written), so a
  squatter with a guessed body can still take an entry in its first 7 epochs (D-3), and a copier that pays a line of its own on its copy, from a second wallet of its own, in the same `showAndClaim` that first shows it opens the window itself: the original must then contest within 7 epochs (finding 7b; a node contests for its own listings, `listing::contest`). Since the external security review round 3, 2026-11-04, only a passed line paying at least the contributor's fee, from another payer than the contributor, opens it (`LeanSettlement._claim`, `Listings.creditPaid`): a line of nothing, or one the copier pays its own entry, opens nothing. The 18 Lows and 15 Infos of the
  report are not addressed here.

- From the external security review round 3, 2026-11-04: a round's draw goes on over as many calls of `draw` as it
  takes (`MAX_PROBES` each, `MAX_DRAW_PROBES` in all), so dead weight on the witness list (wallets that left, lowered
  their pledge or can't post) no longer ends a round with too few witnesses after one call. Still open, proposed to
  Lewis (economy design, spec §85 item 6 and §87): a wallet takes one seat whatever its pledge, so splitting stake
  across wallets wins seats; and a site that controls what each witness fetches can make honest witnesses the losing
  minority, or have a re-check overturn their binding, and take a share of their answer deposits.

### The 2026-11-02 audit fixes

`/home/deck/work/audits/unbrowse-core-contracts-2026-11-02/REPORT.md` found 4 Highs and 11 Mediums; each fix has a
regression test built from its PoC's walk, named for the property that stops it.

| Finding | Fix | Test |
|---|---|---|
| B-1 (High) | the release is the poster's named call (spec §84): its own signed line names the stake and the report, and the claim releases; a declined report never releases. The first fix here, a separate `release` approval or `releaseFor` signature, is gone | `BountiesAttacks.t.sol` |
| B-2 (High) | a (builder, route) that failed on a stake is never paid on it again; a reopened stake takes only reports from after the reopen | `BountiesAttacks.t.sol` |
| R-1 (High), R-3 (High) | about the fraud court's evidence; gone with the court (8 November 2026) | |
| B-3 | reports per stake; `declineThrough` declines a stake's reports in one write; one live report per builder and stake; reports after `requestWithdraw` neither hold it nor burn the stake | `BountiesAttacks.t.sol` |
| S-1 | a passed line counts (spent, renewal) only if it pays at least the entry's fee and not zero | `BountiesAttacks.t.sol` |
| S-2 | a fresh identity has no stake and earns nothing from a pool | `SettlementAttacks.t.sol` |
| R-2 | `delegate(wallet, amount, routes)` splits first | delegation retired by spec §89; the test is removed |
| R-5, R-7 | about freezes and fraud evidence; gone with the court (8 November 2026) | |
| R-8 | a check pays at least `MIN_CHECK_CENTS` | `test_aCheckPricedAtDustChecksNothing` |
| D-1 | an HTTP binding's inception is its bind time | `test_aDnssecProofSignedBeforeTheBindingIsStale` |
| D-2 | a returning witness takes its old slot | `test_enlistCyclingReusesTheSlot` |
| D-3 | credit final after `CREDIT_FINAL_EPOCHS` (partly: see above) | `test_aFinalCreditCantBeTakenByAnEarlierRoot` |
| D-5 | node-side check only (see above) | `recipe::a_body_never_runs_under_a_site_it_doesnt_call` |
| 2026-11-04 #7a | a witness is excluded as a key of the requester's or wallet's only while that key is granted, unrevoked, unexpired and has signed for it (`linked`) | `test_http_aClaimantCannotExcludeWitnessesByGrantingThemKeys`, `test_http_aRevokedOrExpiredKeyNoLongerLinksAWitness` |
| 2026-11-04 #7b | the credit window opens at the first paid use or the first correction, not at a `show` | `test_aCopyShownBeforeTheFirstClaimNeverBecomesFinal`, `test_aCreditGoesFinalAfterAPaidPlainClaim` |

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0), OpenZeppelin Contracts (MIT), ENS's DNSSEC
oracle (`lib/ens-contracts`, MIT) and ENS's Buffer library (`lib/ensdomains-buffer`, BSD-2-Clause), each with its own
licence file; the two ENS ones also carry an `UPSTREAM` naming the commit and each file's hash.
