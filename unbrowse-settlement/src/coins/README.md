# Route-coin contracts

The route-coin design of 10 November 2026 (`protocol/spec/06-route-coins.md`, `04-fees.md`, `05-ranking.md`,
`08-bounties.md`, `protocol/params.toml [route_coin]`), built against the Quint model `spec/coins/coins.qnt` (module
`coins_current`). This is the contract reference: what each contract holds, every function and who may call it, the
events, how a coin lives from launch, what a claim calls, how the contracts are deployed and wired, and what each spec
rule and each finding is covered by. How Settlement makes those calls is in the package's
[README.md](../../README.md), section 3.

Every contract has no owner, admin, pause, upgrade, oracle or `tx.origin`; every number is a constructor immutable;
every payout is pulled; every external entry point that moves tokens is behind `ReentrancyGuardTransient`.

| File | What it is |
|---|---|
| `ICoins.sol` | The interfaces the rest of the system calls: `IRouteCoins`, `ICoinStakes`, `ICoinFetch`, `ICoinBounties`, and `ICoinSettlement` (the `LeanSettlement` views the coins read). Each function names the spec rule it implements. |
| `IUnbPoolMean.sol` | What the bounties ask of UNB's pool beyond `IUnbPool`: its mean price (`meanQuoteUnbOut`). |
| `CoinMath.sol` | The curve's arithmetic: Clank's quotes (`lib/clank`, MIT, its six functions byte for byte) fed the deployment's numbers. |
| `CoinMarks.sol` | The price a coin had at the end of the block two before this one (the fetch's settled price). |
| `RouteCoin.sol` | One entry's coin: OpenZeppelin 5.7 `ERC20`, cloned per entry. |
| `RouteCoins.sol` | The factory and every coin's curve, its permanent market. |
| `CoinStakes.sol` | Staked coins in lots, checks, and what stake earns. |
| `CoinFetch.sol` | What a claimed line's route share does: pays earlier stake, then buys the coin for the payer. |
| `CoinBounties.sol` | Bounties as limit orders, released by the poster's confirmation or by use. |

An entry's id is `keccak256("unbrowse/content/", contentId)`, as `Listings.entryIdOf` makes it, so each coin is keyed by
its entry's content identifier (`coin.per-entry`). Amounts: USDC in its 6-decimal ERC-20 units (`arc.usdc`); UNB and
coins in 18-decimal base units. Prices are UNB per coin scaled by 1e18 everywhere. Epochs are Settlement's, counted in
blocks (R1.28); the snipe window, exit delays and price windows are in seconds.

## Deployment

The coin contracts are deployed in one run with the rest of the set, from one key with nothing sent between the six
creations (`script/DeployLean.s.sol` on a devnet, `unbrowse-node chain deploy` on a network; the coin part is the
`script/DeployCoins.s.sol` module, [`script/README-coins.md`](../../script/README-coins.md)):

| Nonce | Contract | Names | Checks at construction |
|---|---|---|---|
| n | `Domains` | Settlement (n+5) | settlement not zero, epoch not zero |
| n+1 | `RouteCoins` | `BOUNTIES` = n+4, `SETTLEMENT` = n+5, `FEE_RECIPIENT`, `UNB`; makes the `RouteCoin` implementation | every number in its bounds (below) |
| n+2 | `CoinStakes` | `FETCH` = n+3, Settlement; reads `BOUNTIES` and `SUPPLY` from `RouteCoins` | `RouteCoins.SETTLEMENT()` is its Settlement; `FETCH` is neither `RouteCoins` nor `BOUNTIES`; USDC has code; `DEFAULT_DELAY` in (0, 2^32 − 1] |
| n+3 | `CoinFetch` | Settlement, `RouteCoins`, `CoinStakes`, the UNB pool, USDC | `CoinStakes.FETCH()` is itself; `CoinStakes.COINS()`, `USDC()`, `SETTLEMENT()` and `RouteCoins.SETTLEMENT()` agree; the pool trades this USDC against this UNB |
| n+4 | `CoinBounties` | `RouteCoins`, `CoinStakes`, Settlement, the UNB pool | `RouteCoins.BOUNTIES()` and `CoinStakes.BOUNTIES()` are itself; `CoinStakes.COINS()` and `RouteCoins.SETTLEMENT()` agree; the pool's UNB is `RouteCoins`'; the UNB pool answers `meanQuoteUnbOut` |
| n+5 | `LeanSettlement` | `Domains` and the four coin contracts; makes `Listings` | each of them names it back, and they name one another (`NotWired`) |

A transaction sent between the six moves every later address and fails the next check; the script checks the key's
nonce before each creation, so it fails before sending.

### Numbers

| Contract | Immutable | Parameter | Value | Accepted |
|---|---|---|---|---|
| `RouteCoins` | `SUPPLY` | `route_coin.supply` | 1e9 coins, all on the curve | (0, 2^128) |
| | none | `route_coin.curve_share` | not read: 100% (no holdback, no virtual coins) | |
| | `VIRTUAL_UNB` | `route_coin.virtual_unb` | 30M UNB | (0, 2^128) |
| | `TRADE_FEE_BPS` | `route_coin.trade_fee` 0.01 | 100 | [1, 1000] |
| | `SNIPE_START_BPS` | `route_coin.snipe_start` 0.5 | 5000 | [0, 9000], fee + tax < 10,000 |
| | `SNIPE_WINDOW` | `route_coin.snipe_window` | 300 s | ≤ 1 day; zero exactly when the tax is |
| `CoinStakes` | `DEFAULT_DELAY` | `route_coin.unstake_delay` | 86,400 s | (0, 2^32) |
| | `MAX_LOTS` (constant) | none (gas bound) | 8 | |
| | `MAX_DELAY` (constant) | none (type bound) | 2^32 − 1 s | |
| `CoinFetch` | `WINDOW` | **new** | 900 s | [snipe window, 1 day] |
| | `MAX_DRIFT_BPS` | **new** | 100 | [1, 1000] |
| | `FETCH_GAS` | **new** (measure on `V4UnbPool`) | 1,500,000 | [300,000, 10,000,000] |
| `CoinBounties` | `LISTER_SHARE_BPS` | `route_coin.bounty_lister_share` 0.5 | 5000 | [0, 10,000] |
| | `USE_CAP_BPS` | `route_coin.bounty_use_cap` 0.05 | 500 | (0, 10,000] |

`WINDOW`, `MAX_DRIFT_BPS` and `FETCH_GAS` are numbers `params.toml` does not have; the owner sets them.
`route_coin.curve_share` (0.78) is not read: the whole supply is on the curve.

## `RouteCoin`

One entry's coin: OpenZeppelin's `ERC20` unchanged, deployed by `RouteCoins` as a clone at
`CREATE2(RouteCoins, salt = entryId)` with the entry id as its only immutable argument. It holds nothing.

| Function | Who | What |
|---|---|---|
| `transfer`, `approve`, `transferFrom`, `balanceOf`, `allowance`, `totalSupply`, `decimals` (18) | anyone | ERC-20, with no fee, transfer callback, pause or blacklist |
| `initialize(uint256 supply)` | `FACTORY` (its `RouteCoins`), once | mints the whole fixed supply to the factory, the curve |
| `entryId()`, `name()` ("Unbrowse route 1A2B3C4D"), `symbol()` ("UR1A2B3C4D"), `FACTORY()` | anyone | read from the clone's argument |

Events: `Transfer`, `Approval`. There is no mint after `initialize`, no burn, and no owner (`build.oz-erc20`).

## `RouteCoins`

**Holds:** each curve's real UNB (every buy's net less every sale's gross) and its coins, and the trade fees accrued to
`FEE_RECIPIENT`. Reserves are counted, never read from balances: tokens sent unasked are nobody's and change nothing.

**A coin's states:** `None` → `Trading`, for good. There is no expiry, no refund state and no other market: the curve
is the coin's permanent market (`coin.no-expiry`).

**The curve.** The whole supply is on the curve at launch; there is no held-back supply and no virtual coin reserve, so
the price is `(unb + VIRTUAL_UNB) / coins` and a buy of `net` UNB gets `⌊net · coins / (unb + VIRTUAL_UNB + net)⌋`
coins, always fewer than the curve holds. **The top of the curve:** no buy, of any size, takes the last coin; the price
rises without bound towards it, every buy takes all the UNB it offers, and there is never a rest to refund
(`test_the_curve_never_runs_out_a_buy_of_any_size_leaves_coins_on_it`, the model's `quoteBuy` with no holdback).

| Function | Who | What |
|---|---|---|
| `launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint256 deadline, address to) → (coin, coinsOut)` | the live entry's credited contributor only (a bounty never launches a coin) | `coin.launch`: deploys the coin at `predict(entryId)`, mints the supply to the curve, and makes the first buy for `to`, free of the snipe tax. A launch that buys nothing reverts: no coin without a buy. |
| `buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to) → coinsOut` | anyone, with its own UNB | a curve buy of all of `unbIn`, paying the 1% fee (to `FEE_RECIPIENT`) and within the snipe window the snipe tax (burned) |
| `sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to) → unbOut` | anyone, with its own coins | a curve sale after the fee, never more than the curve's real UNB |
| `withdrawFees() → amount` | anyone, for itself | pays the caller the trade fees accrued to it (pull) |
| `predict(entryId)`, `coinOf(entryId)`, `entryOf(coin)`, `stateOf(coin)`, `curveOf(coin)`, `launches()`, `launchNumberOf(coin)` | anyone | where a coin is or will be; its entry, state, launch time and real reserves; how many coins have launched, and a coin's place among them (what a bounty's settle is judged against) |
| `quoteBuy(coin, unbIn)`, `quoteUnbForCoins(coin, coinsOut)`, `quoteSell(coin, coinsIn)` | anyone | what a trade would do now; `quoteUnbForCoins` is the least UNB that buys at least `coinsOut` (`type(uint256).max` for the curve's last coin or more). Amounts above 2^128 quote zero. |
| `snipeTaxBps(coin)`, `priceOf(coin)`, `observe(coin)`, `lastTradeAt(coin)`, `settledPriceOf(coin)`, `feesOf(recipient)` | anyone | the tax now; the price; `rank.score`'s time-weighted price record: ∫ price dt in seconds since launch, each price weighed from the first trade at a later timestamp; when the record last moved; the price at the end of the block two before this one, which no trade in this block or the last can move (`CoinMarks`, the fetch's settled price); fees accrued |

Immutables: `UNB`, `SETTLEMENT`, `BOUNTIES`, `FEE_RECIPIENT`, `IMPLEMENTATION`, `SUPPLY`, `VIRTUAL_UNB`,
`TRADE_FEE_BPS`, `SNIPE_START_BPS`, `SNIPE_WINDOW`; constants `MAX_AMOUNT` (2^128 − 1), `MAX_TRADE_FEE_BPS` (1,000),
`MAX_SNIPE_START_BPS` (9,000) and `MAX_SNIPE_WINDOW` (one day).

Events: `Launched(entryId, coin, launcher)`, `Bought(coin, buyer, to, unbIn, coinsOut, fee, tax, unbReserve,
coinReserve)`, `Sold(coin, seller, to, coinsIn, unbOut, fee, unbReserve, coinReserve)`, `FeesWithdrawn(recipient,
amount)`.

Rounding (`CoinMath`, Clank's rule and the model's): coins out, a buy's net and a sale's gross round down; the fee and
the UNB a buy needs round up; the snipe rate is whole basis points, rounded down; the tax is the cut left after the fee.

## `CoinStakes`

**Holds:** staked and unstaking coins; USDC paid to holders (owed plus rounding dust). Stake earns USDC from the
fetches and nothing else.

A wallet's stake in a coin is kept in lots, one per exit delay it chose, at most `MAX_LOTS`. Coins staked in an epoch
are `pending` and earn from the next (`coin.stake`). Each lot unlocks after its own delay. Coins the fetch or a bounty
stakes for a wallet go into the lot of the wallet's own fetch delay (`DEFAULT_DELAY` until it sets one), so they never
lengthen or re-lock a lot the holder chose. Earnings accrue through one running sum per coin, which holders pull. Per coin there is one earning count and one pending bucket, per wallet one pending bucket; every touch
rolls what came due and records the running sums at the epoch's start, so nothing loops over holders. The clock never
runs back here, whatever epoch Settlement reports.

| Function | Who | What |
|---|---|---|
| `stake(address coin, uint256 amount, uint64 delay)` | anyone, its own coins | stakes into its lot of exit `delay` |
| `stakeFor(address coin, address wallet, uint256 amount) → staked` | `FETCH`, `BOUNTIES` | stakes coins the caller holds for `wallet`, in its fetch-delay lot; with 8 other lots already, sends them to `wallet` unstaked and returns false |
| `setFetchDelay(uint64 delay)` | anyone, for itself | the delay a fetch's or grant's stake for it uses (`coin.fetch-stakes`) |
| `requestUnstake(address coin, uint64 delay, uint256 amount)` | anyone, its own lot | newest coins first; they stop earning at once; that lot's clock restarts at `delay` |
| `withdraw(address coin, uint64 delay) → amount` | anyone, its own lot | returns what it asked back, once ready |
| `noteLine(bytes32 entryId, address payer, address server, uint64 epoch, bool passed, bool counting)` | `SETTLEMENT` | `coin.check`: a counting passed line served by another party (`controllerOf`) checks the payer, and the server when it is the entry's credited contributor; once, never lapsing |
| `payHolders(address coin, uint256 routeShare) → toHolders` | anyone, its own USDC | `coin.fetch-pays`: takes `⌊routeShare · e / SUPPLY⌋` (`e` the staked, checked coins earning now) and adds it to the coin's sum |
| `claim(address coin) → usdc` | anyone, for itself | `coin.claims`: pays the USDC its stake earned |
| `lotsOf`, `checked`, `totalStaked`, `earningOf`, `owedOf` (USDC), `fetchDelayOf` | anyone | what a client ranks with |

Immutables: `COINS`, `USDC`, `SETTLEMENT`, `FETCH`, `BOUNTIES`, `SUPPLY`, `DEFAULT_DELAY`; constants `MAX_LOTS` (8)
and `MAX_DELAY` (2^32 − 1 s). Events: `Staked`, `UnstakeRequested`, `Withdrawn`, `FetchDelaySet`, `Checked`,
`HoldersPaid`, `Claimed(coin, wallet, usdc)`.

Settlement counts no line its contributor's own party paid (`controllerOf`, R6.38), so `noteLine` gets such a line with
`counting` false: it checks nobody. With the server rule above, no wallet is ever
checked by a line of its own party.

**Solvency.** A payout raises the sum by `⌊paid · 1e36 / e⌋`, so what all holders can ever claim is at most what was
paid in; the rest, under a unit per holder per payout, stays as dust.

## `CoinFetch`

**Holds:** USDC parked per (coin, payer) and owed per contributor, exactly `accounted`. Never UNB or coins at rest.

| Function | Who | What |
|---|---|---|
| `onLine(bytes32 entryId, address payer, uint256 usdc)` | `SETTLEMENT`, after sending `usdc` | `coin.fetch-pays`: pays earlier stake (`payHolders`); then, as one call to itself with `FETCH_GAS`, swaps the rest to UNB at no less than `IUnbPool.steadyQuoteUnbOut`, buys the coin on its curve at no fewer coins than its quote in the same call, and stakes them for `payer`. A pool that reverts, quotes nothing steady, pays short or burns its gas, or a price more than `MAX_DRIFT_BPS` away from its time-weighted mean or its settled price parks the USDC for (coin, payer). An entry with no coin, or a part too small to buy anything, is owed to the credited contributor (`coin.split`). Reverts only `LowGas` (fewer than `FETCH_GAS + FETCH_GAS/32 + PARK_GAS` left: the claim can't give the buy its whole allowance and keep enough to park) or `NotFunded`. |
| `completeBuy(address coin, address payer) → coins` | the payer, or anyone at a price no higher than the settled one | finishes a parked buy, ending staked for `payer`; the caller gets nothing; reverts if it still can't buy |
| `poke(address coin)` | anyone | marks the coin's price cumulative for the drift bound |
| `withdraw() → usdc` | a contributor, for itself | takes what `coin.split`'s fallback owes it |
| `buyFor(address coin, address payer, uint256 usdcIn)` | this contract only | the swap, buy and stake as one unit |
| `parked`, `owedOf`, `accounted`, `referenceOf(coin)` | anyone | `referenceOf` is the mean over at least `WINDOW` and the price now |

Immutables `SETTLEMENT`, `COINS`, `STAKES`, `POOL`, `USDC`, `UNB`, `FETCH_GAS`, `MAX_DRIFT_BPS`, `WINDOW`; constants
`MIN_FETCH_GAS` (300,000), `MAX_FETCH_GAS` (10,000,000), `MAX_DRIFT_LIMIT_BPS` (1,000), `MAX_WINDOW` (one day), and
the private `PARK_GAS` (30,000).

**The sandwich bound** (brief Part 3 item 4, audit round 2 H-2). A fetch buys only at a price within `MAX_DRIFT_BPS`, up
or down, of both the coin's time-weighted mean over at least `WINDOW` and its settled price, the price at the end of
the block two before this one (`IRouteCoins.settledPriceOf`), which no trade in this block or the last can move. So a
push inside one transaction, one block or two takes the price no further than the drift from where it stood before
them, and a fast move either way waits until the mean has caught up. A third party completes a parked buy only at a
price no higher than the settled one, so it can't complete right after its own push; the payer completes within the
drift. What a sandwicher can still take is a push held across two blocks in the open, or one ahead of the payer's own
transaction: at most the drift of the buy (`FetchDropSandwich.t.sol`: Alice 97 bps short on a 15,000 USDC buy). The mean
is the coin's own price record (`IRouteCoins.observe`): when it hasn't moved for a window its mean is the price; otherwise
the fetch reads the newest of two marks at least a window old. A coin younger than a window has no mean and its fetches
park, so a fetch never pays the snipe tax. Events: `LinePaid`, `BuyParked`, `BuyCompleted`, `ContributorOwed`,
`ContributorPaid`.

## `CoinBounties`

**Holds:** every bounty's unspent UNB (`amount`) and what posters may take back (`refundable`), exactly.

| Function | Who | What |
|---|---|---|
| `post(bytes32 site, uint256 amount, uint256 limitPrice, uint64 deadline) → id` | anyone, its own UNB | `coin.bounty-launch`, `coin.bounty-limit`: a limit per coin (fees and tax included; zero for market) |
| `confirm(uint256 id, bytes32 entryId, uint256 deadline, uint256 maxCost)` | the poster, before the bounty's deadline | `coin.bounty-confirm`: once its own counting line on the live entry was claimed after the post (ordered within the second), buys at once (`coin.bounty-no-slicing`) on the curve of the entry's coin the most coins whose average is within the limit. It never launches a coin: an entry with no coin yet reverts `NoCoin`, moves nothing and leaves the bounty open. Inside the coin's snipe window it reverts `Unsteady` the same way, so a launch sent just ahead of a confirmation can't burn the bounty as snipe tax. `LISTER_SHARE_BPS` of the coins to the contributor, the rest to the poster, both through `stakeFor`. A confirmation that would buy nothing reverts and leaves the bounty open, and so does one whose average price per coin, fees and tax included, is above `maxCost` (`CostAboveMax`): the most the poster sends it to pay, so a price pushed ahead of it in its block can't fill it (red L-2). The node sends the curve's quote with its trade slippage, read when the owner allowed the confirmation and never raised for a retry, so a push made a block or more before its pass can't fill it either (red L-4); with no cap kept from the owner's yes, because the coin wasn't trading then, the node doesn't confirm on its own. |
| `onCountingLine(bytes32 entryId, address payer, uint256 usdc)` | `SETTLEMENT` | `coin.bounty-by-use`: counts the line's USDC per (site, entry) and per site while a bounty for the site is open, unless the payer is the contributor's own party (one function, `_countsForUse`) |
| `settle(uint256 id)` | anyone, after the deadline | fixes the release by use: at most `USE_CAP_BPS` of the USDC the site's counting lines paid while it was open, in UNB at the lower of the pool's steady quote and its mean (`IUnbPoolMean`), never more than the bounty; the rest becomes the poster's. A pool pushed against UNB buyers, or with no mean yet, defers it (`Unsteady`) Each pool quote gets `QUOTE_GAS` or the call reverts `LowGas`; a pool that can't answer one leaves the cap valued at its mean |
| `releaseByUse(uint256 id, bytes32 entryId) → coins` | anyone, after `settle`, at any later time | the entry's share, in proportion to the USDC its lines paid on the bounty's site (shares add up exactly to the reserve). It buys only at a steady price (`CoinFetch.steadyPrice`: within the drift of the coin's mean over the window and of its settled price), else `Unsteady`, to be sent again later; a coin with no mean yet waits, so no release runs in a snipe window. What the limit doesn't fill stays the entry's (`shareLeftOf`) for a later call, and a call that fills nothing reverts `NothingFills`. A share is the poster's only when its entry left the site, lost its contributor (audit round 3) or had no coin when the bounty was settled, even if its coin launched since (`coinAtSettle`, by `RouteCoins.launchNumberOf` against the launches counted at settle, so a launch in the settle's own block counts as it was ordered): a release never launches one. A lister has to launch by the bounty's deadline to get the share. |
| `refund(uint256 id) → amount` | the poster | takes back what is its own (settling first if due); never a share use earned |
| `bountyOf`, `refundableOf`, `bountyCount`, `useOf`, `openUntil`, `lastCounted`, `releasedFor`, `coinAtSettle` | anyone | |

Use is counted in OpenZeppelin `Checkpoints`, keyed by a line's place in time: its second, then how many bounties were
posted earlier in that second, so a line claimed before a post in the same second is before it. A line costs the same
however many bounties its site has, for however long. Events: `Posted`, `Released(id, entryId, byUse, unbSpent, coins)`,
`Settled`, `Refunded`. Immutables `COINS`, `STAKES`, `SETTLEMENT`, `POOL`, `UNB`, `LISTER_SHARE_BPS`, `USE_CAP_BPS`.

**The 5% use cap.** `USE_CAP_BPS` is 500: a release by use is at most 5% of the USDC the site's counting lines paid,
the burn's part of each line, the one part a self-dealing payer can't get back.

## Payments by signature (`arc.permit2`)

`RouteCoins.buyWithPermit` and `launchWithPermit`, `CoinStakes.stakeWithPermit`, `CoinBounties.postWithPermit` and
`LeanSettlement.depositWithPermit` take a payment through the chain's Permit2 instead of an allowance
(`permitWitnessTransferFrom`, `../lean/Permit2Pull.sol`). `RouteCoins` names the Permit2 at deployment (`Config.permit2`;
on Arc it must be Arc's canonical one, `0x000000000022D473030F116dDEE9F6B43aC78BA3`, which `DeployCoins.validate` and the
node's `conform` both hold to), and the other three read it there; zero refuses every payment by signature. The payer
signs the token and exact amount, this contract as spender, a nonce, a deadline and a witness naming what it pays for,
which the contract computes from its own call; the coins, stake, bounty or deposit are always the signer's, and the
tokens always come to the contract, which checks exactly the signed amount arrived before it credits anything (audit
K2-1).

Two things a client holds to (audit K2-4, K2-5):

- **One nonce space per owner.** All five entry points, and every other Permit2 spender the wallet signs for, share
  Permit2's nonce bitmap for that owner. A nonce spent by one is spent for all, so a client allocates nonces
  wallet-wide.
- **Whoever holds the signature chooses when it runs**, up to its deadline. Everything else is signed, but a buy runs
  at the price that stands then (bounded by `minCoins`), a stake earns from the epoch after it lands, and a late
  `postWithPermit` posts the bounty later, shortening its window. Clients sign short deadlines.

## What a claim calls

Settlement calls the coin contracts only after every line of a claim call has settled its own books (spent, debited,
site paid or escrowed, burn buffered), and in this order:

1. For each (entry, payer) of the call, with the summed price of its counting lines (R4.33: passed, at least the
   contributor's fee, paid by a payer not of the contributor's party):
   `ICoinBounties.onCountingLine(bytes32 entryId, address payer, uint256 usdc)`, with `COUNT_GAS` (300,000).
2. For the same (entry, payer), with its summed route share (65% of every passed line; a failed line pays
   nothing): a self-call that transfers the USDC to `CoinFetch` and calls
   `ICoinFetch.onLine(bytes32 entryId, address payer, uint256 usdc)`, with `FETCH_GAS + FETCH_GAS/16 + 500,000`
   (2,093,750 at the deployed `FETCH_GAS`).
3. For every line, failed ones included: `ICoinStakes.noteLine(bytes32 entryId, address payer, address server,
   uint64 epoch, bool passed, bool counting)`, with `NOTE_GAS` (1,400,000, twice the dearest note measured: audit round 3 L-1) and the voucher's epoch; the server is the
   line's first holder, or the payer when it names none.

Each call gets its whole allowance or the claim reverts `LowGas`; a call that fails within it is caught (`LegFailed`),
and a route share whose call failed waits in Settlement for anyone to send on (`sendHeld`). `noteLine` comes after
`onLine`, as the model's `payLines` checks after it pays: a line's own check never makes its payer or lister earn from
that line. The coins read `entry`, `controllerOf` and `epoch` back from Settlement (`ICoinSettlement`).

## The model's numbers

Deployed at the model's own numbers (supply 1,000,000, virtual UNB 3,000, a no-fee UNB pool of 100,000 against
100,000, lines of 100), one base unit is one model unit (a model coin unit is 1,000 coins, a UNB unit 10,000 UNB) and
a model minute is 60 seconds. These match `coins_current` exactly, each expected value naming its Quint expression:

- `RouteCoinsModel.t.sol`: launches of 30, 300 and 3,000, a buy of 3,000 and its sale, the snipe tax by minute, a snipe
  buy, a dust buy, the top of the curve; at the spec's scale, within 0.001%.
- `StackModel.t.sol`: `nBase`, `pays_report` (holders paid 58/10, then 116/21/83; dust 1, then 2), `use_report`,
  `wash_pays_report`, `limit_report` (2,337 / −14 / 3,000 filled), `lock_report` (the exit grief now fails),
  `settle_pump_report` (the model's pump of 8,000, costing 161).

## Audit round 1 (`AUDIT-curve-round1.md`)

| Finding | Fix | Tests |
|---|---|---|
| Medium: a permanently reverting graduation strands the curve | gone with graduation: the curve never sells out | `test_the_curve_never_runs_out_a_buy_of_any_size_leaves_coins_on_it`, `invariant_the_curve_never_runs_out` |
| Medium: a coin past the curve can't trade through `IRouteCoins` | gone: every coin trades on its curve for good | |
| Low: the constructor accepts numbers that break the economics | every number bounded in every contract; every contract checks the others name it | `test_the_constructor_bounds_every_number`, `test_the_stakes_constructor_bounds_and_wiring`, `test_the_fetch_constructor_bounds_and_wiring`, `test_the_bounty_constructor_bounds_and_wiring` |

The audit's untested list: `uint256.max` and near-overflow inputs (`test_the_largest_amounts_are_quoted_or_refused_cleanly`,
`test_near_overflow_reserves_trade_without_overflowing`, `test_the_largest_amounts_are_refused_cleanly_everywhere`);
one-wei cases (`test_one_wei_everywhere_is_refused_or_harmless`, twice); the tax window's edge seconds
(`test_the_snipe_tax_at_the_windows_edge_seconds`: 4983, 2500, 16 and 0 bps at 1, 150, 299 and 300 s); same-timestamp
orders (`test_launch_then_a_large_buy_at_one_timestamp_pays_the_tax_and_weighs_nothing`,
`test_a_large_launch_buy_is_untaxed`, `test_a_large_buy_and_its_sale_at_one_timestamp_weigh_nothing`);
hostile fee recipients (`test_a_refusing_fee_recipient_blocks_no_trade`,
`test_a_fee_recipient_reentering_its_withdrawal_is_refused`); a hostile Settlement
(`test_an_epoch_running_backwards_bricks_nothing_and_pays_nothing_early`, `test_one_controller_for_everyone_checks_nobody`,
`test_a_settlement_that_changes_its_answer_is_followed`).

## Brief Part 3: what covers each item

| # | Item | Covered by |
|---|---|---|
| 1 | Curve rounding | `testFuzz_a_buy_rounds_for_the_curve`, `testFuzz_a_sale_rounds_for_the_curve`, `testFuzz_buy_then_sell_never_profits`, `invariant_every_curve_can_pay_its_holders` (three suites), `invariant_the_curve_product_never_falls`, the model tests |
| 2 | Forcing a coin off its curve | does not apply: a buy of any size leaves coins on the curve (`test_the_curve_never_runs_out_a_buy_of_any_size_leaves_coins_on_it`) |
| 3 | Sniping, bundled buys | `test_snipe_tax_falls_from_half_to_nothing_over_five_minutes_and_is_burned`, `test_the_snipe_tax_at_the_windows_edge_seconds`, `test_every_buy_in_the_window_pays_the_tax_even_bundled`, `test_the_launch_buy_pays_no_snipe_tax`, `testFuzz_the_snipe_tax_falls_evenly`, `test_model_snipe_tax_by_minute` |
| 4 | Sandwiching the fetch | `test_fetch_buy_rejects_cross_block_manipulation`, `test_a_push_inside_the_drift_buys_and_still_costs_the_pusher`, `test_a_sniper_gains_nothing_from_a_young_coins_fetch`, `test_a_young_coin_parks_until_it_has_a_window`, `test_model_same_minute_fetches_park_under_the_drift_bound`, and `FetchDropSandwich.t.sol` (audit round 2 H-2) |
| 5 | Reentrancy | `test_reentry_through_the_token_is_refused_everywhere`, `test_a_pool_that_re_enters_gets_nowhere`, `test_a_fee_recipient_reentering_its_withdrawal_is_refused` |
| 6 | A pool opened early at a wrong price | does not apply: no coin has a pool |
| 7 | Donation griefing | `test_donations_change_nothing`, `test_donations_before_seeding_change_nothing`, the turn-1 invariant handler's donations |
| 8 | Forcing, blocking or failing a coin's move off its curve | does not apply: no coin leaves its curve |
| 9 | LP-lock bypass | does not apply: there is no pool or locked position |
| 10 | Fee-on-transfer tokens | `test_a_fee_on_transfer_unb_is_refused_on_the_first_pull`, `test_CB15_a_post_that_delivers_short_is_refused`, `test_the_coin_is_a_plain_erc20` |
| 11 | Reward-per-share inflation | `testFuzz_a_stake_earns_in_proportion_to_its_size`, `invariant_stakes_hold_what_they_owe_plus_dust`, `test_model_pays_report` |
| 12 | Stake just before a payout | `test_a_stake_earns_from_the_next_epoch_only`, `test_a_check_starts_earning_from_then_and_never_pays_the_past`, `test_an_epoch_running_backwards_bricks_nothing_and_pays_nothing_early`, `test_model_pays_report` |
| 13 | Dust and DoS on lots | `test_stake_refuses_bad_terms`, `test_lots_of_one_delay_are_one_lot`, `test_only_the_fetch_and_bounty_contracts_stake_for_a_wallet`, `test_stake_for_a_wallet_whose_lots_are_full_sends_the_coins_unstaked` |
| 14 | Unstake delay bypass | `test_unstaking_takes_the_newest_coins_and_stops_earning_at_once`, `test_withdraw_returns_coins_after_the_lots_own_delay`, `test_a_grant_never_lengthens_or_relocks_a_holders_lot`, `test_model_lock_report_fails_to_grief`, `invariant_no_exit_is_lengthened_by_anothers_act` (two suites) |
| 15 | CREATE2 squatting | `test_launch_refuses_anyone_else`, `test_a_front_run_launch_reverts_and_the_contributor_still_launches`, `test_a_squatters_clone_lands_elsewhere_and_cannot_mint`, `test_the_coin_lands_where_predicted_and_nowhere_else`, `test_funds_sent_to_the_coin_address_first_do_not_block_its_launch` |
| 16 | Signature replay | does not apply: no contract here takes a signed message |
| 17 | Voucher double-spend | does not apply here: Settlement's `spentLine`; one line is one `onLine` |
| 18 | USDC decimals | `MockUSDC` has 6 decimals in every stack suite; the curve and pool are UNB only |
| 19 | Bounty limit front-running | `test_model_limit_report_*`, `test_a_front_run_above_the_limit_fills_nothing`, `test_a_limit_fills_only_what_its_price_allows`, `testFuzz_a_limited_fill_is_the_most_within_the_limit` |
| 20 | Bounty dust, cancelling, wash release | `test_a_dust_share_fills_nothing`, `test_refund_is_the_posters_pull_of_what_is_its_own`, `test_an_earned_share_waits_for_anyone_while_the_poster_refunds`, `test_lines_from_the_contributors_own_party_release_nothing`, `test_a_one_party_drain_by_use_is_held_to_five_percent`, `test_release_by_use_shares_add_up_to_the_reserve`, `test_a_lines_cost_does_not_grow_with_the_bounties_on_its_site` |
| 21 | Buy-and-burn sandwiching | the snipe tax burns UNB with no swap (`test_snipe_tax_falls_…`, `test_a_unb_without_burn_sends_the_tax_to_the_dead_address`); `burnBatch` is Settlement's and untouched |
| 22 | Self-payment, wash loops | `test_model_wash_pays_report` (loses ≥ 30%), `test_a_lister_paying_its_own_entry_is_an_ordinary_line`, `test_a_one_party_drain_by_use_is_held_to_five_percent` |
| 23 | Cheap griefing of others' funds | `invariant_no_holding_falls_by_anothers_act` (mock and real stacks, with a stranger calling everything), `invariant_nothing_leaves_but_the_strangers_own`, `test_a_report_of_failure_changes_only_the_reporters_flag`, `test_model_false_failures_move_nothing`, `test_no_call_takes_from_a_wallet_but_its_own` |
| 24 | Claim gas around a try | `test_a_claim_without_gas_for_the_buy_reverts_low_gas`, `test_a_line_never_reverts_on_the_pools_state`, `test_gas_window_between_lowgas_and_success` (no window: audit round 2 I-1) |
| 25 | Chain-client findings | does not apply: node code |

## Where this departs from the spec or the model

1. **The snipe tax is burned as UNB**, not "sent to the burn buffer" (`coin.snipe-tax`): the buffer holds USDC. The
   model and the brief burn it.
2. **The trade fee goes to one immutable address by pull** (`_accrueFee`). The spec says "to the platform"; who that is
   is the owner's (brief Q3).
3. **Seconds, not blocks, for the snipe window, exit delays and price windows.** R1.28 counts epochs in blocks; these
   are not epochs.
4. **The price record is on chain**: one running sum per coin, no ring, and the price that held before each of the last
   two blocks that traded (`CoinMarks`), from which `settledPriceOf` reads the price at the end of the block two
   before this one.
5. *Retired:* a bounty never launches a coin (departure 16), and the bounty contract has no launch right
   (`_checkLauncher`).
6. **The fetch's buy has a drift bound the model doesn't** (audit round 2 H-2): within 1%, up or down, of both its
   15-minute mean and its settled price (the end of the block two before this one); a third party completes a parked
   buy only at a price no higher than the settled one. A coin younger than the window parks its fetches, so a fetch
   never pays the snipe tax (the model's fetch does). At the model's numbers two fetches in one minute park the second
   (`test_model_same_minute_fetches_park_under_the_drift_bound`).
7. **A claim that can't give the buy its gas reverts `LowGas`; it does not park.** Parking on the caller's gas would
   make `eth_estimateGas` pick the parking path every time. Gas a pool burns inside the allowance parks.
8. **The lister is checked when it served the line** (`coin.check`'s wording), not on any counted line (the model).
9. **There is no latest-passed flag** (14 Nov 2026, `decide.papers-issues-14nov`, `coin.unstake-on-fail`): a failed
   line pays nobody, so nothing on the chain records a failure. A payer's node asks its own stake on the entry back
   (`requestUnstake`) when its call fails, which the model's `scFailAndUnstake` and `n_users_unstaking_lowers_a_broken_route`
   follow. The model keeps its `latestPassed` standing for its earlier scenarios.
10. **A by-use release counts no line from the contributor's own party** (`controllerOf`). The spec says "from any
    wallet"; this is the self-dealing class the security audits asked to design out. It is one function,
    `CoinBounties._countsForUse`; to follow the spec's letter, make it return true.
11. **A limited bounty fills the most coins within its limit on the curve** (the model takes the largest of the whole,
    a half … a sixteenth).
12. **Release by use converts the 5% at the lower of the UNB pool's steady quote and its mean** (audit round 2 M-1:
    the steady quote alone refused only UNB pushed dear); the model uses spot. A pool pushed against UNB buyers, or
    with no mean yet, defers the settle (`Unsteady`).
13. **Only Settlement writes checks**, so a bounty's grant is checked by the approving call's own line (the poster;
    the lister if it served it), not by the bounty contract. A bounty's "since posting" orders lines and posts within a
    second (audit round 2 L-1), where the model compares minutes.
15. **A release by use buys only at a steady price** (audit round 3 H-1: `ICoinFetch.steadyPrice`), and is tried
    again later when the price isn't. The model has no price window for a release: it buys at the price of the moment.
    Replay: `D_RELEASE_WAITS`. The other half of that fix is no longer a departure: what a release doesn't fill at the
    bounty's limit stays the entry's on both sides (audit round 3 H-2). The model keeps it in the bounty (`kept`) and a
    later `settle` fills it, as a later `releaseByUse` does here; the `limit_not_filled` trace replayed that to its end
    until departure 16, and now stops at its approve.
14. **A line its contributor's own party paid counts for nothing** (Settlement's counting rule, R6.38): it checks nobody,
    moves no flag, adds no bounty use and opens no credit window. The model's `payLines` counts a line whenever its
    server isn't its payer.
16. **A bounty never launches a coin** (PR #549 review item 2: Lewis for `confirm`, Amit on 14 Nov for release by use).
    `confirm` on an entry with no coin reverts `NoCoin` and leaves the bounty open; a release by use gives the share
    of an entry that had no coin when the bounty was settled to the poster, as refundable. A lister has to launch by the bounty's deadline to get the share. So only the contributor takes its coin's untaxed first buy and, until
    it launches, the route share in USDC (`coin.split`). The spec's `coin.bounty-launch` and the model's `approve` and
    `settle` launch it. Replay: `D_NO_COIN`.
17. **A confirmation waits out its coin's snipe window** (Amit, 14 Nov): `confirm` reverts `Unsteady` while the coin's
    snipe tax is above zero, so a launch sent just ahead of a confirmation can't burn the bounty as tax. The model's
    `approve` buys inside the window. Replay: `D_CONFIRM_SNIPE`.

## Open points

- **The UNB pool must answer `IUnbPoolMean.meanQuoteUnbOut`**: `CoinBounties` and the deploy module refuse one that
  can't. Both pools in `src/lean` do: `V4UnbPool` as `usdcIn · meanPrice() / 2^96` and `UnbPool` as
  `usdcIn · meanPrice() / 2^64`, each in its own fixed point. A network that names another pool must give it the same
  view.
- **`OpenZeppelin Checkpoints` uses assembly not marked memory-safe**, which stops via-IR moving variables to memory in
  `CoinBounties`. It compiles, but a change there can trip "stack too deep"; replacing it with an annotated copy would
  remove the risk.
- **One deploy order** (above), used by `DeployLean` and the node's `chain deploy`; any order with correct predictions
  would work, but both use this one.
- **Unreleased by-use shares wait for ever**, releasable by anyone at any time; the poster can't take them back.
- **`coin.claims` says "Merkle root" and `coin.holders-share` "running sum"** (brief Q1); the contracts use the sum.
- **`params.toml` describes `route_coin.unstake_delay` as "unstaking takes this long"**; it is the default fetch delay.

## Tests

`forge test --match-path 'test/coins/*'`.

| Suite | What |
|---|---|
| `RouteCoins.t.sol`, `RouteCoinsFuzz.t.sol`, `RouteCoinsAttacks.t.sol`, `RouteCoinsInvariants.t.sol`, `RouteCoinsModel.t.sol`, `RouteCoinsHardening.t.sol` | the curve |
| `CoinStakes.t.sol`, `CoinFetch.t.sol`, `CoinBounties.t.sol`, `StackModel.t.sol`, `StackInvariants.t.sol`, `StackHardening.t.sol` | staking, the fetch, bounties |
| `RealStackInvariants.t.sol` | every contract real (stakes, fetch, bounties, curve) with a mock Settlement and UNB pool |
| `QuintCoinsTraces.t.sol` | the Quint model's traces replayed step by step (`QuintCoinsReplay.sol`) |
| `audit2/*.t.sol` | audit round 2's findings as regression tests, its mutant killers and its state machine |
| `audit3/*.t.sol` | audit round 3's findings as regression tests: release by use under a push, over a limit and in a snipe window; the dearest `noteLine` against `NOTE_GAS` |

The deploy module's checks are tested with the whole set in `test/lean/DeployLean.t.sol`. Claims through Settlement and
the real coin set are tested in `test/lean/Claims.t.sol`, `ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` and
`SelfPaidUse.t.sol`; the package README's section 12 has every suite's count.

## Audit round 2 (`AUDIT-skills-round2.md`, `AUDIT-stack-round2.md`)

| Finding | Outcome | Regression test |
|---|---|---|
| H-1 release by use reads an entry's use from every site | fixed: use kept per (site, entry); a bounty reads its own site's, so the shares add up to its reserve | `BountyCrossSiteRelease.t.sol` (`test_a_release_never_draws_use_counted_for_another_site`, `test_an_entry_that_moved_in_releases_nothing_it_earned_elsewhere`), `PropertyStateMachine.t.sol: invariant_release_by_use_reads_only_the_bounty_site` |
| H-2 one-sided drift bound around a lagging mean | fixed: within the drift, up or down, of the mean and of the settled price; a third party completes only at a price no higher than the settled one | `FetchDropSandwich.t.sol` (`test_a_push_after_a_drop_never_completes_a_parked_buy`, `test_a_pump_cannot_complete_someone_elses_buy_after_its_push`, `test_a_push_in_blocks_sharing_a_timestamp_is_measured_by_block`, …) |
| M-1 `settle` values the cap at a quote guarded one way | fixed: the lower of the steady quote and the pool's mean (`IUnbPoolMean`) | `BountySettleCheapUnb.t.sol: test_settle_inside_a_cheap_unb_push_reserves_no_more_than_the_mean`, `CoinBounties.t.sol: test_settle_values_the_cap_at_the_lower_of_the_steady_quote_and_the_mean` |
| M-2 waiting pool fees go whole to the first earner | removed with graduation (no pool fees) | |
| M-3 lazily collected pool fees reward a late stake | removed with graduation (no pool fees) | |
| L-1 a line earlier in the posting second passes the gate (also the stack audit's one Low) | fixed: lines and posts ordered within a second | `ParentChecks.t.sol: test_a_line_claimed_before_the_post_in_the_same_second_does_not_confirm`, `test_the_posting_seconds_lines_count_for_use_by_their_order`, `BountySameTimestamp.t.sol`, the replay's `finding_posting_second` now to its end |
| L-2 a release cut short by the curve's end refunds the poster | removed with graduation (the curve never sells out) | |
| L-3 the graduation gas floor below the measured need | removed with graduation | |
| L-4 `DeployCoins.deploy` skips the live gate | fixed: the module has no entry of its own; `deployCoins` is internal and reached only through `DeployLean.runFrom`, which is held to a devnet and validates the inputs first | `DeployLean.t.sol: test_theDeployScriptRunsOnADevnetOnly`, `test_inputs_that_cannot_carry_the_set_are_refused` |
| L-5 a far deadline keeps a site counting | fixed on the cost side: a line costs the same however many bounties are open, for however long; any `uint64` deadline reads its use | `BountyFarDeadline.t.sol` |
| I-1 a 416-gas window reverts out of gas instead of parking | fixed: the claim keeps `PARK_GAS` beyond EIP-150's share | `FetchGasReserve.t.sol: test_gas_window_between_lowgas_and_success` |
| I-2 `noteLine` and `stakeFor` cost up to ~700k cold | bounded by `MAX_LOTS`; `NOTE_GAS` was below it and is raised (audit round 3 L-1) | `audit3/NoteLineGas.t.sol` |
| I-3 the v4 manager's identity unverified | removed with graduation | |
| I-4 a sold-out coin blocks the fetch and bounties | removed with graduation (no sold-out state) | |
| I-5 the pool's price record steps 1% a second | removed with graduation (the curve's record weighs a push undone in its second at nothing) | `test_observe_ignores_a_push_undone_at_the_same_timestamp` |
| I-6 Settlement stage B not implemented | closed: Settlement calls `onCountingLine`, `onLine` and `noteLine`, each from one function with its whole gas or `LowGas` ("What a claim calls") | `test/lean/Claims.t.sol`, `ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` |
| Mutation survivors RC28, ST11, ST28, CF11, CB11, CB16, CB20 | killed | `audit2/MutantKillers.t.sol` |
| Mutation survivor CB15 (post accepts a short delivery) | killed | `test_CB15_a_post_that_delivers_short_is_refused` |
| Mutation survivors RC07, RC26, CB13, CG10, CG15 | removed with graduation | |
| Stack audit residuals: a permanently failing graduation, the v4 storage reader | removed with graduation | |
| Stack audit residual: quote gas against outside LPs' ticks | remains for UNB's pool (`V4UnbPool` walks ticks): a fetch that can't quote within `FETCH_GAS` parks | |

## Audit round 3 (`AUDIT-reaudit-round3.md`)

A re-audit of round 2's fixes and of Settlement's claim path, from a fresh context, on 11 November 2026. It found
reentrancy, the gas each claim leg is given, USDC accounting across Settlement, the fetch and the stakes, the stake
books, the curve's rounding, the bounty ledger and the controller sets sound. Round 2's H-1, H-2, M-1, L-1, I-1 and
I-6 are closed. Its own findings were all in `releaseByUse`, which anyone may call at a moment of their choosing and
which bought at the price of that moment, plus one gas constant.

| Finding | Outcome | Regression test |
|---|---|---|
| H-1 a market bounty's release by use is sandwiched in one transaction (23% of the share on the tested case) | fixed: the release buys only at a steady price, the bound a fetch's buy is held to | `audit3/ReleaseByUseGuard.t.sol: test_a_release_inside_a_push_is_refused` |
| H-2 a poster pushes the price over its own limit, the release fills nothing and the share returns to it | fixed twice over: a pushed price is refused, and a share that doesn't fill stays the entry's | `test_a_poster_cannot_push_over_its_limit_and_take_the_share`, `test_a_share_that_fills_nothing_stays_the_entrys`, `test_a_part_filled_share_is_filled_again_later` |
| M-1 a release inside a fresh coin's snipe window burns half the share as tax | fixed: a coin younger than the window has no mean, so the release waits | `test_a_release_inside_the_snipe_window_is_refused` |
| L-1 `NOTE_GAS` (500,000) below the dearest `noteLine` (686,966), so that line's checks were dropped | fixed: 1,400,000 | `audit3/NoteLineGas.t.sol`, `test/lean/ClaimLegs.t.sol: test_note_gas_is_what_the_stakes_test_assumes` |
| Round 2 L-5, partly closed: a 1-wei bounty with a far deadline adds about 50,000 to 70,000 gas to every counting line on its site | open, accepted: the cost is bounded and is the claimer's | |
| V-1 a UNB pool that can't fill reads as "too small", so a payer's buy is paid to the contributor in USDC | open, to be validated against the real pool's liquidity before mainnet | |
| I-1 a line's server is the payer's word, so "served by another party" constrains nothing | open, accepted: no loss to anyone else was found | |
| I-2 a claim's fetch and `sendHeld` can be sandwiched within the 1% drift | open, accepted: bounded by the drift | |
| I-3 one copied line reverts a pending claim batch | open, accepted: it wastes the claimer's gas and moves no money | |

Left stricter than the model: an unfilled by-use share no longer returns to the poster (departure 15). A poster whose
limit sits under the coin's price for good never gets that share back; it stays reserved for the entry.

This round was made by the same model family as rounds 1 and 2.

## Audit round 4 (`AUDIT-round4-bigpickle.md`, `AUDIT-round4-glm.md`): other model families

Two audits from outside the family that wrote and audited rounds 1 to 3, each by a different model and neither
seeing the other's work first, on 11 November 2026, of the contracts with the round-3 fixes in (core `5ff035dab`). A
third, by another model, ran for an hour without reaching a report and was stopped. The first read the design, the earlier reports and every contract in scope, and re-ran
the round-3 regression tests. **Nothing above Informational.** It found round 3's H-1, H-2, M-1 and L-1 closed and the
fixes to open nothing: the release gate is a view read inside a guarded call, the kept shares add up to exactly the
reserve, and the note's gas covers the measured worst case. Its fresh pass over reentrancy, gas forwarding and forced
`LowGas`, the USDC and UNB books, price manipulation, stake and bounty sums and the controller sets found them sound.
Every conclusion is a source trace: it wrote no new proofs of concept.

| Note | What it says | Outcome |
|---|---|---|
| R4-I1 the release's steady gate inherits the quiet-coin mean | A price pushed and then held with no trade for a whole window becomes its own mean, so a release then buys at the held price: about 17% fewer coins after a 20% push. The gate stops a push in the transaction or the last blocks, which was the attack; it does not bound a price held in the open for fifteen minutes | accepted, as for the fetch's buy: a limit on the bounty bounds it |
| R4-I2 keeping a release or a settle `Unsteady` | It costs a round trip on the curve (or the UNB pool) every window, for each bounty, scaled to the depth needed to move the price 1%, and takes nobody's funds: the share waits with no deadline | accepted |
| R4-I3 a UNB pool that can sell no UNB at all | `settle` then reserves nothing for good and the whole bounty returns to its poster, where a pool that is only pushed defers the settle. The poster gets its own UNB back and no payer's USDC is touched | open with round 3's V-1: both are validated against the real pool's liquidity before mainnet |

The second audit read every contract in scope and the pool's internals, ran the round-3 regression tests, and derived
the bounty share arithmetic by hand. It agreed with the first on the round-3 fixes and on the three notes above, and
found one thing more:

| Finding | Outcome | Regression test |
|---|---|---|
| Low: `settle` called the pool's quotes bare. A UNB pool that could not answer one (a v4 pool with no active liquidity and thousands of dust ticks, whose quote walks until it runs out of gas) reverted every `settle`, and every `refund` through it, so the poster's UNB was held until someone added liquidity | fixed: each quote gets `QUOTE_GAS` (2,000,000) or the call reverts `LowGas`, so no caller can starve one; a pool that can't answer leaves the cap valued at the pool's mean, which is arithmetic over its own record; a pool that answers but is pushed still defers the settle | `audit3/SettleQuoteGas.t.sol` |
