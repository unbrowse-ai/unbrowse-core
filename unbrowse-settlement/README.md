# Unbrowse Settlement

The contracts a node deploys and calls. Payers deposit USDC, their agent keys sign running vouchers off chain, and
whoever a receipt line pays claims it on chain. Each fee splits five ways, and the contributor's share splits again
between the entry that served and the stake on its route. A contributor's and a server's share fills their UNB entry
bond through a pool, then vests. This file covers each contract: what it holds, every external
function and who may call it, its events, its invariants and its decimals. It ends with how to build, test and measure
gas, and how the node carries the compiled contracts.

What each write costs, and where a fee goes from a node's side, is in [docs/MONEY.md](../docs/MONEY.md). How the
contracts are deployed for a network is in [docs/OPERATIONS.md](../docs/OPERATIONS.md). How the contracts fit into the
whole system is in [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md) §8.

- [1. The contracts](#1-the-contracts)
- [2. LeanSettlement](#2-leansettlement)
- [3. Bond, the bond arithmetic](#3-bond-the-bond-arithmetic)
- [3a. RouteStakes, RoutePool and FraudCourt: verifiers and fraud](#3a-routestakes-routepool-and-fraudcourt-verifiers-and-fraud)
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
| `LeanSettlement` | [`src/lean/LeanSettlement.sol`](src/lean/LeanSettlement.sol) | deposits, agent keys, entries credited from listings, roots, claims, the split (a detail line's five ways, a skill line's three), bonds and leaving, vesting, each domain's escrow, collecting from route pools | always |
| `Domains` | [`src/lean/Domains.sol`](src/lean/Domains.sol) | who a domain's escrow and site powers belong to: DNSSEC proofs (R4.14), HTTP witnesses (R4.15), the one escrow release, and site policy (R4.17) | always, just before Settlement, naming it |
| `RouteStakes` | [`src/lean/RouteStakes.sol`](src/lean/RouteStakes.sol) | stake on routes, checks, each route's pool, convictions, frozen backers and marks (R6.24 to R6.34): the books, over `RoutePool` | always, just before Settlement, naming it |
| `FailureCap` | [`src/lean/FailureCap.sol`](src/lean/FailureCap.sol) | the free-failure cap (R4.20 to R4.25): each payer's paid lines and failed lines over 30 voucher epochs, from its claims and its vouchers' counts; a failed line within ρ·max(n, N) is recorded and pays nobody, one past it pays as a passed line | by RouteStakes's own constructor, for the Settlement it names (`LeanSettlement.failures`) |
| `Bounties` | [`src/lean/Bounties.sol`](src/lean/Bounties.sol) | bounties (spec §80, §84): UNB stakes on an intent, released only by the poster's named call, a paid call to a reported entry whose line names the stake and the report, as Settlement claims it; split to the builder's bond and the poster's route stake (§2b) | always, just before Settlement, naming it (R8.11, decided 4 November 2026) |
| `FraudCourt` | [`src/lean/FraudCourt.sol`](src/lean/FraudCourt.sol) | committed fraud proofs, `markBroken`, the jurors' accident vote, and checks from a fresh payer wallet (§73.5) | by RouteStakes's own constructor |
| `Listings` | [`src/lean/Listings.sol`](src/lean/Listings.sol) | signed listings shown at first claim: checks the listing's signature against its ERC-8004 identity and its place in a posted root, and credits its content to the earliest one shown ([docs/LISTINGS.md](../docs/LISTINGS.md)); the only way an entry is listed. A listing that names no site is a skill's. | by Settlement's own constructor |
| `FixedDNSSEC` | [`src/lean/dnssec/FixedDNSSEC.sol`](src/lean/dnssec/FixedDNSSEC.sol) | ENS's DNSSEC oracle with its algorithms fixed and no owner: checks the DNSSEC proofs, and reads the wallet a proven record names and a domain's canonical form (`walletOf`, `canonicalDomain`) | by `Domains`'s own constructor |
| `Bond` | [`src/lean/Bond.sol`](src/lean/Bond.sol) | a library: the bond price, withholding, vesting and the route pool's split and running sum | inlined into `LeanSettlement` and `RouteStakes` |
| `RoutePool` | [`src/lean/RoutePool.sol`](src/lean/RoutePool.sol) | a library: the route pools' books, checks, the warm-up, cooling, and the backing freeze | inlined into `RouteStakes` |
| `IUnbPool` | [`src/lean/IUnbPool.sol`](src/lean/IUnbPool.sol) | the six calls Settlement makes of a UNB/USDC pool | (an interface) |
| `UnbPool` | [`src/lean/Pool.sol`](src/lean/Pool.sol) | a stand-in constant-product pool with a 4% fee | unless the network file names a pool |
| `UNB` | [`src/lean/UNB.sol`](src/lean/UNB.sol) | a test UNB with an owner-only faucet | unless the network file names a UNB |
| `USDC` | [`src/lean/USDC.sol`](src/lean/USDC.sol) | a test USDC with an owner-only faucet and decimals set at deploy | unless the network file names a USDC |

On Arc, both networks' files name Arc's own USDC (`0x3600…0000`, `unbrowse-node/app/networks/*.json`, `existing`).
Neither names a UNB. On mainnet the operator names Unbrowse's own UNB on the deploying machine with
`UNBROWSE_ARC_MAINNET_UNB` (§6). So a testnet deploy builds the test UNB and a stand-in pool, and a mainnet deploy
builds only the pool, the route stakes, the domain proofs, Settlement and the delegate.

```mermaid
flowchart LR
    node["Node's key<br/>(an EOA)"] -->|"deposit, claim, show, bond, collect"| S["LeanSettlement"]
    node -->|"stakeOn, unstakeFrom, register, unfreeze"| RS["RouteStakes"]
    node -->|"commit, reveal, vote, check"| FC["FraudCourt<br/>(made by RouteStakes)"]
    S -->|"line, collect"| RS
    RS -->|"bondOf, track, forfeit"| S
    FC -->|"convict, decide, checkFor"| RS
    FC -->|"claimBatch (a fresh payer's check)"| S
    node -->|"claimEscrow, requestDomain, enlist, commit, reveal, settle, recheck, releaseEscrow"| D["Domains"]
    S -->|"payee"| D
    D -->|"payEscrow, bondOf (read only)"| S
    D -->|"verifyRRSet (DNSSEC proofs)"| dnssec["FixedDNSSEC<br/>(made by Domains)"]
    S -->|"poolBuy: USDC in, UNB out"| pool["UNB/USDC pool<br/>(IUnbPool)"]
    S -->|"holds"| usdc["USDC<br/>(fees, escrow, vesting, burn buffer)"]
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

`constructor(usdc, unb, epochBlocks, unbondEpochs, platform, pool, identity, stakes, domains, bounties)`. Every
address and value is fixed for the deployment's life: there is no owner, no admin and no function only one party may
call (R10.3, R1.10). The deployer is nobody to the contract. It refuses a zero token or platform address, a zero epoch,
and an unbonding period that doesn't outlast vesting (`unbondEpochs <= VEST_EPOCHS`).
A non-zero pool must trade this contract's own USDC and UNB; zero means no swaps. It takes the domain proofs
(`domains`) already deployed, and refuses them (`WrongStakes`) unless they name this contract and its epoch length;
it reads its `dnssec` from them. It makes `Listings`
(`new Listings(this, identity)`), the one contract that may credit entries from signed listings. It takes the route
stakes' books (`stakes`) already deployed, and refuses them (`WrongStakes`) unless they name this contract and its
epoch length: the deployer makes `RouteStakes` and then `Domains`, both naming the address its contract after them will
have, then Settlement (§3a). `bounties` is zero for none, or the bounties deployed just before Settlement and
naming it (refused with `WrongStakes` otherwise); their one power is `bounty` (§2b).

The node deploys it with the values in `chain.rs` (`UNBOND`, `ROOT_ANCHORS`, `ESCROW_WAIT`) and the network file's
`epoch_blocks`, and [`script/DeployLean.s.sol`](script/DeployLean.s.sol) uses the same ones, on a devnet's epoch. The values the papers leave OPEN (owner)
have no default anywhere: `chain deploy` takes them as flags (`--juror-stake <unb> --domain-deposit <usdc>
--witness-fee <usdc> --minority-loss <share>`, `chain::OpenValues`, checked before anything is sent) and the script as
required variables (`JUROR_STAKE`, `DOMAIN_DEPOSIT`, `DOMAIN_WITNESS_FEE`, in smallest units, and
`DOMAIN_MINORITY_LOSS_BPS`); the constructors refuse zero (`FraudCourt.NoJurorStake`, `Domains.ZeroAmount`,
`Domains.BadShare` above 10,000 bps). Only the node's private devnet deploys itself with stand-ins
(`chain::DEVNET_OPEN`), never a live network:

| Parameter | Value |
|---|---|
| `epochBlocks` | 24 hours of the chain's blocks, measured and set in the network's file (R1.28): no default; 14,400 on a devnet |
| `unbondEpochs` | 30 |
| `platform` | the deployer: it receives the 5% platform share, and nothing else |
| `pool` | the network's pool, or the stand-in deployed just before |
| `identity` | the chain's ERC-8004 IdentityRegistry, whose owners sign listings; zero on a devnet with none, where a listing names its wallet (`IDENTITY_REGISTRY` in the deploy script) |
| `stakes` | the `RouteStakes` the same key deployed just before, naming this Settlement |
| `domains` | the `Domains` the same key deployed just before, naming this Settlement, made with `anchors`, the IANA root's DS records, KSK-2017 (20326) and KSK-2024 (38696) (`chain::ROOT_ANCHORS`), and `escrowWait` 14 epochs (`chain::ESCROW_WAIT`, `escrow.wait`) |

### Constants

| Constant | Value | Meaning |
|---|---|---|
| `WITHDRAW_DELAY` | 2 epochs | a withdrawal waits this long after its last request |
| `CLAIM_WINDOW` | 1 epoch | a voucher for epoch `e` is claimable in `e` and `e + 1` |
| `VEST_EPOCHS` | 14 | a claim vests 14 epochs after the epoch it was made in |
| `MAX_SERVERS` | 16 | the most entries of a line's `holders` the split considers; the rest of the serving share burns |
| split | 55 / 30 / 5 / 5, remainder | contributor / site escrow / platform / servers / burn |
| `Bond.ENTRY_SHARE_BPS` | 7,000 (70%) | the serving entry's part of the contributor share; the rest goes to the route's pool (`route_pool.entry_share`, R6.25) |
| `REPORTER_BPS` | 2,500 (25%) | the reporter's share of a convicted wallet's own forfeited bond, paid to the court (`fraud.reporter_share`, R6.32) |
| `MAX_IMPACT_BPS` | 100 (1%) | the most a swap's own size may move the pool |
| `POOL_GAS` | 1,000,000 | the most gas one swap may use |
| `BURN_BATCH_BPS` | 50 (0.5%) | the most of the pool's USDC reserve one `burnBatch` swaps (`fees.burn_batch_max_share`) |
| `BATCH_MARGIN_BPS` | 1,000 (10%) | the margin over gas a `burnBatch` caller is repaid at (`fees.batch_margin`, R4.6; there is no relayer, spec §79) |
| `BATCH_GAS` | 250,000 | the gas a `burnBatch` caller is repaid for, whatever it used (a batch through `UnbPool` takes about 182,000) |
| `Bond.WITHHOLD_BPS` | 5,000 | half of every claim of a wallet that lists is withheld and staked on its routes (R6.9) |
| `BURN` | `0x…dEaD` | where bought UNB goes when the token can't burn it |

The bond has no price, floor or base (spec §85): the price constants and their catch-up are gone.

### State

| State | What it holds |
|---|---|
| `usdc`, `unb` (immutable) | the fee token and the bond token, fixed for the deployment's life |
| `epochBlocks`, `unbondEpochs`, `platform`, `pool` (immutable) | the constructor's values; `pool` zero means none |
| `dnssec`, `domains` (immutable) | the domain proofs, checked by the constructor, and the verifier they made |
| `listings` (immutable) | the `Listings` contract the constructor made |
| `stakes` (immutable) | the `RouteStakes` books, checked by the constructor |
| `burnBuffer` | burn shares in USDC waiting for `burnBatch` |
| `nextBurnEpoch` | the first epoch `burnBatch` may swap in: the last batch's epoch + 1; 0 before the first |
| `_accounts[payer]` | `balance` (pending withdrawals included), `pending`, `availableAt` |
| `_agents[payer][agent]` | `capPerEpoch` (zero: never authorised), `expiry`, `revoked`, `revokedAt`, `used` (the key has signed a voucher of the payer's that was claimed; kept across a re-authorisation unless the key was revoked) |
| `_kept[payer][agent][epoch]` | the most generous terms a key held for an epoch before a re-authorisation lowered them |
| `_claimed[payer][agent][epoch]` | the total claimed under one voucher stream |
| `spentLine[key]` | each line claimed, keyed by `keccak256(payer, agent, epoch, leaf)` |
| `_bond[wallet]` | `filled`, `joined`, `left`, `leftAt`, `tenure`: the bond is the wallet's stake on routes in `RouteStakes` (R6.24, spec §85), so this holds no price, balance or schedule of its own |
| `_vesting[wallet][14]`, `_matured[wallet]` | claims still vesting, one bucket per epoch, and vested ones folded out |
| `_entries[entryId]` | `contributor`, `live`, `tenure` (the contributor's tenure when listed), `used` (a claim has paid a use of it), `domainHash`, `route` (the route whose pool its lines feed; zero would mean the entry's own id, which no entry of this deployment has: every entry is credited from a listing) |
| `feeOf[contributor]` | the contributor's fee, one price for every entry it lists |
| `holding[holder][routeId]` | a public note that a node serves a route |
| `escrow[domainHash]` | each domain's escrow; who it is paid to is `Domains`'s |
| `_rootBlock[root]` | the block a listing root was first posted in |

### External functions

"Anyone" means any address may send it, and it acts on the sender's own record unless it says otherwise.

**Deposits**

| Function | Who may call | What it does |
|---|---|---|
| `deposit(amount)` | anyone | pulls `amount` of USDC from the sender into its deposit |
| `requestWithdraw(amount)` | the payer | marks `amount` of its spendable deposit to leave; adds to anything pending and restarts the wait at `epoch() + 2` |
| `withdraw()` | the payer | pays out what is pending once the wait is over; if claims drew the balance below it, only what is left |
| `account(payer)` | view | `balance`, `pending`, `availableAt` |
| `spendable(payer)` | view | the deposit net of pending withdrawals: what lines draw on |

**Agent keys**

| Function | Who may call | What it does |
|---|---|---|
| `authorizeAgent(agent, capPerEpoch, expiry)` | the payer | authorises or re-authorises a key, clearing a revocation. `expiry` is a block number (R1.20), 0 for none. A higher cap or later expiry applies at once; a lower one only to later epochs' vouchers, because each still-claimable epoch keeps its more generous terms (`_keep`) |
| `revokeAgent(agent)` | the payer | refuses the key's vouchers from the next epoch on; this epoch's stay claimable |
| `termsFor(payer, agent, epoch)` | view | the cap and expiry a voucher for that epoch is judged by |
| `agentOf(payer, agent)` | view | cap, expiry, revoked, and what was claimed under this epoch's vouchers |
| `linked(payer, agent)` | view | whether the key is the payer's party now (R1.3): `used`, not revoked and not expired. A grant needs nothing of the key, so it alone links nobody; `Domains.draw` reads this (2026-11-04 review, finding 7) |
| `revokedAt(payer, agent)` | view | the first refused voucher epoch, stored as the revoking epoch + 1; 0 if never revoked |
| `claimedOf(payer, agent, epoch)` | view | the total claimed under one voucher stream |

**Listing, fees, roots and holds**

| Function | Who may call | What it does |
|---|---|---|
| `relistEntry(entryId)` | the contributor | puts its own entry back in the live set after it delisted it or left (R2.16); a wallet that left joins again, at that epoch's price. There is no `listEntry`: this deployment learns of every entry from the claim that first shows its signed listing (R2.15, R2.18), so a wallet lists with no transaction of its own |
| `delistEntry(entryId)` | the contributor | takes the entry out of the live set. Lines already signed stay claimable. Releases no bond |
| `setFee(fee)` | anyone | sets the sender's fee for every entry it contributes. Vouchers carry their own amounts; this is the published price |
| `postRoot(root)` | anyone | records the block a listing root was first posted in. Posting it again keeps the first block |
| `creditEntry(entryId, contributor, domainHash, route)` | `listings` only | credits an entry to the contributor of the earliest signed listing shown for its content, for the site it names; another contributor than the one holding it becomes its contributor, live, and joins the network, the entry serves `route` (`Listings.routeKeyOf(listing.routeId)`, the same key), and its passed lines start again from zero; if it had passed the gate, the wallet it leaves loses that gate on its route. A skill's listing names no site, and its entry no domain |
| `Listings.showAndClaim(shown, terms, vs, sigs, lines, proofs)`, `Listings.show(shown)` | anyone | shows signed listings (each with its signature, root, leaf index and positional proof) and credits each content to the earliest shown, then claims the lines; a listing no earlier than the credited one is skipped unchecked. A listing shown with its terms in full makes the lines on its entry paid at its listed price checks for their payers, which the court records (`FraudCourt.showChecks`, from this call's own calldata) |
| `Listings.correctCredit(shown)` | anyone | moves a content's credit to an earlier listing, within `CREDIT_FINAL_EPOCHS` (7) of the content's window opening; later claims pay its contributor. After that the credit is final, through `show` too (audit D-3). The window opens once claims paying uses of the entry, by `showAndClaim` or a plain `claimBatch` (`creditPaid`), add up to `CREDIT_OPEN_USDC` (5) whole USDC, or when its credit first moves to an earlier listing; a `show` opens nothing, so a copy shown before the original's first claim never turns final by waiting (2026-11-04 review, finding 7) |
| `RouteStakes.holdRoute(routeId)`, `RouteStakes.releaseHold(routeId)`, `RouteStakes.holding(holder, id)` | anyone | a public note that the sender serves an entry. Decides no payout and locks nothing. On `RouteStakes`, for room in Settlement's creation code |
| `entry(entryId)` | view | contributor, domain hash, the contributor's fee, live |
| `entryRoute(entryId)` | view | the route the entry serves |
| `payEscrow(domainHash, to, amount)` | `Domains` only | pays `amount` of a domain's escrow to `to`, for `Domains.releaseEscrow`, the one way escrow leaves |
| `forfeit(who, amount, reporter, usdc)` | the route stakes | a conviction (with a `reporter`: the whole bond, filled and still unbonding, and every claim still vesting; 25% of the bond to the reporter, the rest burned; the entries leave the live set) or a backer's burn (`amount` of its bond, filled then unbonding); `usdc` joins the burn buffer. Witnessing never reaches it: a witness's answer deposits are held and slashed in `Domains`. `Forfeited(who, amount, reporter, paid)` |
| `rootBlock(root)` | view | the first block, or 0 |
| `FixedDNSSEC.canonicalDomain(domain)` | pure | ASCII lower case without a trailing dot; letters, digits, `-` and `_` in non-empty labels, at most 253 bytes |

**Claims**

| Function | Who may call | What it does |
|---|---|---|
| `claimBatch(vouchers, agentSigs, lines, proofs)` | anyone | the one claim: one line or many in one transaction, all or nothing; a voucher repeated on consecutive items is checked once; pays whom the lines name, never the sender |
| `voucherDigest(voucher)` | view | the EIP-712 digest the agent key signs, domain `{name: "Unbrowse Settlement", version: "1"}` |
| `lineLeaf(line)` | pure | a line's Merkle leaf, OpenZeppelin's double hash of `(index, entryId, amount, passed, keccak256(holders), bounty)` |

A voucher is `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptsRoot }` (R3.13): `cumulative`
totals every line's amount, failed ones included, and `lines` and `passedLines` count every line so far and the passed
ones, the counts the free-failure cap is judged by. A line is `Line { index, entryId, amount, passed, holders, bounty }`; `bounty` is zero, or names a bounty stake and a report on it when the line is the poster's named call (§2b, R3.14). There
is no single-line `claim`: a second entry point carried its own copy of the claim's code, and the contract has to stay
inside EIP-170's 24,576 bytes (the sizes are at the end of §2a).

`holders` is the payer's array and the leaf covers all of it, so naming more than `MAX_SERVERS` (16) entries is legal;
the split considers only the first 16 and the serving share they don't take burns, as it does when a line names nobody.
Without that bound the split's dedup and crediting cost grew with the square of the array, so a payer that signed a line
naming thousands of servers made its own line unclaimable and every claim of it revert out of gas — leaving the server
that had released the body, the contributor, the site and the platform unpaid. A claim's work is now bounded by what its
submitter chose (one line), never by an array the payer wrote.

A claim is checked in this order (`_verify`, `_claim`). The signature must recover to `voucher.agent`. The key must be
authorised, not revoked for that epoch, and not expired at the epoch's start. The current epoch must be inside the
voucher's window. The line must prove into `voucher.receiptsRoot` and not have been claimed. The entry must exist. `FailureCap.count`
then counts the line and, for a failed one, says it pays nobody while its payer is within ρ·max(n, N) over the window
(ρ = 25%, N = 20, 30 voucher epochs, `refund.*`): such a line is recorded as spent and shown, and never touches the
deposit or the key's cap. One past it is charged like a passed line. The stream's total must stay within `voucher.cumulative` and
within the cap. Then the line is paid from the payer's deposit.

**Free failures** (R4.20 to R4.25). `failures()` is the `FailureCap` the route stakes made for this Settlement. Its
views: `failFree(payer, epoch)` (whether one more failure would be free, what a server reads, R4.21),
`chargeableFailures(payer, agent, epoch, lines, passedLines)` (how many failed lines a claim under those counts may
charge now, what the node reads before it sends one) and `countsOf(payer, epoch)`. Its one write, `count`, is
Settlement's. Neither count is the payer's word alone (issue #180). `n` is the payer's paid lines: the passed lines
claimed that paid at least their contributor's fee to an entry whose contributor is not the payer, its key or of the
payer's controller (`controllerOf`), so a voucher's signed `lines` buys nothing and nor do lines a payer pays itself.
Past the `ρ·N` (5) failures every payer has free, a failure is free only while the window's free failures, by value,
stay within `FAIL_VALUE_BPS` (1,000: 10%, owner-tunable) of the counted paid lines' value: the least a payer loses paying
a wallet the chain can't link is the platform's and the burn's 10%, so padding `n` never buys more free use than it
burns. The views read the count rule alone; the value rule only charges more. It counts only the
window's epochs whose claims have closed, all but the voucher's own and the one before (`FAIL_OPEN`, `CLAIM_WINDOW` +
1), so a failed line costs the same whenever in its window it is claimed. `f` is, stream by stream, the higher of the
failed lines its vouchers signed and the failed lines claimed under it, so a failure the counts left out counts once
a server claims it. Counts only rise within a stream and saturate rather than revert, so no count makes a passed line
unclaimable. A charged failure pays as a passed
one but is never a check (R6.27): it goes to the route stakes as the contributor's own line.

An entry is live while it is listed and its contributor hasn't left since (`_isLive`), and `entry` reads it live only
when no leak proof took its contributor's entries on the route down: a relisted entry whose claims would all revert is
not live to a client (R6.36). After its contributor leaves,
only that contributor may list it again.

**The bond**

| Function | Who may call | What it does |
|---|---|---|
| `topUp(who, amount)` | the route stakes only | takes in a top-up the wallet's `RouteStakes.stakeOn` names (R6.23) |
| `leave()` | the wallet, with no stake counting or frozen on a route (`StakeAssigned`); stake taken off and cooling may stay | leaves (R6.14): its entries leave the live set; its stake cools on its routes |
| `unbond(amount)` | the wallet | pays out its own UNB out of the bond: stake that cooled off a route and was freed (`RouteStakes.release`), with no second wait (R6.24) |
| `bondOf(wallet)` | view | `bond` (`S_a`, its stake on routes, all of it the wallet's own, cooling included), `filled` (its UNB held here; `filled − bond` is free to withdraw), `cooling`, `joined` (it lists, so its claims are withheld), `left` |
| `filledOf(wallet)`, `entriesOn(wallet, route)` | view | its own UNB held here; its live entries on a route (R6.34) |

**Earnings, escrow and the pool**

| Function | Who may call | What it does |
|---|---|---|
| `withdrawVested()` | the earner | pays every vested claim; walks 14 buckets whatever the history |
| `collectPool(route)` | the staker | takes what its stake earned from the route's pool, all of it the staker's (spec §89), and pays it as a claim: half withheld and staked back on the route when the caller lists, the rest vesting; burned into the buffer while the wallet is marked. `ZeroAmount` (from the route stakes) when there is nothing |
| `vestedOf(who)`, `vestingOf(who)` | view | what is withdrawable now, and what is still vesting |
| `poolBuy(usdcMax, capped)` | this contract only | one swap, called through `try` so a failure is an answer, not a revert; `capped` swaps at most 0.5% of the pool's USDC reserve |
| `stakeHeld(route)` | the wallet | swaps its withheld USDC waiting for `route` for UNB, at most 0.5% of the pool's USDC reserve at a time, and stakes it there; `Refused(why)` when the pool can't swap it yet, `ZeroAmount` when nothing waits |
| `heldOf(wallet)`, `heldOn(wallet, route)`, `heldBuffer()` | view | withheld USDC waiting to be swapped: a wallet's, its part for a route, and everyone's |
| `burnBatch()` | anyone, once an epoch | swaps at most 0.5% of the pool's USDC reserve from the burn buffer for UNB and burns it, repaying the caller its gas plus 10% from the buffer (below) |
| `epoch()` | view | `block.number / epochBlocks`, never a timestamp (R1.28) |

The other public getters are `usdc`, `unb`, `epochBlocks`, `unbondEpochs`, `platform`,
`pool`, `burnBuffer`, `nextBurnEpoch`, `dnssec`, `domains`, `listings`, `stakes`, `spentLine`, `feeOf`, `holding`, `escrow`, and the
constants `VOUCHER_TYPEHASH`, `WITHDRAW_DELAY`, `CLAIM_WINDOW`, `VEST_EPOCHS` and `MAX_SERVERS`.

No address can move another's balance. There is no owner, no admin, no pause and no upgrade, and no function checks
who its caller is beyond acting on the caller's own record: `poolBuy` alone refuses every caller but the contract
itself, so a failed swap unwinds whole. The platform's one part is receiving its share.

### The split

Each claimed fee splits in `_claim`:

| Share | To | How |
|---|---|---|
| 55% | the contributor, the entry's first lister, and the stake on its route | 70% of it (`Bond.entryPart`) to the contributor through `_earn`: withholding, then vesting; the rest (`Bond.poolPart`) to the route's pool in `RouteStakes` (§3a), or to the contributor too when no stake counts on the route |
| 30% | `escrow[domainHash]` | paid straight to the wallet `Domains.payee` names, once its 14-epoch wait is over and no re-check is open; else it accrues, and `Domains.releaseEscrow` pays it out |
| 5% | `platform` | transferred at once |
| 5% | the servers the line names | split equally among the distinct ones (`_payHolders`), then like the contributor's share |
| the rest | the burn buffer, then burned by `burnBatch` | the 5% burn share, the servers' share when none qualifies, and rounding dust |

**A skill line** (R4.9, R4.10, R4.13) is a line on an entry whose listing names no site, so the entry has no domain hash:
90% to the skill's author (`SKILL_AUTHOR_PCT`, `fees.skill_author`, withheld and vested like any earner's share), 5%
to the platform, and the rest, at least 5%, burned. Nothing goes to a site's escrow, a server or a route's pool, and a
skill line is never a check (the court refuses it, `NotACheck`). The kind is fixed by what the author signed, so a
payer can't move a detail line's site share by calling it a skill. The author could list a route as a skill to take the
site's 30%; clients pay a skill line only for a skill's workflow definition (R3.34), so a route listed that way isn't
used as a route (a client rule, open below).

The burn takes the remainder, so the five parts always sum to the fee, and the contributor's part and the pool's part
are always the contributor share (`UnbPool.pool_split_conserves`). The route stakes then judge whether the line is a check
for its contributor and its payer (§3a). A named server is skipped if it is the zero
address, the payer, the agent, or any key the payer has authorised, so a payer can't name itself to win the share back.
A server needs no `holdRoute` record to be paid.

### No trial credit

There is none: the owner removed it on 31 October 2026, with `grantCredit`, `creditOf`, the eligibility deposit and the
`credit` mark on lines (the spec marks R3.35 and R9.21 to R9.23 removed). Every line draws on the payer's own deposit
and splits like any other. There is no sponsor either (spec §76): every write is paid by its writer in USDC on
Arc.

### Withholding through the pool

The contributor's and servers' shares of a call are gathered per earner (`Owed`) and settled once at the end of the
call (`_settle`).

1. For each earner that lists, half of what the call owes it, `⌊s·c⌋`, is swapped for UNB in one swap
   (`_withhold`), with no target or cap (spec §85), and the UNB is staked on the routes the call's lines for it came
   from, pro rata to what each paid (`Bond.routePart`, `RouteStakes.stakeFor`). A wallet that never listed is never
   withheld from.
2. What isn't withheld vests (`_vest`).
3. The burn share is added to the burn buffer (`burnBuffer`, `BurnBuffered`). A claim never swaps to burn.

Every swap goes through `poolBuy`, called from `_tryBuy` with `POOL_GAS`. It approves the pool for exactly what it
sells, sets the allowance back to zero, and checks that exactly that much USDC left and at least the quoted UNB came
back. Before swapping it compares the swap's quote with a sliver's quote (one hundredth of the size, at least one unit)
on the same reserves, and refuses a swap that would cost more than 1% against it. No price feed is read.

A claim never waits on the pool, and is never paid in full because a swap failed. When the withheld half can't be
swapped at the claim, it is withheld all the same: it waits in Settlement as USDC (`heldOf`, `heldOn(wallet, route)`,
`heldBuffer`), split over the claim's routes in the same proportions, and `WithholdHeld(identity, route, usdc, why)`
says why. The reasons (`NoSwap`) are `NoLiquidity`, `PriceImpact` and `PoolFailed`. The wallet then has it swapped with
`stakeHeld(route)`, at most `BURN_BATCH_BPS` of the pool's USDC a swap, with the same guard and checks, and the UNB
staked on that route (`HeldStaked`). A swap that still can't be made reverts and the USDC waits. Nothing is ever paid
out of it, and a fraud proof forfeits it to the burn buffer, like a claim still vesting. So batching claims until the
withheld half is too big for the pool's impact limit withholds exactly half all the same (spec §92 item D9). Only a
deployment with no pool named, fixed at construction, withholds nothing.

Why not D9's full design, one swap a batch with the burn and a running sum crediting each earner's stake? The burn
batch swaps at most 0.5% of the pool a time, so a batch can convert only part of the waiting USDC, and a running sum
over partial conversions needs a running product beside it, as Liquity's stability pool does. Crediting stake through a
running sum would also have to live in `RouteStakes`, which sits 18 bytes under EIP-170. Holding only the halves whose
swap failed, and swapping them per wallet and route, closes the dodge in about 1 KB of `LeanSettlement`.

### The burn batch (R4.6)

`burnBatch()` swaps the burn buffer for UNB once an epoch and burns the UNB (`IBurnable.burn`), or sends it to
`0x…dEaD` if the token can't burn. Anyone may call it.

1. It is refused (`TooEarly`) before `nextBurnEpoch`, so at most one batch swaps an epoch.
2. Its caller's repayment is `BATCH_GAS` gas at `block.basefee`, plus the 10% batch margin (`fees.batch_margin`), counted in the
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

- **It is stake.** A wallet's bond is exactly its stake on routes in `RouteStakes`, all of it the wallet's own, cooling
  included (`S_a`, R6.3, spec §85). It starts at zero and has no price: no opening price, floor, join price or base.
- **Joining.** A wallet joins the first time it lists (`_join`), paying nothing; from then its claims are withheld.
- **Filling.** Only as stake (R6.8): the builder's part of a released bounty on the bounty's route (R8.10); half of every
  claim on the claim's routes (R6.9); top-ups the wallet signs with `RouteStakes.stakeOn` (R6.23).
  Settlement holds the bond (`filled`), every bit of it the wallet's own; `RouteStakes` holds no UNB (spec §89).
- **Unstaking.** Stake taken off a route (`unstakeFrom`) cools `unbondEpochs` (30), still part of the bond and reachable
  by a fraud proof, longer than vesting so a late fraud still finds it; then `release` takes it out of the bond and
  `unbond` pays it out at once (R6.24).
- **Leaving** (R6.14). `leave` needs every route stake taken off first (`StakeAssigned`), so what the stake earned
  stays the wallet's to collect; stake taken off may still be cooling. Frozen stake must be settled by the vote first.
  The node takes every stake off and leaves in one owner command (`leave`), and pays the UNB back when it has cooled.
  Its entries leave the live set at once, however many: each entry records its contributor's tenure, and leaving starts
  a new one (`_isLive`). Claims still vesting go on vesting and vested ones
  stay withdrawable. A line signed for an epoch it listed in, the one it left in included, is still claimed and still
  the line of a wallet that lists: half is withheld and staked on the line's route (`_lists`, `leftAt`), so leaving,
  claiming and listing again in one transaction withholds what staying would. A line signed for a later epoch vests
  whole. The node takes what such a claim staked off again and pays it back when it has cooled. A late proof against a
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
one escrow (R4.13). Who it is paid to is decided in `Domains` (§2a); Settlement asks `Domains.payee` at each claim and
pays out only through `payEscrow`.

### Events

| Event | When |
|---|---|
| `Deposited(payer, amount)` | `deposit`, and `depositWithAuthorization`: a deposit pulled under USDC's EIP-3009 `receiveWithAuthorization` (Arc's USDC has it) with no approval first, crediting the account the authorisation's nonce, `keccak256(abi.encode(to, salt))`, names |
| `WithdrawRequested(payer, amount, availableAt)`, `Withdrawn(payer, amount)` | `requestWithdraw`, `withdraw` |
| `AgentAuthorized(payer, agent, capPerEpoch, expiry)`, `AgentRevoked(payer, agent)` | the agent key calls |
| `Joined(identity, epoch)` | a wallet's first listing, or its first since it left |
| `BondFilled(identity, amount, filled)` | a top-up or a bounty's UNB came in to be staked |
| `BondWithheld(identity, usdcWithheld, unbBought, filled)` | a claim's withholding: it bought UNB, staked on its routes, or `unbBought` is zero and the USDC waits |
| `WithholdHeld(identity, route, usdc, why)` | a claim's withheld `usdc` for `route` couldn't be swapped, and waits for `stakeHeld` |
| `HeldStaked(identity, route, usdcIn, unbBought, filled)` | `stakeHeld` swapped withheld USDC that waited and staked it on `route` |
| `BurnBuffered(usdc, buffer)` | a claim call added its burn share to the buffer |
| `BurnBatched(epoch, caller, usdcIn, unbBurned, reimbursed, left)` | `burnBatch`; a batch that can't swap reverts |
| `UnbondRequested(identity, amount, availableAt)`, `Unbonded(identity, amount)` | the unbonding calls |
| `Left(identity, released, availableAt)` | `leave` |
| `BondPriceClosed(epoch, price)` | each epoch close in `_accrue` |
| `Listings.Credited(entryId, contributor, root, rootBlock, leaf, previous)` | a claim or `show` credited an entry to a listing: the chain's registry of entries |
| `FeeSet(contributor, fee)` | `setFee` |
| `EntryDelisted(entryId, contributor, releaseAt)` | `delistEntry`; `releaseAt` is always 0 |
| `EntryRelisted(entryId, contributor)` | `relistEntry`: the entry is back in the live set, which readers of the record follow as they follow a delisting |
| `HoldStarted(holder, routeId)`, `HoldReleased(holder, routeId, releaseAt)` | the hold calls; `releaseAt` is always 0 |
| `Claimed(payer, agent, entryId, amount, index, passed)` | each line claimed; `passed` false for a failed line claimed past its payer's free-failure cap, which pays as a passed one but is no pass of the entry (R4.22, R5.2) |
| `Vesting(who, epoch, amount)`, `VestedWithdrawn(who, amount)` | a share starts vesting; `withdrawVested` |
| `PoolCollected(wallet, route, amount)` | `collectPool`; the amount then vests (`Vesting`) or is withheld (`BondWithheld`) like any claim |
| `RootPosted(root, poster, blockNumber)` | a root's first post |

`Released(identity, id, amount)` is declared and never emitted, and the `releaseAt` fields are always zero. They are
left from the per-route pledges that the one bond per wallet replaced ([MIGRATION.md](MIGRATION.md), increment 2).

### Decimals

USDC amounts (deposits, caps, vouchers, lines, fees, escrow, vesting) are in the units of the deployment's
`usdc`: 6 for Arc's USDC as an ERC-20, 18 for the node's devnet test USDC. UNB amounts (bond, prices, floor, opening
price) are in 18. The contract never converts between them; only the pool's quote does. The forge suites run every
test on both a 6-decimal and an 18-decimal USDC (§9).

---

## 2a. Domains: DNSSEC proofs, HTTP witnesses, the release and site policy

`constructor(settlement, anchors, escrowWait, epochBlocks)`, deployed just before Settlement and naming it; it makes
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
| request | `requestDomain`, `recheck` | anyone | takes the deposit (USDC; a re-check's UNB and fees); fixes the seed block, `SEED_DELAY` (8) blocks ahead, and the list draws read (from `from`, up to a list being rebuilt) with its tickets and weight |
| rebuild | `rebuild(n)` | anyone | copies up to `n` tickets' wallets that can still be drawn into a new list, one ticket each at their pledge, taking off an enlisted wallet that can't be drawn; when every ticket is copied, draws read the new list (Argus M24) |
| draw | `draw(id)` | anyone, once the seed block is mined | `WITNESSES` (5) wallets by the seed block's hash (`blockhash`, else EIP-2935's history of 8,191 blocks), each probe a point of the list's weight as it stood at the request, so a wallet's chance follows its pledge: enlisted then and still, not enlisted again since the request, its pledge reaching the point, its stake still on routes and not cooling off them (the bond less what is cooling) covering it, holding and having allowed its answer deposit, not marked, its controller (`LeanSettlement.controllerOf`) none of the requester's or the wallet's nor holding a seat already (a grant alone, which needs nothing of the key, links nobody), and for a re-check none of the first witnesses nor the first requester; `MAX_PROBES` (64) tries. Too few in `MAX_DRAW_PROBES` (1,024) over its calls ends the round with the deposit back; the first call reads the seed and the round keeps it; a hash already gone at the first call ends it with the deposit burned |
| commit | `commit(id, commitment(id, witness, found, salt), routes)` | a drawn witness, within an epoch of the draw | takes an answer deposit of `answerDeposit(pledge)` (`STAKE_BPS`, 10% of the pledge it was drawn with) from the witness's own UNB into `Domains` (`locked`); its own stake must still count on `routes` to that pledge, and is never touched |
| reveal | `reveal(id, found, salt)` | a witness that committed, once all have or the commit epoch is over, within the next epoch | counts its answer; `found` zero is none |
| settle | `settle(id)` | anyone, after the reveal epoch or once all five revealed | a request: `MAJORITY` (3) naming the wallet bind it (`Bound`; the backlog is the escrow then), fewer fail (`Failed`), or a DNSSEC proof came first (`Superseded`). A re-check: 3 reveals not naming the wallet overturn it (`Overturned`), else it `Stands`. Each revealer is paid `witnessFee` USDC (`domain.witness_fee`, OPEN) from the round's USDC. Answer deposits come back, except those of the witnesses who named a bound wallet. Spec §87 as the 10 November 2026 fixes have it, in both kinds of round: the reveals fall on two sides, naming the round's wallet or not (another wallet, or none found); when 3 are on one side, each reveal on the other loses `minorityLossBps` (`domain.minority_loss`, OPEN) of its answer deposit, burned, and has the rest back at once, and so does each reveal of another value when 3 reveal one; a witness that committed and didn't reveal loses the same whatever the round settles, and one drawn that never committed is taken off the list. A request that fails without 3 reveals against its wallet has its deposit back less the fees; a re-check that stands without 3 naming the wallet returns the challenger's UNB |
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
`LeanSettlement` 23,327 / 38,400 (1,249 bytes of room under EIP-170); `Domains` 22,399 / 36,492; `Listings` 9,823 /
10,121 (inside Settlement's creation code); `RouteStakes` 18,205 / 43,422 (5,730 bytes of room under EIP-3860: its
creation code carries `FraudCourt`'s); `FraudCourt` 24,420 / 24,818 (156 bytes of room under EIP-170); `Bounties` 10,557 / 18,723 (7 November 2026).
The compiler writes an external call's code out again at every place it is made, so Settlement makes each call it
needs in more than one place from one private function (`_stakeFor`, `_assigned`, `_quote` and the others): that freed
1,335 bytes of Settlement's room, with nothing it does changed.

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
| `requestWithdraw(id)`, `withdraw(id)` | the poster | an open stake comes back in full `unbondEpochs` (30) after the request, once every report filed before the request is answered by a batch decline; reports filed after it neither hold it nor can burn it; a release before then still pays (R8.6) |
| `reopen(id)` | the poster | a released stake whose route failed (`failureOf`: entry dark, moved to an earlier lister, taken down, builder convicted): reverts `Frozen` while a proof holds the poster's bounty stake; otherwise what is still on that route comes off it uncooled, out of its bond, back to the bounty as an open stake; the failed (builder, route) pair is barred on it and every earlier report is void (R8.5). The next named call releases what remains, paid as any: a 20,000 stake leaves 10,000, then 5,000, 2,500, 1,250, each next builder netting 40% of it (sim table 4) |
| `decline(rid)`, `declineThrough(id, rid)` | the poster | free, public and final (`Declined(id, rid, batch)`, R8.28, R8.31): one live report, or every live report on stake `id` filed up to `rid`, one transaction however many |
| `burnSilent(rid)` | anyone | the whole open stake burned when live report `rid`, filed before any withdrawal request, got neither a claimed named call nor a decline within `RESPOND_WINDOW` (30) epochs (R8.28) |
| `statusOf(rid)` | anyone | Live, Declined, Void (filed before the last reopen), Called or Released |

Settlement's hook: `bounty(who, amount, from, to, builder)`, only `bounties`, stakes `amount` UNB drawn from them on `to`
in `who`'s name, as its ordinary stake for a builder and as bounty stake for a poster; with `from` set it takes `who`'s bounty stake off the failed route `from`, out of
its bond, and sends that UNB back to the bounties (R8.5). The route stakes
keep `bountyOn[route][wallet]`, the bounty part of a wallet's stake: `unstakeFrom` takes it off first, and `unfreeze`
burns none of it when a proof on the route stands (R8.30), so a poster is never burned for the builder it verified; it
goes back on the route as bounty stake, so `reopen` still pulls it back to the bounty (audit R-5).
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
(`breaks`), so no deploy script changes. The one token it holds is the UNB a standing report put at risk. The constants
are the proposed values of parameters that are OPEN in spec §96.4: `VOID_WINDOW` 30 epochs (`break.void_window`),
`MIN_EXIT` 1,000 UNB (`break.min_exit`), `FALSE_REPORT_SLASH_BPS` 100 (1% of the exit, the conservative default; the constructor refuses zero and a report whose risk rounds to zero is refused), `VOID_MATCH_BPS` 10,000 (a void's caller burns that share of the reporter's risk of its own) and, in
`Bounties`, `PROVER_SHARE_BPS` 1,000 (`break.prover_share`). A line is evidence once: a report or a void spends it,
keyed as Settlement keys a claim (`evidenceUsed`).

| Function | Who | What |
|---|---|---|
| `reportBreak(v, sig, line, proof)` | a verifier that left the route | the caller checked the route through the entry (`RouteStakes.checkedAtOf`), has none of its stake on it (`stakeOf`) and at least `MIN_EXIT` cooling from it (`checkOf`), and shows a failed line of its own voucher on another identity's entry, at least the entry's fee, inside Settlement's claim window. One open report per entry (`openOn`). The line is checked against `voucherDigest`, the agent's grant (`termsFor`, its expiry and `revokedAt`) and `lineLeaf`; nothing is claimed or charged (R4.34, R8.36). `FALSE_REPORT_SLASH_BPS` of the exit leaves the reporter's bond at filing (`LeanSettlement.holdBreakRisk`) and is held here: so the reporter can't release it first and a void never waits on it |
| `voidBreak(id, v, sig, line, proof)` | anyone | a passed counting line on the entry, of a voucher epoch no earlier than the report's, paid by an identity other than the entry's contributor, already claimed in Settlement (`spentLine`: a call that paid) for at least the entry's fee when the report was filed, within `VOID_WINDOW` of the report: the report is void, final, and its risk is burned (R8.37), with as much again of the caller's own UNB (`VOID_MATCH_BPS` 10,000, owner-tunable: approve `Breaks` first), so a void costs its caller at least what the reporter loses. Past the window the same line lifts it, burns nothing and its risk goes back to the reporter |
| `returnRisk(id)` | anyone | once `VOID_WINDOW` has passed with the report not void, sends what it put at risk back to its reporter |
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

## 3. Bond, the bond arithmetic

[`src/lean/Bond.sol`](src/lean/Bond.sol) is a library of pure functions, matched to the machine-checked proofs in the
papers' `formal/UnbEconomy.lean` §4 and `formal/UnbPool.lean` (not in this repository). Shares are basis points, rounded down.

| Function | What it gives |
|---|---|
| `joinPressure(joins, frauds)` | `joins + 10 × frauds` |
| `next(floor, alpha, b, j, m)` | the price after one epoch: up or down in proportion to `j` against its mean `m`, never below the floor |
| `joinPrice(…)` | what a join pays inside an epoch: the reaction price, never below the epoch's open |
| `closePrice(…)` | the price at an epoch's close, never more than `fallBps` below its open |
| `jbarOf(minJ, mean)` | the trailing mean join rate, at least `minJ` |
| `basePrice(joined, current)` | the lower of the two |
| `withheld(a, p, r)`, `paidNow(a, p, r)` | half the claim, capped at the shortfall; and the rest |
| `isVested(claimEpoch, v, now)` | `claimEpoch + v <= now` |
| `capacity(k0, gamma, clean)`, `forfeit(bond, unvested)` | proved and tested, not called by `LeanSettlement` yet |
| `entryPart(c)`, `poolPart(c)` | `⌊0.7·c⌋` and the rest, which together are `c` (`UnbPool.entryPart`, `poolPart`, `pool_split_conserves`) |
| `accStep(p, total)`, `accPay(s, delta)` | the running sum's step `⌊p·10³⁶/total⌋` (zero with no stake), and a stake's earnings `⌊s·delta/10³⁶⌋` (`UnbPool.accPay`, `acc_payouts_within_pool`) |

---

## 3a. RouteStakes, RoutePool and FraudCourt: verifiers and fraud

Spec §71 and §73 with its red-team amendments (§73.5), rules R6.24 to R6.34, adopted 31 October 2026. Picks don't change:
clients pick by results and no client reads stake or marks. Every rule here moves money, so every rule here is in the
contract; a peer that runs no verifier simply doesn't verify.

**Stake (R6.24).** A wallet with a bond assigns it to any route, entry or not, with
`RouteStakes.stakeOn(route, amount)`. What it has assigned (`assigned`: staked, cooling and frozen) never passes its
filled bond. A route is keyed as the node keys it, `keccak256("unbrowse/entry/" ‖ routeId)`
(`Listings.routeKeyOf(routeId)`), whatever body serves it: an entry is a body's (`Listings.entryIdOf(contentId)`).

**Cooling (§73.5 item 7).** `unstakeFrom` stops the stake counting at once and moves it to `cool` on the record for
`claims.unbond` epochs: still assigned, earning nothing, and still reached by a fraud proof about the route. `release`
frees it after. A removal made while an earlier one cools restarts the wait for both.

**Checks (R6.27, R6.29, §73.5 item 2).** A claimed passed line on a route is a check for its contributor when another
identity paid it (Settlement passes the line's route, contributor and payer to `line`). It is a check for its payer only
when the claim carries the entry's signed listing and its terms in full, and the line paid another identity's entry at
least the price those terms list: `FraudCourt.check`, or `Listings.showAndClaim` with each listing's terms beside it.
`FraudCourt.listedPrice(entry, listing, sig, terms)` checks the listing is the entry's (of its content, or of the route an
entry `listEntry` made is for), signed by the entry's contributor, and that `keccak256(terms)` is the listing's `terms`
hash, then reads the price (`priceOf`) from the canonical JSON the node signs (`listing.rs`): the description, a JSON
string, then the price object, whose first key is `amount`, a decimal string in USDC's smallest unit, then `currency`,
which must be `USDC`. A listing with no amount lists no price a check can be held to. `feeOf` is the fee nodes charge
and is never read for a check. A check counts the wallet's stake on the route for good (spec §91): no timer, no refresh.
It is kept per entry and route (`checkedAtOf`, and `seenOf` for the older shape), with the epoch of its first check;
stake that wasn't counting warms and counts from that epoch's close, and counted stake stops only when it is taken off,
forfeited or its identity moves. A check counts for stake already on the route, so a wallet stakes and then checks. The
payer may submit its own line, so a payee can't keep a verifier out by not claiming.

**Fresh payer wallets (§73.5 item 5).** `FraudCourt.check(voucher, agentSig, line, proof, staker, stakerSig, listing,
listingSig, terms)` lets a payer wallet claim its own line, carrying the staker's EIP-191 signature over
`FraudCourt.payerDigest(staker, payer)` (it names the route stakes' address, the digest it was when RouteStakes held
it); the line checks the route for the staker. The two are linked only then; a staker checking for itself signs over
its own wallet. Only the payer may send it. A line under `MIN_CHECK_CENTS` (one cent, in USDC's units) is never a
check, whatever the listed price (audit R-8).

**Checked once, it counts until taken off (R6.27, spec §91).** There is no lapse bucket and no per-epoch loop: a
route's counted stake is one number, and the only thing that moves it is a warm-up fold (stake added or first checked in
an earlier epoch joins at the route's next touch) and a stake taken off or forfeited. A claim on a route idle a thousand
or a million epochs costs the same, because the gap's length touches nothing
(`test_aRouteIdleForAThousandEpochsClaimsInBoundedGas`). The backing reach reads each entry's first-check epoch, so a
proof reaches stake whose wallet checked through the fraudulent entry at or before the fraud.

**The pool and the warm-up (R6.25, R6.26).** As in §71: 30% of each line's contributor share goes to the route's pool
while stake counts there, paid pro rata through one running sum per route, rounding down, the dust staying in `held`.
Stake added or warmed in epoch `t` counts from the close of `t`. `LeanSettlement.collectPool(route)` pays the earnings
as a claim.

**No delegation (spec §89).** UNB enters a bond only as the wallet's own stake: the withheld half of claims, a bounty
release's builder part, and top-ups the wallet signs. There is no `delegate`, `undelegate`, `withdrawExit`, `setCommission`
or `split`, no vault, no commission, and no delegators' part when earnings are taken or a stake is forfeited or unfrozen.
R6.30 is retired; a holder that wants pool earnings stakes on a route itself and checks it (R6.27).

**Conviction (R6.16, R6.32, §73.5 item 3).** A submitter commits `commitment(pair, submitter, evidenceOf(sigA, sigB))`
to the court (the evidence is bound, so nobody can pre-commit to a case it holds no proof of, audit R-1) and reveals
the two listings (one route, one version, two bodies, both signed by the identity's key) at least one epoch later. The
signer must have an entry on the route: a content of the pair credited to it, or its `listEntry` entry for the route.
The first reveal convicts (`RouteStakes.convict`): the whole bond, filled and still unbonding, every claim still
vesting and its pool earnings. Settlement pays 25% of the
whole bond, all of it the fraudster's own, to the court, which pays it at `close` to the earliest commitment revealed,
or burns it if none was. Everything else is burned. A later reveal of the same pair while the case is open may name an
earlier commitment.

**Backers (R6.31, R6.33, §73.5 item 1).** A conviction opens a proof on the route with the fraud's epoch `F` (the
commitment's, or the reveal's). It reaches a wallet's stake only if one of the wallet's checks through the fraudulent
entry fell in the four epochs up to `F`, whatever entries its later checks went through, and takes the stake the wallet
had at `F`, cooling included. Each wallet's checks are kept per route and entry in one slot: the first and last epoch of
the run of checks through the entry that its last one ends (each within four epochs of the one before), and of the run
before. A run holds a check in the window exactly when it began by `F` and its last check came after `F − 4`, so the
read is exact while the wallet's checks through the entry after the window broke off for longer than four epochs at most
once. `register(route, wallet, k)`, which anyone may call, judges a record against proof `k`, once
(`frozen[route][k][wallet]`); a wallet's own write is judged against the route's latest proof first, and a check through
an entry against the proof about it before it is recorded, all O(1). What a frozen backer had earned on the route is held
with its stake (`frozenOf(...).held`). Freezing ends with the vote; `unfreeze` then burns each backer's share of the cap,
`BACKING_CAP_BPS` (7,500: 75%) of the fraudster's own forfeited bond, pro rata over all the proof froze, burns the same
share of its held earnings (the rest goes back to its record), and marks the backer for that share of 90 epochs from the
vote's end; spared, the stake is free bond again and the held earnings go back to its record on the route, collected as
any are. A forfeited bond under `MIN_BACKING_BOND` (1,000 UNB) opens no proof at all: nobody is frozen. A wallet can
convict itself, so the cap is what the fraudster loses even as its own reporter (its bond less the reporter's quarter),
and each conviction that freezes backers costs it at least 750 UNB; both values are owner-tunable defaults of the 10
November 2026 fixes (spec's `fraud.backing_cap` is 10x). There is no submitter exemption. While marked, all of a wallet's pool earnings are burned when taken (R6.33).

**The vote (R6.34, §73.5 items 4 and 6).** For 7 epochs (`fraud.vote_epochs`) jurors commit votes for the first six and
reveal them in the last. At `close` the backers are spared when the contributor had marked the version broken
(`markBroken`) before the earliest commitment revealed, or when at least 20 votes were revealed and a majority found it
accidental; otherwise the burn stands; the reporter's share waits until no earlier commitment can still be revealed,
`claims.vest` (14) after the first reveal, and a commitment not revealed within 14 epochs of being made is void (R6.16).
A juror's own stake has counted (R6.27) on the routes it names, at no less than `fraud.juror_stake` (`jurorStake`, a
constructor value, OPEN, deployed as 0) and more than none, in every epoch of the last 90 (each `RoutePool` record
keeps the epoch its stake began counting and the stake it had then, lowered by any unstake; `RouteStakes.heldOn`). It has no mark, no stake on the route and no live entry there
(Settlement counts each wallet's live entries per route, by tenure, as they are listed, credited away and delisted;
`entriesOn`), it isn't the fraudster, and its entries served claimed lines
from at least 10 distinct payers (`RouteStakes.payersOf`, counted at each claim up to ten). One vote per wallet.

**Verifying by use (§74, R6.35, spec §91)** needs nothing more here: it is node behaviour. A passed line that pays
another identity's entry at its fee is already a check, so a node with `agent.auto_stake` on stakes where its agents pay
checks a route it has never checked, and after that the route stays counted while it keeps serving or paying for it. It
lets its agent pick routes to verify (`unbrowse-node/app/src/autostake.rs`).

**Why three contracts.** Settlement had 555 bytes of room under EIP-170. The books and the conviction are in
RouteStakes, deployed first, naming the address Settlement will have; RouteStakes makes the court in its constructor.
Settlement's part is one call per claimed line (`line`), `collect` and the `forfeit` it takes from RouteStakes.

| `RouteStakes` | Who may call | What it does |
|---|---|---|
| `stakeOn`, `unstakeFrom`, `release` | the wallet | assigns stake; takes it off to cool; frees cooled stake. `Staked(wallet, route, delta, staked, assigned)` |
| `register(route, wallet, k)`, `unfreeze(route, k, wallet)`, `clearVoid(route, wallet)` | anyone | judges a record against proof `k`; settles a frozen backer once decided, taking nothing more from one convicted since, whose frozen stake went with its bond; takes a convicted wallet's record out of a route. A proof clears its own route itself; the others can't be walked in a bounded call, so a node with stake on one clears it (`chain::clear_void_due`) |
| `line(...)`, `collect(route, who)` | Settlement only | a claimed line's pool part and checks; a collection (a route's key) |
| `convict(...)`, `decide(route, k, spared)`, `checkFor(...)` | the court only | a conviction; the vote's outcome; a fresh payer's check |
| `stakeOf`, `checkOf`, `seenOf`, `routePool`, `proofOf`, `proofsOn`, `frozenOf`, `markOf`, `marked`, `assigned`, `cooling`, `payersOf`, `frauds` | view | the books |

| `FraudCourt` | Who may call | What it does |
|---|---|---|
| `commit(c)`, `reveal(a, sigA, b, sigB)` | anyone | a committed proof and its reveal |
| `markBroken(routeId, version)` | the contributor | spares backers of a later proof on that version |
| `commitVote(pair, c)`, `revealVote(pair, accidental, salt)` | eligible jurors (`isJuror`) | the accident vote |
| `close(pair)` | anyone, after the vote | decides the proof and pays or burns the reporter's share |
| `check(...)` | anyone when the staker is the payer (a line paid from a wallet's deposit is that wallet's check, whichever key it granted signed it, spec §76.2 item 2); the payer wallet otherwise | a check for a staker, carrying the entry's signed listing and terms |
| `listedPrice(entry, listing, sig, terms)`, `priceOf(terms)` | view | the price an entry's signed listing lists |
| `signedFor(wallet, digest, sig)` | view | whether a signature is the wallet's own, an EOA's or by ERC-1271. A key it granted doesn't speak for it: a grant is a spending cap (R1.20), as the owner decided on issue #184, reversing spec §76.2 item 1 |
| `pin(wallet, digest, sig)`, `pinned(pinKey(...))` | anyone | records a signature valid for its wallet now; Listings pins each listing it credits to a wallet with code. Fraud evidence is a pinned signature, one valid now, or one by the wallet's own key (EIP-7702 included), so a rotated smart-account key can't void a fraud (audit R-3) and no key the wallet granted can frame it (R-7, issue #184) |
| `commitment(key, submitter, evidence)`, `evidenceOf(sigA, sigB)`, `leakEvidenceOf(publicValues, proof)`, `skillEvidenceOf(at)`, `payerDigest(staker, payer)` | view | what a reporter commits to; what a staker signs for a fresh payer's checks |
| `leakOf(digest)`, `revealLeak(listing, sig, publicValues, proof)`; `skillOf(digest)`, `revealSkill(listing, sig, body, at)` | anyone, at least an epoch after `commit(commitment(case, submitter, evidence))` to be paid | R6.15 (b) and (c), one path: a leak proof, or a skill's body (its SHA-256 is the content id of `listing`, a listing naming no site) holding `"endpoint":"http` or `"url":"http` at byte `at`. The listing must be signed by its identity's wallet itself (`signedFor`, issue #184). Either forfeits the contributor's own bond and claims still vesting and takes its entries on the route down (`RouteStakes.forfeitLeak`), so no later line of them, a skill's included, is paid; 25% of the bond goes to the first committed reporter at `close`; no backer is reached and nobody is marked |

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
random entries with random servers
(including the payer and its agent naming themselves, and a seeder with no hold record), tops bonds up, unbonds,
leaves and lists again, withdraws vested earnings, lets quiet epochs pass, and has third parties trade and provide
liquidity in between, and wallets stake on the three routes, take stake off and collect from their pools. The first
contributor starts with half its bond staked on its own route and never leaves, a verifier with no entry stakes on the
second route and checks routes by paying for lines and claiming them itself, and the main payer tops its deposit up when it runs low, so every run gets stake checked and
earning. The pool is a few thousand USDC deep, so some swaps are refused. Every invariant runs twice:
`SettlementInvariants` on an 18-decimal USDC and `SettlementInvariantsSixDecimals` on a 6-decimal one.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUnbCoversEveryBond` | Settlement's UNB is at least every bond filled plus everything unbonding |
| `invariant_settlementUsdcEqualsItsLiabilities` | Settlement's USDC is exactly its deposits, escrow, vesting, burn buffer and what the route pools hold |
| `invariant_aClaimDrawsExactlyItsLinesFromTheDeposit` | a claim draws on its payer's deposit exactly the lines' total |
| `invariant_aWalletThatLeavesGetsBackExactlyWhatItHeld` | a wallet that leaves gets back exactly its filled bond plus its unbonding, 30 epochs later, never more, and its entries are out of the live set |
| `invariant_poolReservesAreItsBalances` | the pool's reserves equal its balances |
| `invariant_settlementLeavesThePoolNoAllowance` | Settlement's allowance to the pool is zero between calls |
| `invariant_aPayerNeverEarnsTheServingShare` | a payer naming itself or its agent as server earns nothing |
| `invariant_vestingStaysWithdrawable` | `withdrawVested` takes under 300,000 gas whatever the history, and never pays a claim still vesting |
| `invariant_routePoolsPayWithinThePool` | on every route, what the stakers can collect is never more than the pool holds |
| `invariant_stakeStaysWithinTheBond` | what a wallet has assigned is the sum of its route stakes and its cooling stake, its stake is never more than the UNB it holds, and collecting pays exactly what it had earned |
| `invariant_theRouteStakesHoldNoUnb` | the route stakes hold no UNB at all: every bond is in Settlement, as the wallet's own |

`afterInvariant` checks the run did its job: claims were made, some withheld into a bond, some named the seeder and
some named the payer, wallets left, wallets staked, and some collected from a pool. The fuzz settings are in [`foundry.toml`](foundry.toml) (`[fuzz]
runs = 512`); forge's invariant defaults apply otherwise.

[`test/lean/DomainsInvariants.t.sol`](test/lean/DomainsInvariants.t.sol) drives the domain proofs the same way
(`DomainsHandler`, on a 6-decimal USDC): lines claimed on two domains' routes, HTTP requests whose five witnesses answer
honestly, falsely or not at all, re-checks, DNSSEC proofs naming one wallet or another (the verifier's answer stood in
for), releases, witnesses unbonding and leaving, and quiet epochs.

| Invariant | What must hold |
|---|---|
| `invariant_settlementUsdcEqualsItsLiabilities` | with domain proofs in play, Settlement's USDC is still exactly its deposits, escrow, vesting and burn buffer |
| `invariant_escrowIsWhatAccruedLessWhatWasReleased` | each domain's escrow is every site share claimed while it had no payee, less what was released |
| `invariant_witnessingNeverTouchesABond` | no request, draw, answer, settle, re-check or release ever moves a witness's bond, filled or unbonding |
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
| `LeanSettlementTest`, `LeanSettlementSixDecimalTest` | `test/lean/Settlement.t.sol` | every Settlement function, the split, a delegated node writing with no gas of its own, leaving (with a fuzzed property), withholding, the pool's failure modes (`BrokenPool`), vesting, escrow and DNSSEC proofs against a signed test zone and ENS's real 2019 chain, and HTTP witnesses (`test_http_*`, `testFuzz_http_*`): three of five bind and two don't, an overturned binding's witnesses lose their answer deposits and never their bonds, a re-check until seasoning, DNSSEC overrides, the backlog, seasoning, the seed and the draw |
| `BondTest` | `test/lean/Bond.t.sol` | the bond arithmetic and the pool's split and running sum, fuzzed against the proofs |
| `RoutePoolTest` | `test/lean/RoutePool.t.sol` | the route pools' books on their own: checks fuzzed against a model that pays every claim to every counted stake by a loop (with idle stretches of 1,000 epochs), bounded gas on a route idle 1,000 or 1,000,000 epochs, self-paid and unpriced lines, cooling, the backing freeze scoped to the fraudulent entry, the cap pro rata, and void records |
| `ListingsFraudTest`, `ListingsVoteTest` | `test/lean/Listings.t.sol` | convictions through the court: commit and reveal, the reporter's share, a zero-bond self-report, backers reached only through the entry, sparing by `markBroken`, marks, self-reporting never profits, exits, fresh-payer checks; and the jurors' vote with twenty eligible jurors |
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
`UNB.json`, `USDC.json`, `UnbPool.json`, `V4UnbPool.json` (the adapter a mainnet deploy puts over UNB's v4 pool),
`Bounties.json` (deployed with every Settlement, and called as the bounties its Settlement names) and the leak verifiers'. `FixedDNSSEC` needs no artifact of its own: `Domains`'s creation code makes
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
The others are unchanged since 31 October, when the artifacts were copied from a fresh `forge build` for the route
pools (spec §71). The landing site's
worker tests carry their own copy (`test/fixtures/contracts/` in unbrowse-landing), copied from the same directory.

`chain::deploy_as` deploys them in this order, signed by one key that becomes `platform` and nothing more:

1. the test USDC, unless the network file names one;
2. the test UNB, unless it names one;
3. a stand-in `UnbPool`, unless it names a pool, then mints what it can, approves and seeds it (`addLiquidity`);
4. the leak proof's verifier;
5. `RouteStakes`, naming the address the key's third contract from here will have;
6. `Domains`, naming the same address, whose constructor makes `FixedDNSSEC` on `ROOT_ANCHORS`;
7. `Bounties`, naming the same address (every deployment ships them, R8.11);
8. `LeanSettlement`, whose constructor checks that all three name it.

A deployment records a hash of the contracts' code (`Deployment.code`, `chain::code_hash`). When the embedded
contracts change, a devnet deploys new ones by itself (`Devnet` start, `chain/`).

On a live network that record decides nothing: the node reads what runs there (`chain/conform.rs`). From the Settlement
the network file names, it walks every contract the deployment is made of, as the chain names them: Listings,
FailureCap, RouteStakes, FraudCourt and its leak verifier, Domains, FixedDNSSEC, Bounties, Breaks and the pool. Each must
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
- Moving a bond when its ERC-8004 identity changes owner (R6.21). `leave` is the same exit, asked for by the wallet.
- Proof of personhood (R1.33), which the spec uses only for shared reputation.
- What happens to escrow never claimed (R4.16, OPEN).
- The real UNB/USDC pool. `UnbPool` stands in; a deployment's pool is fixed, so the real one comes with a new deployment.
- Capacity limits per wallet (`Bond.capacity` is proved and not enforced). When they are, clean fees count the full
  contributor share of a wallet's lines, whatever the route pool took (R6.12, R6.26).
- Showing a failure whose line its server never got (R4.21): a failed line counts toward its payer's cap once claimed,
  whatever the counts say, but a server can claim only the lines its payer sends it.
- Leaving in one write with stake counting on routes (R6.27): `leave` refuses while stake counts or is frozen, so a
  wallet takes its stake off each route first (the node does, then leaves). Stopping every route stake inside `leave`
  would need a loop over the wallet's routes.
- Paying execute prices (R4.11). `Domains.setSitePolicy` stores a site's price; skill lines split 90 / 5 / 5, and an
  execute line, a site's own price, has no entry kind here yet.
- Relayed writes paid in UNB (spec §24.3). There is no relayer or sponsor: every write is its writer's, in USDC (spec §76),
  and spec §79 retired the relayer and pay on fetch outright.
- The node posts, reports, verifies, declines and withdraws bounty stakes (`unbrowse-node bounty …`), but nothing on it
  calls `reopen`, `burnSilent` or `collect` yet: the poster may `reopen`, and anyone `burnSilent` or `collect`, by hand.
- From the 2026-11-02 audit, still open: a listing's `site` is the contributor's word on chain (D-5). Nodes don't run
  a fetched body whose call goes to another site than its listing names (`recipe::into_route`), so no honest payer's
  line pays it, but a payer that skips the node can; closing it on chain needs a proof that binds a route's hosts to
  its site. Inside `CREDIT_FINAL_EPOCHS` an earlier root still takes a content's credit (R2.18 as written), so a
  squatter with a guessed body can still take an entry in its first 7 epochs (D-3), and a copier that pays a line of its own on its copy, from a second wallet of its own, in the same `showAndClaim` that first shows it opens the window itself: the original must then contest within 7 epochs (finding 7b; a node contests for its own listings, `listing::contest`). Since the external security review round 3, 2026-11-04, only a passed line paying at least the contributor's fee, from another payer than the contributor, opens it (`LeanSettlement._claim`, `Listings.creditPaid`): a line of nothing, or one the copier pays its own entry, opens nothing. Since the Argus close-out (M21) the contributor's fee is no bar either, since the copier sets it: such lines add up, and the window opens only once they reach `Listings.CREDIT_OPEN_USDC` (5) whole USDC, the protocol's sum. Accepted limit: a copier that pays that much to its copy from a wallet the chain can't link to it still opens the window, losing every share that isn't the contributor's or a server's (at least 40% of it on a route, 10% on a skill), and an original whose node doesn't contest within the 7 epochs after that loses the credit for later claims (`test_aCopiersOwnFeeFloorNeverStartsItsCreditClock`). A key a wallet granted and hasn't
  revoked still speaks for it in a fraud proof (R-7: revoke a leaked key at once). The 18 Lows and 15 Infos of the
  report are not addressed here.

- From the external security review round 3, 2026-11-04: a round's draw goes on over as many calls of `draw` as it
  takes (`MAX_PROBES` each, `MAX_DRAW_PROBES` in all), so dead weight on the witness list (wallets that left, lowered
  their pledge or can't post) no longer ends a round with too few witnesses after one call. Since 10 November 2026 one
  controller holds one seat (`LeanSettlement.controllerOf`, the canonical root of the set every claimed payer-and-key pair joins, since the third audit round: reciprocal keys and chains of keys are one controller; before it, a wallet and every agent key that signed a claimed voucher
  for it), and the controllers of the requester, the wallet claimed and, on a re-check, the first round's requester and
  witnesses never sit. Still open, proposed to Lewis (economy design, spec §85 item 6 and §87): wallets the chain can't
  link stay separate parties, so splitting stake across unlinked wallets still wins seats in proportion to the stake
  (three seats of five take about half the pledged weight); and a site that controls what each witness fetches can make honest witnesses the losing
  minority, or have a re-check overturn their binding, and take a share of their answer deposits.
- Argus close-out, 11 November 2026. N11: a round keeps the seed its first `draw` call read, so a draw over several
  calls never runs past the hash history and burns its deposit (`test_http_aDrawThatTakesSeveralCallsKeepsItsSeedPastTheHashHistory`).
  M24: the list's tickets still never move, but anyone may `rebuild(n)` it, a few tickets a call, from the wallets
  that can still be drawn (enlisted, not left or marked, with their pledge still on routes), one ticket each at their
  pledge; once whole, draws read the new list, so dead weight leaves them. An enlisted wallet that can't be drawn is
  taken off, so its node enlists it again. Requests made meanwhile read the old list, and every round reads the list it
  was asked under (`test_http_deadWeightLeavesTheDrawsWhenTheListIsRebuilt`). Nothing calls `rebuild` on its own: a
  requester whose round starved, or any node, may. M20 stays open: drawing seats with replacement would make a party's
  seats follow its weight however it splits it, but a wallet could then hold several seats, so five seats would not be
  five fetches; that, and the node duty and tests built on distinct seats, is the owner's call. Accepted limit, the
  seed: it is one block's hash, so that block's proposer can try contents until a draw suits it. Mixing several
  consecutive hashes would hand the same choice to the last block's proposer, so it was not done; only a proposer can
  grind, and it gains only with witnesses of its own weighted on the list. Eligibility stays read at the draw: what a
  wallet can change after seeing the seed only takes it out, which never raises its party's seats
  (`testFuzz_http_droppingOutAfterTheSeedNeverGainsASeat`), while fixing it at the request would seat wallets that can
  no longer answer.

### The 10 November 2026 second-pass fixes

The findings the first pass left open as needing an economy or spec decision, each closed with the most conservative
rule that removes the attack. Each value named here is an owner-tunable default (a constant; changing it is a new
deployment). [MIGRATION.md](MIGRATION.md) has the detail.

| Finding | Rule now | Test |
|---|---|---|
| Unlinked-wallet early weight | earned stake weighs early only when its source added paid use: a contributor whose entry served a counting line on the route in the same transaction, and none that added no paid use; bounty builder parts, servers' shares and `stakeHeld` stake at par (`RouteStakes.stakeFor`, `_source`) | `test_a_bounty_from_a_wallet_the_chain_cannot_link_builds_at_par`, `test_earned_stake_from_a_line_that_added_no_paid_use_weighs_at_par`, `test_withheld_usdc_that_waited_is_staked_at_par` |
| Voids cheap for the contributor | a void burns the reporter's risk only by burning as much of its caller's own UNB (`Breaks.VOID_MATCH_BPS` = 100%); `FALSE_REPORT_SLASH_BPS` = 0, or a risk that rounds to zero, is refused | `test_a_void_costs_its_caller_what_it_burns_of_the_reporter`, `test_a_report_always_puts_something_at_risk` |
| Self-conviction freezing and burning backers | a proof takes at most `BACKING_CAP_BPS` (75%) of the fraudster's forfeited bond from backers in all; each backer's held earnings burn and its mark lasts in the share its stake was burned; a forfeited bond under `MIN_BACKING_BOND` (1,000 UNB) opens no proof, so a dust-bond self-conviction freezes nobody and each one that does costs the fraudster at least 750 UNB | `test_a_self_conviction_costs_backers_no_more_than_the_fraudster_loses`, `test_a_dust_bond_self_conviction_reaches_no_backer`, `test_fraud_aDustBondSelfConvictionReachesNoBacker` |
| Free failures bought with self-paid lines | a paid line counts toward `n` only when its contributor isn't the payer, its key or of the payer's controller; past the 5-failure floor a failure is free only while free failures' value stays within `FailureCap.FAIL_VALUE_BPS` (10%) of the counted paid value | `test_freeFailure_linesAPayerPaysItsOwnEntryBuyNoFreeFailures`, `test_freeFailure_paidUseCountsByWhatItPaid` |
| Silence burning a poster's stake after a reopen | only the poster reopens a released stake (`Bounties.reopen` reverts `NotPoster` for anyone else), so no one but the poster puts its stake back where reports and silence can burn it | `test_only_the_poster_reopens_a_released_stake` |
| Domain witnesses at no risk | answers fall on two sides (naming the round's wallet or not); with `MAJORITY` on one side every reveal on the other loses `minorityLossBps`, a "no file" answer included, as does every reveal off a value `MAJORITY` name; a witness that committed and never revealed loses the same; a round that fails without `MAJORITY` reveals against it refunds its requester (a re-check its challenger), and a drawn witness that never committed is taken off the list | `test_http_a_committed_witness_that_never_reveals_loses_as_a_minority_does`, `test_http_a_round_its_witnesses_leave_silent_refunds_the_requester`, `test_http_an_overturning_no_file_answer_carries_the_same_risk` |
| Sandwiching the burn batch and withholding | Settlement quotes, guards and caps every swap with the pool's steady views: `steadyQuoteUnbOut` is zero when the price has moved against a buyer by more than the pool's `MAX_DRIFT_BPS` (1%) since an earlier block, and `steadyReserveUsdc` is the reserve as it stood then; `UnbPool` keeps the block's starting reserves, `V4UnbPool` the price and liquidity it last saw in an earlier block (`poke`, its swaps, its constructor). The v4 quotes' gas is measured against `POOL_GAS` | `test_a_sandwich_in_one_transaction_buys_nothing`, `test_aPricePushedAgainstABuyerQuotesNothing`, `test_theV4QuotesFitPoolGas` |
| Lows | unfrozen stake cools `claims.unbond` before it leaves the bond (`RoutePool.coolBack`); an expired commitment may be made again (`FraudCourt.commit`); an earlier commitment revealed after an uncommitted one moves the proof's fraud epoch back to it, and a backer whose check came after is spared at `unfreeze` (`RouteStakes.refraud`); `DeployLean.s.sol` runs on chains 31337 and 1337 only | `test_unfrozen_stake_cools_before_it_leaves_the_bond`, `test_fraud_anExpiredCommitmentCanBeMadeAgain`, `test_fraud_anEarlierCommitmentMovesAFrontRunProofsEpochBack`, `test_theDeployScriptRunsOnADevnetOnly` |
| R2-CONTRACTS-2: reciprocal and chained agent keys as separate controllers | `controllerOf` is the root of a union-find over every claimed (payer, key) pair, joined by size so no wallet is more than log2 of its set from the root; the draw, FailureCap and every other party test compare roots; a join is never undone by revocation or expiry | `test_witness_draw_rejects_reciprocal_and_transitive_agent_controllers`, `test_failure_cap_links_transitive_agent_controllers`, `test_http_aKeyThatSignedForTheWalletStaysItsPartyAfterRevocation` |
| R2-CONTRACTS-1: a price pushed in one block became the next block's reference | Settlement's steady quote is held to the price's mean over `WINDOW_BLOCKS` (900, owner-tunable; `Twap`): `UnbPool` sums the price each block began at, exactly; `V4UnbPool` sums its samples (construction, its swaps, `poke`, the node once `sampleDue`), each gap valued at the better of its two ends for a buyer, so a sample of a pushed price weighs nothing. A push of `d` passes only once held about `(1 − 1%/d)` of the window; no mean until a pool has been priced a whole window | `test_settlement_swap_rejects_cross_block_price_manipulation`, `test_settlement_swap_rejects_cross_block_price_manipulation_v4`, `test_a_sandwich_in_one_transaction_buys_nothing` |
| R3-CONTRACTS-1: a transient v4 sample priced the elapsed blocks | the adapter's stretches between samples count at whichever end is nearer what the stretch before counted at, the blocks since the last sample at that, and no stretch steps more than `Twap.STEP_BPS` (1%) from the one before: a sample pushed either way and let go weighs nothing, a pushed pair moves the mean by at most 1% of the stretches it reaches | `test_transient_v4_sample_does_not_retroactively_price_elapsed_blocks` |

### The 2026-11-02 audit fixes

`/home/deck/work/audits/unbrowse-core-contracts-2026-11-02/REPORT.md` found 4 Highs and 11 Mediums; each fix has a
regression test built from its PoC's walk, named for the property that stops it.

| Finding | Fix | Test |
|---|---|---|
| B-1 (High) | the release is the poster's named call (spec §84): its own signed line names the stake and the report, and the claim releases; a declined report never releases. The first fix here, a separate `release` approval or `releaseFor` signature, is gone | `BountiesAttacks.t.sol` |
| B-2 (High) | a (builder, route) that failed on a stake is never paid on it again; a reopened stake takes only reports from after the reopen | `BountiesAttacks.t.sol` |
| R-1 (High) | `commitment(case, submitter, evidence)` binds the proof to be revealed | `test_aCommitmentWithoutTheProofTakesNoReporterShare` |
| R-3 (High) | `FraudCourt.pin`; Listings pins listings it credits to wallets with code; evidence takes the wallet's own key | `CourtAttacks.t.sol` |
| B-3 | reports per stake; `declineThrough` declines a stake's reports in one write; one live report per builder and stake; reports after `requestWithdraw` neither hold it nor burn the stake | `BountiesAttacks.t.sol` |
| S-1 | a passed line counts (spent, payer, renewal) only if it pays at least the entry's fee and not zero | `SettlementAttacks.t.sol`, `BountiesAttacks.t.sol` |
| S-2 | a join presses on the price only once its bond is posted | `SettlementAttacks.t.sol` |
| R-2 | `delegate(wallet, amount, routes)` splits first | delegation retired by spec §89; the test is removed |
| R-5 | spared bounty goes back on the route as bounty | `StakesAttacks.t.sol` |
| R-7 | no granted key is evidence (issue #184), so a revoked one frames nobody | `CourtAttacks.t.sol`, `Granted.t.sol` |
| R-8 | a check pays at least `MIN_CHECK_CENTS` | `test_aCheckPricedAtDustChecksNothing` |
| D-1 | an HTTP binding's inception is its bind time | `test_aDnssecProofSignedBeforeTheBindingIsStale` |
| D-2 | a returning witness takes its old slot | `test_enlistCyclingReusesTheSlot` |
| D-3 | credit final after `CREDIT_FINAL_EPOCHS` (partly: see above) | `test_aFinalCreditCantBeTakenByAnEarlierRoot` |
| D-5 | node-side check only (see above) | `recipe::a_body_never_runs_under_a_site_it_doesnt_call` |
| 2026-11-04 #7a | a witness is excluded as a key of the requester's or wallet's only while that key is granted, unrevoked, unexpired and has signed for it (`linked`) | `test_http_aClaimantCannotExcludeWitnessesByGrantingThemKeys`, `test_http_aRevokedOrExpiredKeyNoLongerLinksAWitness` |
| Argus M21 | the window opens only at the protocol's sum of others' paid use, not at the copier's own fee | `test_aCopiersOwnFeeFloorNeverStartsItsCreditClock` |
| 2026-11-04 #7b | the credit window opens at the first paid use or the first correction, not at a `show` | `test_aCopyShownBeforeTheFirstClaimNeverBecomesFinal`, `test_aCreditGoesFinalAfterAPaidPlainClaim` |

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0), OpenZeppelin Contracts (MIT), ENS's DNSSEC
oracle (`lib/ens-contracts`, MIT) and ENS's Buffer library (`lib/ensdomains-buffer`, BSD-2-Clause), each with its own
licence file; the two ENS ones also carry an `UPSTREAM` naming the commit and each file's hash.
