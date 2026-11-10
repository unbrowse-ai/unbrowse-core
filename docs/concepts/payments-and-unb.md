# Payments and UNB

> **Status, 11 November 2026.** The design changed on 10 November 2026 to **route coins**, and the first part of this
> page describes them. The contracts and the node have not been rebuilt for route coins. They still run the earlier
> economy: the five-way fee split, the entry bond and the route pool. The last section, "In the code today", says what
> is built. Route coins are specified in unbrowse-papers PR 105 and modelled in Quint in
> [`unbrowse-settlement/spec/coins/`](../../unbrowse-settlement/spec/coins/README.md), and nothing here implements them yet.

Agents pay for routes in dollars (USDC, a dollar stablecoin), never in UNB. UNB is a fixed-supply token with three jobs
in the design: each route's coin trades against it, bounties are posted in it, and a share of every fee buys it and
burns it. The money is the subject of [*Paying for the Map*](../../papers/economy.md). The copy in `papers/` is the
earlier draft, from before route coins, until unbrowse-papers PR 105 merges; rule names on this page (R4.1,
`coin.split`) are those of the current spec, `protocol/spec/` in unbrowse-papers, which wins where this page and it
disagree about the design. For what runs, the code wins, and the last section says where they differ.

## Who pays, and in what

Nobody sets a central price. Each contributor sets the price of its own entry in USDC, and the only floor is USDC's
smallest unit, $0.000001. The client suggests no price; entries that work equally well compete on it (R3.30, R3.33). A
site that has proved its domain may set a floor for its own routes (R4.17). A node never pays more than its owner's
maximum for one fetch (R3.3).

A node pays **once** when it fetches a route version. It keeps the body and reuses it with no new payment while that
version works (R3.12). Search is free, running a route is free, and no price feed sits on the payment path (R3.29,
R3.34).

Each passed fee splits three ways (R4.1):

| Share | Goes to |
|---|---|
| **65%** | the **route**: it pays the coins already staked on the route, and buys the route's coin for the payer with the rest |
| **30%** | the **website's** escrow, claimed by proving the domain |
| **5%** and rounding | buys UNB and **burns** it |

The node that served the body and the platform take no share of a fee. There are no skill fees and no execute prices.

Payments are off chain until claimed. The owner deposits USDC and authorises each agent key with a cap per epoch and an
expiry. Each paid fetch adds a line to the agent's running **voucher**, a message its key signs. Each payee later
**claims** its line on chain, with a Merkle proof, and is paid from the payer's deposit at once (R3.13, R3.22). An epoch
is 24 hours.

## When a use fails

The caller's client checks each answer mechanically (status, final host, answer shape) and signs the result into the
line (R3.17). A failed line pays nobody and costs its payer nothing while the payer is within the **free-failure cap**:
its failed lines over the last 30 epochs are at most 25% of its paid lines, or of 20 lines if it has fewer. So a fresh
payer fails for free at most 5 times before its 20th paid line. Beyond the cap a failed line pays as a passed one
(R4.20, R4.22). The contract counts paid lines from what is claimed, never from what a voucher says, so a payer can't
buy free failures by signing a count (R4.21). Each voucher carries its count of lines and passed lines, so every
payer's failure rate is public, and servers may refuse a payer whose estimated false-fail rate is above 10% (R3.13,
R4.27).

## Route coins

### One coin per entry

An entry is one route body, named by its hash, and it may have one coin with a fixed supply of **1,000,000,000**. An
exact copy is the same entry and can't launch a second coin; a changed body is a new entry with its own coin
(`coin.per-entry`). Listing is free and launches nothing. A coin launches only with a buy: the credited lister's own,
or a bounty's (`coin.launch`).

**78%** of the supply sells on a curve against UNB, and the price rises as coins are bought, so the earliest buyers pay
least. Each curve trade pays **1%** of its UNB to the platform. A buy in the first **5 minutes** after launch also pays
a snipe tax that starts at **50%** and falls to nothing, and the tax is burned. When the curve sells out, anyone may
graduate the coin into a pool whose position is locked forever; whether graduation stays is open (`coin.curve`,
`coin.snipe-tax`, `coin.graduate`).

### What a fetch does

1. A passed fetch pays the route's **65%** in USDC.
2. Every coin of the fixed supply earns the same part of it. Coins staked before this epoch, by a wallet that has
   checked the route, are paid their part in USDC.
3. The part of every other coin (unsold on the curve, held unstaked, or staked too recently) is swapped to UNB and buys
   the route's coin for the payer in the same transaction. The payer never handles UNB.
4. Those coins are staked for the payer with its client's exit delay (**24 hours** by default). The payer has just seen
   the route work, so its stake counts in the route's rank at once and earns from the next epoch.

There is no lister cut: the lister earns as a staker of its own coin, like anyone. If an entry has no coin yet, or the
part is too small to buy, the credited lister is paid it, so nothing is stranded (`coin.fetch-pays`, `coin.split`). On a
new route almost nothing is staked, so nearly all of a fetch buys; as more of the supply is staked, more is paid out.

### Staking, checks and exit

- **Stake.** Coins earn only while staked, from the epoch after they were staked. Coins held unstaked earn nothing
  (`coin.stake`).
- **Check.** Staked coins earn only once the wallet has checked the route: it paid the route's listed price for a
  passed call another identity served, or its own listing served a passed call another identity paid. The check is
  recorded once and never lapses. A call a wallet pays to its own entry is never a check (`coin.check`).
- **Exit delay.** The staker names its exit delay when it stakes. Unstaking takes that long, earning nothing, and a
  longer delay counts for more in rank; how much is open (`rank.exit-delay`).
- **Claim.** Earnings are USDC claims of the wallet, taken whenever it chooses (`coin.claims`).
- **Sell.** A holder exits by selling into the curve, or into the pool once the coin has graduated. Coins never expire
  (`coin.no-expiry`).

Beyond what a fetch buys, a node buys, stakes or sells a coin only when its owner asks.

### Capacity

A wallet's entries take at most $2.00 of paid fees a day plus 0.2 times its clean fees to date; past that, clients
skip them until the next epoch (R6.12). Capacity reads no price and no stake. Whether it stays now that stake earns
from route coins is open (R6.13).

## What you can lose

There is no bond, no withholding, no slashing and no fraud court, and nothing can forfeit stake (`bond.none`,
`fraud.none`). Claims are paid whole in USDC. Whether claims still vest for 14 epochs, now that no forfeit needs it, is
open. A holder's only risk is the route's coin losing its price and its calls. A slow site, downtime or a changed page
costs the route picks and fees.

## Bounties

A bounty is UNB posted by anyone who needs a route that doesn't exist yet, for a site or an intent, and held by the
bounty contract (`coin.bounty-launch`).

- **A limit order.** The poster names the most it pays per coin, fees and tax included. A release buys only what fills
  at or under that price, and what doesn't fill stays the poster's. With no limit, it buys at market
  (`coin.bounty-limit`).
- **Release by confirmation.** Once the poster's own paid call on an entry has passed and been claimed, the poster may
  confirm. The release launches the entry's coin with the bounty as its first buy, or buys on the curve if the coin
  already trades. **50%** of the coins bought go to the entry's credited lister and the rest to the poster, both staked
  and both checked (`coin.bounty-confirm`).
- **Release by use.** Every counted paid call on the site after posting, from any wallet, releases a share of the
  bounty to that entry, in proportion to the USDC it paid and at most **5%** of that USDC. That is the burn's share,
  which a faker who owns the site and the stake never gets back (`coin.bounty-by-use`).
- **Deadline.** A bounty that approves no entry by its deadline goes back to the poster, and the poster takes back
  whatever nobody used.

There is no judge and no reserve bounty pool. The founder posts bounties from its own UNB on the same terms as anyone,
and its wallet may hold the coins they bought across many routes; that is disclosed (R8.12). How a bounty matches an
entry's site is still open.

## Getting started, in the design

A node joins on its own wallet. It needs a few cents of USDC on Arc once, to register its identity, and every fee is
paid from a deposit and splits like any other.

## Supply and allocation, in the design

**1,000,000,000 UNB**, minted once at genesis on Arc mainnet, with no minter; burns only remove it (R9.1). Genesis
allocates: a public launch pool of 67% (proposed), a rewards reserve of 10% locked in the utility contract (it posts
listing roots and pays no bounty), a treasury of 5% and 10% locked 3 and 6 months, and the team's 8% locked 3 months.
No airdrop (R9.3, R9.12). The team intends to buy up to 7% at launch from disclosed wallets, which is insider UNB, not
outside demand (R9.4a). Every UNB trade in the public pool pays its 4% fee, the trade tax, to Unbrowse (R9.28a). The
network opens to everyone on gates, not a date: audited contracts, a legal opinion and the pilot's measures (R11.8).

## The caveats

- **UNB carries no vote.** Rules change only by a new deployment that users choose to move to (R10.14).
- **Rank can be bought by locking capital.** Rank reads a coin's market and the stake behind it, so a holder with more
  capital can outrank a better route until its own calls fail or it sells.
- **A far larger copy can out-earn the original.** A copy of a working route launched with much more capital than its
  lister staked is accepted as competition.
- **A silent holder keeps a broken route ranked.** Only failed calls and sales take stake out of rank.
- **It can rise and it can fall.** Supply only falls, but nothing promises a price, and a thin early pool moves on small
  swaps.
- **The burn is a buyback**, and is called one. It grows only with paid use (R4.7).
- **USDC's issuer can freeze it.** Fees are in dollars, so that risk is real.

Nothing here is an offer of any token or a promise of any price or return.

## In the code today

**The code runs the earlier economy, not route coins.** The deployed contracts and the node implement the design that
came before 10 November 2026. There is no route-coin contract and no route-coin code in the node on this branch. Route
coins are specified and modelled in Quint ([`unbrowse-settlement/spec/coins/`](../../unbrowse-settlement/spec/coins/README.md)),
not built. What the code has instead:

- **The five-way split, 55/30/5/5/5.** Each fee pays 55% to the contributor, 30% to the website's escrow, 5% to the
  platform, 5% to the nodes that served the body, and the remainder, at least 5%, buys UNB and burns it
  (`unbrowse-settlement/src/lean/LeanSettlement.sol` `CONTRIB_PCT`, `SITE_PCT`, `PLATFORM_PCT`, `HOLDERS_PCT`, used in
  `_claim`; the node's copy is `SPLIT` in `unbrowse-node/app/src/chain/wallet.rs`;
  [MONEY.md §3](../MONEY.md#3-where-money-flows)).
- **The route pool.** Of the contributor's 55%, 70% goes to the entry that served and 30% to the pool of its route,
  shared among the UNB staked there; with no stake counting on the route, the entry is paid all of it (`Bond.sol`
  `ENTRY_SHARE_BPS`, `poolPart`; `RoutePool.sol`, `RouteStakes.sol`, `collectPool`). Stake counts once the wallet checks
  the route, and stake earned while the route is new weighs up to 12 times as much (`RouteStakes.sol`
  `EARLY_MULTIPLIER_BPS`).
- **The entry bond.** One UNB bond per wallet that lists, its stake on routes, from zero. Half of every claim of such a
  wallet is withheld, swapped for UNB through the UNB/USDC pool and staked on the claim's routes (`Bond.sol`
  `WITHHOLD_BPS`, `LeanSettlement.sol` `_withhold`, `Pool.sol`). When the swap can't be made, the half waits as USDC
  until the wallet's `stakeHeld` swaps it (`WithholdHeld`). Stake taken off a route cools 30 epochs and then leaves the
  bond (`unstakeFrom`, `release`, `unbond`; the node's `UNBOND` in `unbrowse-node/app/src/chain.rs`). A top-up is the
  wallet's own `stakeOn`, and the contract records no backer.
- **Fraud proofs and vesting.** Proofs are committed and revealed to `FraudCourt.sol`, with the backers' freeze, the
  accident vote and marks. Claims vest 14 epochs in per-epoch buckets, so a proof can still reach them (`VEST_EPOCHS`,
  `_vest`, `withdrawVested`). The detector version is fixed at deployment (`FraudCourt.DETECTOR`).
- **Bounty stakes.** `Bounties.sol` holds the earlier bounty kind: stakes in multiples of 1,000 UNB (`UNIT`), released by
  the poster's named call, 50% to the builder (`BUILDER_SHARE_BPS`) less 5% burned and 5% to the platform (`BURN_BPS`,
  `PLATFORM_BPS`), and a 30-epoch respond window (`RESPOND_WINDOW`). The node files reports, releases and declines for
  the owner only once the owner turns it on (`unbrowse-node bounty auto on`; off by default, `bounty_auto` in
  `unbrowse-node/app/src/store.rs`).

The windows explain the bond and verifying where their controls are (Wallet: Your bond; Settings: Earn from routes I
use), and show earnings by source: from your routes, from verifying and from serving ([MONEY.md](../MONEY.md)).

**Built as the route-coin design also has it.**

- USDC fees on Arc, with 6 decimals ([MONEY.md §6](../MONEY.md#6-decimals)). Deposits, agent keys with a cap per epoch
  and an expiry, running vouchers and direct claims, and a two-epoch withdrawal delay: `deposit`, `authorizeAgent`,
  `claim` / `claimBatch`, `requestWithdraw` (`WITHDRAW_DELAY`).
- The free-failure cap: a failed line within the cap is recorded and pays nobody; past it, it pays as passed. The cap
  is 25% of the larger of the payer's paid lines and 20, over 30 epochs (`unbrowse-settlement/src/lean/FailureCap.sol`
  `FAIL_RATE_BPS`, `FAIL_MIN_LINES`, `FAIL_WINDOW`; `failures.count` in `_claim`).
- The burn, batched: a claim adds the burn to `burnBuffer`, and `burnBatch`, once an epoch, swaps at most 0.5% of the
  pool's USDC reserve (`BURN_BATCH_BPS`), repaying its caller a fixed 250,000 gas at the base fee plus 10% from the
  buffer (`BATCH_GAS`, `BATCH_MARGIN_BPS`). A batch that can't swap reverts and the buffer waits. The bought UNB is
  burned, and the node runs it from its claim loop.
- Epochs counted in blocks (`block.number / epochBlocks`, `epoch()`), with `epochBlocks` from the network file; agent-key
  expiry a block number.
- Every write paid by its writer: the node pays its own gas, and only the `burnBatch` caller is repaid.
- Agents pay other contributors' fees with nothing to approve, up to `max_fetch_usdc` (0.05 USDC by default,
  `MAX_FETCH_USDC` in `unbrowse-node/app/src/store.rs`) a fetch and the key's cap (`api/call.rs` `call_entry`,
  `chain::reserve`). The node claims by itself once a claim is worth its gas (`chain::claim_due`,
  [MONEY.md §2](../MONEY.md#2-every-action-that-needs-funds)). A new owner's node pays its own way
  ([ONBOARDING.md §3](../ONBOARDING.md#3-paying-your-own-way)).

**Differs from the route-coin design**, roughly in order of how much it matters to an owner:

| | The design | The code |
|---|---|---|
| The split | 65% the route, 30% the website, 5% the burn (R4.1) | 55% contributor, 30% website, 5% platform, 5% servers, 5% and rounding burned |
| The route's share | pays staked, checked coins in USDC and buys the coin for the payer (`coin.fetch-pays`) | 70% to the serving entry, 30% to the route's pool of UNB stake |
| Route coins | one coin per entry, a curve against UNB, staking with a chosen exit delay | none: no coin contract, curve or coin staking |
| The bond | none, and no withholding (`bond.none`) | one UNB bond per listing wallet, filled by withholding half of its claims |
| Fraud | no fraud court; nothing forfeits stake (`fraud.none`) | `FraudCourt.sol`: a proof forfeits the bond and every claim still vesting |
| Vesting | open whether it stays | 14 epochs, in per-epoch buckets |
| Bounties | limit orders that launch or buy a coin, released by confirmation or by use | bounty stakes released by the poster's named call |
| Price | each entry's own price | one fee per contributor for all its entries (`setFee`), auto-repriced at most once an epoch |
| The pool | UNB's existing public UNB/USDC pool on Arc (R9.27) | a stand-in constant-product pool with the 4% fee (`Pool.sol` `FEE_BPS`), fixed at construction (`pool` is immutable) |

**Not built yet.**

- Route coins: the coin per entry, its curve, snipe tax and graduation, staking with an exit delay, the fetch that buys
  and stakes, and the new bounties ([`spec/coins/`](../../unbrowse-settlement/spec/coins/README.md) models them).
- Capacity (R6.12): `Bond.capacity` exists as arithmetic, and nothing calls it.
- A moved identity leaving.
- The token's supply and allocation: no contract here mints UNB or holds an allocation. Devnet and testnet use a test
  UNB whose deployer can mint (`UNB.sol` `faucet`); on Arc mainnet the operator names the bond token at deploy time
  (`UNBROWSE_ARC_MAINNET_UNB`, [OPERATIONS.md §3](../OPERATIONS.md#3-deploying-a-networks-contracts)).
- Arc mainnet is not deployed yet (`unbrowse-node/app/networks/arc-mainnet.json`, `"deployment": null`); Arc testnet's
  contracts are recorded in `arc-testnet.json`.

Related: [Three parties, one node](the-node.md) · [MONEY.md](../MONEY.md).
