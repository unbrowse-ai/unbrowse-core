# Payments and UNB

> **Status, 11 November 2026.** This page describes the contracts and node as they are built and deployed: the
> five-way fee split, the entry bond and the route pool. A route-coin design is proposed to replace that economy
> (unbrowse-papers PR 105; modelled in Quint in [`unbrowse-settlement/spec/coins/`](../../unbrowse-settlement/spec/coins/README.md)).
> It is not adopted and nothing here implements it. `papers/` in this repository is a copy of the papers as merged, so
> it changes only when that PR merges.

Agents pay for routes in dollars (USDC, a dollar stablecoin), never in UNB. UNB is a fixed-supply token with three jobs
in the papers: the bond a wallet that lists routes owes, the currency bounties pay builders in, and what a share of
every fee buys and burns. Paying for use in dollars and for growth in UNB is the subject of
[*Two Currencies for a Commons*](../../papers/economy.md); every number below is a parameter in Annex A of
[the protocol](../../papers/protocol.md), which wins where this page and it disagree about the design. For what runs,
the code wins, and the last section says where they differ.

## Who pays, and in what

A fetch costs what its contributor charges, in USDC. The client suggests **$0.01** a fetch; each contributor sets its
own price (R3.30, R3.33). Each fee splits **55%** to the contributor, **30%** to the website's escrow, **5%** to the
node that served the body, **5%** to the platform, and **5%** buys UNB and destroys it (R4.1). Of the contributor's 55%,
**70%** goes to the entry that served and **30%** to the pool of its route, shared among the UNB staked there; with no
stake counting on the route, the entry gets all 55% (R6.25). Search is free, running a
route is free, and nothing is converted on the payment path: no price feed sits on it (R3.29, R3.34).

The windows explain the bond and verifying where their controls are (Wallet: Your bond; Settings: Earn from routes I
use), and show earnings by source: from your routes, from verifying and from serving ([MONEY.md](../MONEY.md)).

Payments are off chain until claimed. The owner deposits USDC and authorises each agent key with a cap per epoch and an
expiry. Each paid fetch adds a line to the agent's running **voucher**, a message its key signs. Each payee later
**claims** its line on chain, with a Merkle proof, and is paid from the payer's deposit at once (R3.13, R3.22). An epoch
is 24 hours.

## When a use fails

The caller's client checks each answer mechanically (status, final host, answer shape) and signs the result into the
line (R3.17). In the papers nobody is paid for a failure, but what a failure costs the caller depends on its record.
A caller with the **refund right** (at least 20 paid uses, on 3 sites, over 2 epochs, with at most 25% marked failed)
pays in full only for uses that passed; a failed one costs it only the serving share, which is burned. A caller without
that record pays for what it fetched, passed or failed (R4.20 to R4.24). Each voucher carries its count of lines and
passed lines, so every payer's failure rate is public, and servers may refuse the right to a payer whose estimated
false-fail rate is high (R3.13, R4.27).

## The bond

A wallet that lists routes has **one refundable bond** in UNB, covering every key, node and entry it has. Callers bond
nothing (R6.1).

- **It is stake, with no price.** The bond is exactly the UNB the wallet has staked on routes, all of it the wallet's own,
  stake cooling off a route included. It starts at zero; there is no bond price, floor, join price or base price (spec §85,
  which retired R6.4 to R6.7, R6.10 and R6.20).
- **Filling it.** Listing needs nothing up front. The builder's part of a released bounty is staked on the bounty's
  route; **50%** of every USDC claim of a wallet that lists is withheld, swapped for UNB through the pool and staked on
  the routes the claim's lines came from, pro rata; top-ups the wallet signs are staked on routes it names.
  Withholding has no target, so it applies to every claim. Withheld UNB stays the wallet's, and comes back by
  unstaking (R6.8, R6.9, R6.24).
- **Verifiers earn a share of a route's pool.** A wallet assigns parts of its bond to any route
  (R6.24). Each route's pool, 30% of the contributor share of every passed line claimed on it, is paid to the stake there
  pro rata to its weight (R6.25, R6.26): stake weighs its UNB, and stake earned while the route is new (a claim's withheld
  half, a builder's bounty part) weighs up to 12 times as much, fading with the route's paid use (spec §93, R6.38). Stake counts once the wallet verifies the route, and keeps counting until it is taken off (spec §91): its entry served a claimed
  line another identity paid, or it paid another identity's entry there at its price and the line was claimed (a check),
  from the epoch close after the first (R6.27, R6.29). Stake taken off cools for 30 epochs before it is free. Unassigned
  bond earns nothing.
- **Stake never moves a pick.** Picks and capacity follow results, never stake (R5.21); stake decides nothing but its
  share of the pooled fees (R10.16).
- **Capacity.** A wallet's entries take at most $2.00 of paid fees a day plus 0.2 times its clean fees to date; past that,
  clients skip them until the next epoch (R6.12).
- **What forfeits it.** Only provable fraud, such as two conflicting statements signed by one key, or a published body
  holding a credential. A forfeit burns the filled bond and every claim still vesting. Claims vest for 14 epochs and are
  never clawed back after that; bond leaves 30 epochs after it is asked for (R6.14 to R6.17).
- **Backers.** Anyone may supply the UNB for a top-up the wallet signs; it becomes the wallet's and the contract records
  no backer (R6.23). There is no delegation (spec §89): a holder that wants pool earnings stakes on a route itself and checks it (R6.27). Partner bonds
  lent by the reserve retired with spec §73.
- **It can't be sold.** An identity that changes owner counts as having left (R6.21).

## Bounties

A bounty is a **bounty stake**: UNB a holder locks on a route that doesn't exist yet, for an intent it wants answered
("index facebook"). This is the one bounty kind of spec §80 (papers PR lekt9/unbrowse-papers#46, merged); the reserve bounties, launch sponsorship and USDC bounties before it are retired.

- **Posting.** Anyone holding UNB posts any multiple of **1,000 UNB**. No fee, no deadline; stakes on one intent stack,
  each keeping its poster (R8.1 to R8.3). There is no reserve or founder pool: the founder posts as any holder (R8.12).
- **Reporting.** A builder names its live entry against one bounty stake. Nobody judges it. A builder holds one live
  report per stake (R8.4).
- **Release.** Only the poster's named call releases its stake: a passed paid call to that entry whose signed receipt
  line names the stake and the report. The stake is released when that line is claimed. A call that names nothing
  releases nothing, nobody else's calls count, and a declined report is never released (R8.26, R8.31, spec §84).
- **The split** of a stake `x` (R8.9, R8.10, R8.27): the builder's part, **50%** (`bounty.builder_share`), less
  5% of `x` burned and 5% to the platform, is staked on the reported route in the builder's name: its bond, which leaves
  only by unstaking and which a fraud proof forfeits (R8.10, R8.11). The other **50%** goes into the poster's bond, staked
  on that route in its name: ordinary
  route stake, earning from the route's pool while it checks, and taken back with `unstakeFrom`.
- **Withdrawing** an unreleased stake waits the 30-epoch unstake period; a release due inside it still pays (R8.6).
  Reports filed before the request still owe an answer, and one batch decline answers them all. Reports filed after it
  neither hold the withdrawal up nor can burn the stake.
- **A failed route** (its entry goes dark, or the builder is taken down or convicted): the poster's stake still on it
  comes back to the bounty and moves on to the next reported route the poster verifies by use (R8.5). That is a release
  of what remains: the next builder nets 40% of it, 5% burns, 5% to the platform, the rest stays staked on the new
  route. A 20,000 UNB stake leaves 10,000, then 5,000, 2,500, 1,250.
- **Fraud.** A verified builder's conviction burns none of the poster's bounty stake (R8.30, owner, 2 November 2026).
- **Self-dealing** only moves the poster's own UNB, less the 10% burn and platform: it never profits (R8.29).
- **Respond window** (R8.28, `bounty.respond_window` 30 epochs): a poster must verify or decline (free, public) each
  report within 30 epochs, or its whole stake burns; anyone may call the burn.
- **The node does these steps once the owner turns them on** (`bounty auto on`; spec §88, R8.32 to R8.35, off by default
  since the security review of 4 November 2026, and the owner answers its own reports until then, told with 3 epochs
  left), each judged by the owner's agent: it reports a
  listed route the agent says does an open bounty's intent (skipping posters whose public record is mostly declines:
  `bounty.skip_min_declines` 3, `bounty.skip_decline_share` 0.8); it releases the owner's bounty when the agent uses a
  reported route and says it does, or declines the report when it says it doesn't; and it tells the agent when a report
  has `bounty.answer_lead` 3 epochs left, then declines what is unanswered at the window's last epoch, so a stake never
  burns by silence. The owner switches it off with `unbrowse-node bounty auto off` or in Settings. These are client
  rules: nothing on chain changes.

## Getting started, in the papers

There is no sponsor and no faucet (spec §76, which retired R9.17 to R9.20): every write is paid by its writer in USDC on
Arc, and a wallet that only earns needs a few cents once, for its identity. There is no trial credit either: the owner
removed it on 31 October 2026 (R3.35 and R9.21 to R9.23 are marked removed), so every fee is paid from a deposit and
splits like any other.

## Supply and allocation, in the papers

**1,000,000,000 UNB**, minted once; burns only remove it (R9.1). At genesis: a public launch pool of 67% (proposed), a
rewards reserve of 10% locked in the utility contract, a treasury of 5% and 10% locked 3 and 6 months, and the team's
8% locked 3 months. No airdrop. The team intends to buy up to 7% at launch from disclosed wallets, which is insider UNB,
not outside demand. A 4% trade tax is proposed (spec §9). The token launches on gates, not a date: 50 outside paying
wallets in a month, audited contracts, a legal opinion and the pilot's measures (R11.8).

## The caveats

- **UNB carries no vote.** Holding it is how a wallet stakes.
- **It can rise and it can fall.** Paid use burns UNB and supply only falls; nothing promises a price, and a thin early
  pool moves on small swaps. A fall also cuts what a bond costs a cheater.
- **The burn is a buyback**, and is called one. It grows only with paid use (R4.7).
- **USDC's issuer can freeze it.** Fees are in dollars, so that risk is real.

Nothing here is an offer of any token or a promise of any price or return.

## In the code today

**Built.** USDC fees are real on Arc, with 6 decimals, and the split is the papers' 55/30/5/5/5
(`unbrowse-settlement/src/lean/LeanSettlement.sol` `_claim`; [MONEY.md §3](../MONEY.md#3-where-money-flows),
[§6](../MONEY.md#6-decimals)). Deposits, agent keys with a cap per epoch and an expiry, running vouchers and direct
claims, a two-epoch withdrawal delay: `deposit`, `authorizeAgent`, `claim` / `claimBatch`, `requestWithdraw`. One UNB
bond per wallet, its stake on routes from zero (`RouteStakes.sol`, spec §85); half of every claim withheld through the
UNB/USDC pool and staked on the claim's routes (`_withhold`, `Pool.sol`); stake on routes and each route's pool, with checks,
checks, cooling, the warm-up (`RouteStakes.sol`, `RoutePool.sol`, `collectPool`; spec §71, §73, §91); fraud
proofs committed and revealed to `FraudCourt.sol`, with the backers' freeze, the accident vote and marks (spec §73.5);
14-epoch vesting (`_vest`,
`withdrawVested`); stake taken off a route cools 30 epochs and then leaves the bond, the wallet's own UNB withdrawable at
once (`unstakeFrom`, `release`, `unbond`). A top-up is the wallet's own `stakeOn` and the contract records no backer
(R6.23); a backer's UNB has to reach the wallet first, since the top-up takes it from the caller. Agents pay
other contributors' fees with nothing to approve, up to `max_fetch_usdc` (0.05 USDC) a fetch and the key's cap
(`api/call.rs` `call_entry`, `chain::reserve`). The node claims by itself once a claim is worth its gas
(`chain::claim_due`, [MONEY.md §2](../MONEY.md#2-every-action-that-needs-funds)). A new owner's node pays its own way
([ONBOARDING.md §3](../ONBOARDING.md#3-paying-your-own-way)).

**Differs from the papers**, roughly in order of how much it matters to an owner:

| | The papers | The code |
|---|---|---|
| The burn | paid into a buffer at claim time; `burnBatch` once an epoch swaps at most 0.5% of the pool's USDC reserve (R4.6, R4.8) | batched as specified: a claim adds it to `burnBuffer`, and `burnBatch`, once an epoch, swaps at most 0.5% of the pool's USDC reserve, repaying its caller a fixed 250,000 gas at the base fee plus 10% from the buffer; a batch that can't swap reverts and the buffer waits. The bought UNB is burned. The node runs it from its claim loop |
| Withholding into the bond | always 50% of a claim of a wallet that lists (R6.9) | when the pool swap can't be made, still withheld: it waits as USDC until the wallet's `stakeHeld` swaps it, and a fraud proof forfeits it (`WithholdHeld`) |
| Vesting | each claim 14 epochs after it is made (R6.14) | held in per-epoch buckets, 14 of them, so a claim vests 14 epochs after the start of the epoch it was made in (`_vest`, `withdrawVested`) |
| Epochs | 24 hours counted in blocks, never timestamps (R0.7, R1.28); agent-key expiry in blocks (R1.20) | `block.number / epochBlocks` (`epoch()`), with `epochBlocks` from the network file (`epoch_blocks`); expiry a block number |
| Price | each entry's schedule, possibly by payer (R3.31) | one fee per contributor for all its entries (`setFee`), auto-repriced at most once an epoch |
| The pool | the routed default UNB/USDC pool (R9.27) | a stand-in constant-product pool with the 4% fee (`Pool.sol` `FEE_BPS`), fixed at construction: nobody can replace it (R10.3) |
| Gas for protocol writes | every write paid by its writer; only the `burnBatch` caller is repaid, gas plus `fees.batch_margin` (spec §79) | as specified: the node pays its own gas (spec §76: no sponsor), and `burnBatch` repays its caller at `BATCH_MARGIN_BPS` (10%) |

**Not built yet.**

- Capacity (R6.12): `Bond.capacity` exists as arithmetic, and nothing calls it.
- A moved identity leaving (R6.21), and execute prices (§4.3). Pay on fetch (R4.30) and the relayer (R1.7) are
  retired by spec §79, not missing.
- `fraud.detector` and `fraud.proof_system` (the pinned leak detector and its proving system) are OPEN (owner): the
  contract fixes them at deployment (`FraudCourt.DETECTOR`, the verifier), so the leak proof is built but unfixed.
- The token's supply and allocation: no contract here mints UNB or holds an allocation. Devnet and testnet use a test
  UNB whose deployer can mint (`UNB.sol` `faucet`); on Arc mainnet the operator names the bond token at deploy time
  (`UNBROWSE_ARC_MAINNET_UNB`, [OPERATIONS.md §3](../OPERATIONS.md#3-deploying-a-networks-contracts)).
- Arc mainnet is not deployed yet (`unbrowse-node/app/networks/arc-mainnet.json`, `"deployment": null`); Arc testnet's
  contracts are recorded in `arc-testnet.json`.

Related: [Three parties, one node](the-node.md) · [MONEY.md](../MONEY.md).
