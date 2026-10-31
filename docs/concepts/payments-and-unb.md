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
node that served the body, **5%** to the platform, and **5%** buys UNB and destroys it (R4.1). Search is free, running a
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
  is withheld, swapped for UNB through the pool and locked in the bond, until the bond reaches its target. Withheld UNB
  stays the wallet's (R6.8, R6.9).
- **Its target grows with the wallet's share of fees.** A wallet that takes more of the fees can harm more callers, so it
  owes more: its target is its base price, or its base price times its clean fees (claims over 14 epochs from payers an
  audit can't link to it) against the clean fees per filled bond, whichever is larger. Splitting into many wallets
  never lowers the total (R6.22).
- **Stake never buys share.** Picks, pay and capacity follow results, never stake (R5.21, R10.6).
- **Capacity.** A wallet's entries take at most $2.00 of paid fees a day plus 0.2 times its clean fees to date; past that,
  clients skip them until the next epoch (R6.12).
- **What forfeits it.** Only provable fraud, such as two conflicting statements signed by one key, or a published body
  holding a credential. A forfeit burns the filled bond and every claim still vesting. Claims vest for 14 epochs and are
  never clawed back after that; bond leaves 30 epochs after it is asked for (R6.14 to R6.17).
- **Backers and lending.** Anyone may supply the UNB for a top-up the wallet signs; it becomes the wallet's and the
  contract records no backer (R6.23). The rewards reserve may lend bonds only to named partners under a disclosed
  agreement (R9.24 to R9.26).
- **It can't be sold.** An identity that changes owner counts as having left (R6.21).

## Bounties

A caller who needs a route nobody has listed posts a bounty in USDC. On delivery it is swapped for UNB and split **90%**
to the builder (filling its bond first), 5% burned, 5% platform. For the first 12 months the founder posts bounties from
the rewards reserve, **50,000 UNB** per accepted route (spec §8).

## Getting started, in the papers

Unbrowse's sponsor, not the reserve, pays for a new owner's start, in USDC, one sign-up per person, checked off chain.
It pays the gas of the node's own Unbrowse writes up to **$0.25** a sign-up, and grants **$0.50** of fee credit in
Settlement, with no deposit asked. A call paid from fee credit **pays nobody**: no contributor, site, server, burn or
platform share, so farming credit gains nothing. The spent credit's USDC goes to the platform, never back to whoever
granted it (R9.17, R9.21, R9.22, R3.35; spec §70).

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
bond per wallet with the papers' price rule, base price and fee-share target (`Bond.sol`, `_join`, `_foldBase`,
`_targetOf`); withholding into it through the UNB/USDC pool (`_withhold`, `Pool.sol`, replaceable by `setPool`); 14-epoch
vesting (`_vest`, `withdrawVested`); unbonding above target after 30 epochs (`requestUnbond`, `unbond`). A top-up is the wallet's own write and the contract
records no backer (`postBond`, R6.23); a backer's UNB has to reach the wallet first, since `postBond` takes it from the
caller. Agents pay
other contributors' fees with nothing to approve, up to `max_fetch_usdc` (0.05 USDC) a fetch and the key's cap
(`api.rs` `call_entry`, `chain::reserve`). The node claims by itself once a claim is worth its gas
(`chain::claim_due`, [MONEY.md §2](../MONEY.md#2-every-action-that-needs-funds)). New owners get a sponsored start
([ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start)).

**Differs from the papers**, roughly in order of how much it matters to an owner:

| | The papers | The code |
|---|---|---|
| A failed use | costs a payer with the refund right only the serving share, burned; a payer without the right pays in full (R4.20 to R4.24) | the later spec's **free-failure cap** (§70.1): a failed line pays nobody and costs nothing while the payer's failed lines over 30 epochs stay within 25% of its lines, never fewer than 5; past it, it pays in full under the split (`FailureCap`, made by Settlement; `_claim` reverts a free one `LineFailed`). The node claims only the failures past the cap (`chain::claim`, `chargeableFailures`) |
| A payer's failure rate | public, from `lines` and `passedLines` on each voucher (R3.13) | public: each voucher carries `lines` and `passedLines`, and `FailureCap.countsOf` sums them over the window. The counts are what the agent key signed; nothing on chain checks them against the lines ([MONEY.md §7](../MONEY.md#7-known-gaps)) |
| Getting started | the sponsor grants $0.50 of fee credit with no deposit and pays up to $0.25 of gas a sign-up; credit is spent before the deposit, and a call paid from it pays nobody, its USDC going to the platform (R9.17, R9.21, R9.22) | the sponsor on Unbrowse's site, reached by signing in with Privy, grants the **0.5 USDC fee credit** (`grantCredit`, `creditOf`), and pays up to **0.25 USDC of gas** for the node's own writes through an EIP-7702 delegation to `UnbrowseAccount`, against an allowlist of selectors. One signup per Privy user, node and owner wallet. Settlement pays nobody from a credit line and sends its USDC to the platform, as the papers say. But the node writes no credit lines yet, so the credit is never spent and a node's fees come from its deposit alone ([ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start), [MONEY.md §5](../MONEY.md#5-sponsored-start), [MONEY.md §7](../MONEY.md#7-known-gaps)) |
| The burn | paid into a buffer at claim time; `burnBatch` once an epoch swaps at most 0.5% of the pool's USDC reserve (R4.6, R4.8) | batched as specified: a claim adds it to `burnBuffer`, and `burnBatch`, once an epoch, swaps at most 0.5% of the pool's USDC reserve, repaying its caller a fixed 250,000 gas at the base fee plus 10% from the buffer; a batch that can't swap reverts and the buffer waits. The bought UNB is burned. The node runs it from its claim loop |
| Withholding into the bond | always 50% of a claim while short (R6.9) | skipped, and the claim paid in full, when the pool swap can't be made (`WithholdSkipped`) |
| Clean fees for the target | only from payers an audit can't link to the wallet (R6.22) | every claim counts: there is no audit (`_earn`) |
| Vesting | each claim 14 epochs after it is made (R6.14) | held in per-epoch buckets, 14 of them, so a claim vests 14 epochs after the start of the epoch it was made in (`_vest`, `withdrawVested`) |
| Epochs | 24 hours counted in blocks, never timestamps (R0.7, R1.28); agent-key expiry in blocks (R1.20) | `block.timestamp / epochLength` (`epoch()`), with `epochLength` 86,400 (`chain.rs` `EPOCH`); expiry in unix seconds |
| Price | each entry's schedule, possibly by payer (R3.31) | one fee per contributor for all its entries (`setFee`), auto-repriced at most once an epoch |
| The pool | the routed default UNB/USDC pool (R9.27) | a stand-in constant-product pool with the 4% fee (`Pool.sol` `FEE_BPS`); the platform may replace it (`setPool`), a power the spec doesn't give it (R1.10) |
| Gas for protocol writes | relayed writes reimbursed in USDC from the writer's deposit or payout, gas plus 10% (R1.7, R6.18) | the node pays its own gas; the sponsor pays allowlisted writes for a new owner; there is no relayer margin |

**Not built yet.**

- Capacity (R6.12): `Bond.capacity` exists as arithmetic, and nothing calls it.
- The fraud forfeit (R6.15, R6.16): `Bond.forfeit` is arithmetic only; no proof can be submitted, so no bond is ever
  burned and the price's fraud count stays 0.
- A moved identity leaving (R6.21), bounties of either kind (§8), partner bonds lent by the reserve (R9.24 to R9.26),
  pay on fetch (R4.30), skill calls and execute prices (§4.3).
- DNSSEC domain proofs: escrow is paid to whoever the admin binds a domain to (`bindDomain`, `claimEscrow`).
- The token's supply and allocation: no contract here mints UNB or holds an allocation. Devnet and testnet use a test
  UNB whose deployer can mint (`UNB.sol` `faucet`); on Arc mainnet the operator names the bond token at deploy time
  (`UNBROWSE_ARC_MAINNET_UNB`, [OPERATIONS.md §3](../OPERATIONS.md#3-deploying-a-networks-contracts)).
- Nothing is deployed on Arc testnet or mainnet yet (`unbrowse-node/app/networks/*.json`, `"deployment": null`).

Related: [Three parties, one node](the-node.md) · [MONEY.md](../MONEY.md).
