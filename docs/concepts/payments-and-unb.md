# Payments and UNB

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

- **Its price.** The bond opens at **250,000 UNB** and is repriced at each epoch's close: up when more wallets join
  than the 30-epoch average (each proven fraud counts as 10 joins), down at most 12.5% an epoch, never below the
  **50,000 UNB** floor. A wallet's base price is the lowest close since it joined, so a later wave of joins never
  raises an earlier wallet's bond (R6.4 to R6.10).
- **Filling it.** Listing needs nothing up front. Bounty UNB fills the bond first; after that, **50%** of each USDC claim
  is withheld, swapped for UNB through the pool and locked in the bond, until the bond reaches its base price. Withheld
  UNB stays the wallet's (R6.8, R6.9). The earlier target that grew with a wallet's share of fees (R6.22) retired with
  spec §71.
- **Verifiers earn a share of a route's pool.** A wallet assigns parts of its bond, own and delegated, to any route
  (R6.24). Each route's pool, 30% of the contributor share of every passed line claimed on it, is paid to the stake there
  pro rata (R6.25, R6.26). Stake counts while the wallet verifies the route: within 4 epochs, its entry served a claimed
  line another identity paid, or it paid another identity's entry there at its price and the line was claimed (a check),
  from the epoch close after the first (R6.27, R6.29). Stake taken off cools for 30 epochs before it is free. Unassigned
  bond earns nothing.
- **Delegation.** Any address may delegate UNB to a bonded wallet. It counts in that wallet's bond and may be staked; the
  delegators are paid `1 − κ` of the wallet's pool earnings in proportion of delegated to total bond, and share its
  forfeits. Taking it out waits 30 epochs (R6.30).
- **Stake never moves a pick.** Picks and capacity follow results, never stake (R5.21); stake decides nothing but its
  share of the pooled fees (R10.16).
- **Capacity.** A wallet's entries take at most $2.00 of paid fees a day plus 0.2 times its clean fees to date; past that,
  clients skip them until the next epoch (R6.12).
- **What forfeits it.** Only provable fraud, such as two conflicting statements signed by one key, or a published body
  holding a credential. A forfeit burns the filled bond and every claim still vesting. Claims vest for 14 epochs and are
  never clawed back after that; bond leaves 30 epochs after it is asked for (R6.14 to R6.17).
- **Backers.** Anyone may supply the UNB for a top-up the wallet signs; it becomes the wallet's and the contract records
  no backer (R6.23). A sponsor that wants a share of the wallet's earnings delegates instead (R6.30). Partner bonds
  lent by the reserve retired with spec §73.
- **It can't be sold.** An identity that changes owner counts as having left (R6.21).

## Bounties

A caller who needs a route nobody has listed posts a bounty in USDC. On delivery it is swapped for UNB and split **90%**
to the builder (filling its bond first), 5% burned, 5% platform. For the first 12 months the founder posts bounties from
the rewards reserve, **50,000 UNB** per accepted route (spec §8).

## Getting started, in the papers

The rewards reserve pays the gas for a new identity's first three writes: registering its node, setting its metadata,
and its first deposit, which is its own USDC (R9.17 to R9.20). There is no trial credit: the owner removed it on
31 October 2026 (R3.35 and R9.21 to R9.23 are marked removed), so every fee is paid from a deposit and splits like any
other.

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
bond per wallet with the papers' price rule and base price (`Bond.sol`, `_join`, `_foldBase`); withholding into it to
the base price through the UNB/USDC pool (`_withhold`, `Pool.sol`); stake on routes and each route's pool, with checks,
lapses, cooling, the warm-up and delegation (`RouteStakes.sol`, `RoutePool.sol`, `collectPool`; spec §71, §73); fraud
proofs committed and revealed to `FraudCourt.sol`, with the backers' freeze, the accident vote and marks (spec §73.5);
14-epoch vesting (`_vest`,
`withdrawVested`); unbonding above the base price and the stake on routes after 30 epochs (`requestUnbond`, `unbond`). A top-up is the wallet's own write and the contract
records no backer (`postBond`, R6.23); a backer's UNB has to reach the wallet first, since `postBond` takes it from the
caller. Agents pay
other contributors' fees with nothing to approve, up to `max_fetch_usdc` (0.05 USDC) a fetch and the key's cap
(`api.rs` `call_entry`, `chain::reserve`). The node claims by itself once a claim is worth its gas
(`chain::claim_due`, [MONEY.md §2](../MONEY.md#2-every-action-that-needs-funds)). New owners get a sponsored start
([ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start)).

**Differs from the papers**, roughly in order of how much it matters to an owner:

| | The papers | The code |
|---|---|---|
| A failed use | costs a payer with the refund right only the serving share, burned; a payer without the right pays in full (R4.20 to R4.24) | pays **nothing**, whoever the payer: `_claim` reverts a line not marked passed (`LineFailed`), and the node's voucher counts passed lines only (`chain.rs` `running_voucher`, `cumulative`). There is no refund right and no record to earn it; contributors carry every false fail |
| A payer's failure rate | public, from `lines` and `passedLines` on each voucher (R3.13) | not recorded: a voucher carries only `cumulative` and `receiptsRoot` |
| Getting started | the reserve pays the gas of a new identity's first 3 writes (R9.20); no trial credit | a sponsor on Unbrowse's site, reached by signing in with Privy, pays the gas of the node's first three writes (its identity, its metadata, its first deposit, each at most **0.1 USDC** of gas) through an EIP-7702 delegation to `UnbrowseAccount`, against an allowlist of selectors. One signup per Privy user, node and owner wallet. No credit, nothing from a reserve: the sponsor's own wallet, under a daily cap ([ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start), [MONEY.md §5](../MONEY.md#5-sponsored-start)) |
| The burn | paid into a buffer at claim time; `burnBatch` once an epoch swaps at most 0.5% of the pool's USDC reserve (R4.6, R4.8) | batched as specified: a claim adds it to `burnBuffer`, and `burnBatch`, once an epoch, swaps at most 0.5% of the pool's USDC reserve, repaying its caller a fixed 250,000 gas at the base fee plus 10% from the buffer; a batch that can't swap reverts and the buffer waits. The bought UNB is burned. The node runs it from its claim loop |
| Withholding into the bond | always 50% of a claim while short (R6.9) | skipped, and the claim paid in full, when the pool swap can't be made (`WithholdSkipped`) |
| A check | pays another identity's entry at the price in its signed listing (R6.29) | pays another wallet's entry at least at that contributor's published `feeOf`: a listing carries only a hash of its terms (`RouteStakes.line`) |
| The juror rule | a bond at its base for 90 epochs, no entry on the route (R6.34) | joined 90 epochs ago and at its base now, with no stake on the route; the chain keeps no history of the bond and no index of entries by route (`FraudCourt.isJuror`) |
| Vesting | each claim 14 epochs after it is made (R6.14) | held in per-epoch buckets, 14 of them, so a claim vests 14 epochs after the start of the epoch it was made in (`_vest`, `withdrawVested`) |
| Epochs | 24 hours counted in blocks, never timestamps (R0.7, R1.28); agent-key expiry in blocks (R1.20) | `block.timestamp / epochLength` (`epoch()`), with `epochLength` 86,400 (`chain.rs` `EPOCH`); expiry in unix seconds |
| Price | each entry's schedule, possibly by payer (R3.31) | one fee per contributor for all its entries (`setFee`), auto-repriced at most once an epoch |
| The pool | the routed default UNB/USDC pool (R9.27) | a stand-in constant-product pool with the 4% fee (`Pool.sol` `FEE_BPS`), fixed at construction: nobody can replace it (R10.3) |
| Gas for protocol writes | relayed writes reimbursed in USDC from the writer's deposit or payout, gas plus 10% (R1.7, R6.18) | the node pays its own gas; the sponsor pays allowlisted writes for a new owner; there is no relayer margin |

**Not built yet.**

- Capacity (R6.12): `Bond.capacity` exists as arithmetic, and nothing calls it.
- The credential-leak proof (R6.15 (b)): only equivocation, two conflicting listings signed by one key, can be proven
  (`FraudCourt`).
- A moved identity leaving (R6.21), bounties of either kind (§8),
  pay on fetch (R4.30), skill calls and execute prices (§4.3).
- DNSSEC domain proofs: escrow is paid to whoever the admin binds a domain to (`bindDomain`, `claimEscrow`).
- The token's supply and allocation: no contract here mints UNB or holds an allocation. Devnet and testnet use a test
  UNB whose deployer can mint (`UNB.sol` `faucet`); on Arc mainnet the operator names the bond token at deploy time
  (`UNBROWSE_ARC_MAINNET_UNB`, [OPERATIONS.md §3](../OPERATIONS.md#3-deploying-a-networks-contracts)).
- Nothing is deployed on Arc testnet or mainnet yet (`unbrowse-node/app/networks/*.json`, `"deployment": null`).

Related: [Three parties, one node](the-node.md) · [MONEY.md](../MONEY.md).
