# Route-coin contracts

The route-coin design of 10 November 2026 (`protocol/spec/06-route-coins.md`, `04-fees.md`, `05-ranking.md`,
`08-bounties.md`, `protocol/params.toml [route_coin]`), built against the Quint model `spec/coins/coins.qnt` (module
`coins_current`). This is the contract reference: what each contract holds, every function and who may call it, the
events, how a coin lives from launch to its pool, what Settlement must call, how the contracts are deployed and wired,
and what each spec rule and each finding is covered by.

Every contract has no owner, admin, pause, upgrade, oracle or `tx.origin`; every number is a constructor immutable;
every payout is pulled; every external entry point that moves tokens is behind `ReentrancyGuardTransient`.

| File | What it is |
|---|---|
| `ICoins.sol` | The interfaces the rest of the system calls: `IRouteCoins`, `ICoinGraduation`, `ICoinGraduationPool`, `ICoinStakes`, `ICoinFetch`, `ICoinBounties`, and `ICoinSettlement` (the `LeanSettlement` views the coins read). Each function names the spec rule it implements. |
| `CoinMath.sol` | The curve's arithmetic: Clank's quotes (`lib/clank`, MIT, byte for byte) fed the deployment's numbers. |
| `RouteCoin.sol` | One entry's coin: OpenZeppelin 5.7 `ERC20`, cloned per entry. |
| `RouteCoins.sol` | The factory, every coin's curve, and the door to a graduated coin's pool. |
| `CoinStakes.sol` | Staked coins in lots, checks, the latest-passed flag, and what stake earns. |
| `CoinFetch.sol` | What a claimed line's route share does: pays earlier stake, then buys the coin for the payer. |
| `CoinBounties.sol` | Bounties as limit orders, released by the poster's confirmation or by use. |
| `CoinGraduation.sol` | A sold-out curve's full-range Uniswap v4 pool, locked for good; trades and fees in it. |
| `CoinInitGuardHook.sol` | The v4 hook that lets only graduation open a coin's pool. |

An entry's id is `keccak256("unbrowse/content/", contentId)`, as `Listings.entryIdOf` makes it, so each coin is keyed by
its entry's content identifier (`coin.per-entry`). Amounts: USDC in its 6-decimal ERC-20 units (`arc.usdc`); UNB and
coins in 18-decimal base units. Prices are UNB per coin scaled by 1e18 everywhere. Epochs are Settlement's, counted in
blocks (R1.28); the snipe window, exit delays and price windows are in seconds.

## Deployment

The coin contracts are deployed with the rest of the set by `script/DeployLean.s.sol`, from one key, with its nonce
checked before each create (`DeployCoins._expectNonce`), in this order:

| Nonce | Contract | Names | Checks at construction |
|---|---|---|---|
| n | `Domains` | Settlement = n+6 | its own numbers |
| n+1 | `RouteCoins` | `BOUNTIES` = n+4, `GRADUATION` = n+5, `SETTLEMENT` = n+6, `FEE_RECIPIENT`, `UNB` | every number in its bounds (below) |
| n+2 | `CoinStakes` | `FETCH` = n+3; reads `BOUNTIES`, `GRADUATION`, `SUPPLY`, `UNB` from `RouteCoins` | `RouteCoins.SETTLEMENT()` is its Settlement; `FETCH` is neither `RouteCoins` nor `BOUNTIES`; USDC has code; `DEFAULT_DELAY` > 0 |
| n+3 | `CoinFetch` | Settlement, `RouteCoins`, `CoinStakes`, the UNB pool, USDC | `CoinStakes.FETCH()` is itself; `CoinStakes.COINS()`, `USDC()`, `SETTLEMENT()` and `RouteCoins.SETTLEMENT()` agree; the pool trades this USDC against this UNB |
| n+4 | `CoinBounties` | `RouteCoins`, `CoinStakes`, Settlement, the UNB pool | `RouteCoins.BOUNTIES()` and `CoinStakes.BOUNTIES()` are itself; `CoinStakes.COINS()` and `RouteCoins.SETTLEMENT()` agree |
| n+5 | `CoinGraduation` | the PoolManager, `RouteCoins`, `CoinStakes`; deploys `CoinInitGuardHook` at a mined CREATE2 salt | `RouteCoins.GRADUATION()` and `CoinStakes.GRADUATION()` are itself; `CoinStakes.COINS()` is `RouteCoins`; the PoolManager answers `extsload`; the curve's terminal reserves can seed a pool in both token orders |
| n+6 | `LeanSettlement` | `fetch`, `coinStakes`, `coinBounties`, `domains`, the pool; makes `Listings` and `FailureCap` | Domains names it; `CoinFetch`, `CoinStakes`, `CoinBounties` and `RouteCoins` name it; the fetch names these stakes, this USDC and this pool; the stakes name this fetch and these bounties; the bounties name this pool; the coins' UNB is its UNB (`NotWired`) |

Settlement is deployed last, at the address everything before it names, so every link is checked by a constructor
that can read the contract it links to. A transaction sent in between moves every later address and fails the next
check. A `RouteCoins` whose `GRADUATION` was never deployed launches nothing (`NotSeedable`), so it can't strand a coin.

### Numbers

| Contract | Immutable | Parameter | Value | Accepted |
|---|---|---|---|---|
| `RouteCoins` | `SUPPLY` | `route_coin.supply` | 1e9 coins | (0, 2^128) |
| | `HELD` (from `curveShareBps`) | `route_coin.curve_share` 0.78 | 220M coins | curve share (50%, 100%]; 100% means no graduation |
| | `VIRTUAL_UNB` | `route_coin.virtual_unb` | 30M UNB | (0, 2^128) |
| | `VIRTUAL_COINS` | derived: `HELD² / (SUPPLY − 2·HELD)` | 86,428,571 coins | |
| | `TERMINAL_UNB` | derived: `⌈VU·(S + VC)/(H + VC)⌉ − VU` | 76.36M UNB | |
| | `TRADE_FEE_BPS` | `route_coin.trade_fee` 0.01 | 100 | [1, 1000] |
| | `SNIPE_START_BPS` | `route_coin.snipe_start` 0.5 | 5000 | [0, 9000], fee + tax < 10,000 |
| | `SNIPE_WINDOW` | `route_coin.snipe_window` | 300 s | ≤ 1 day; zero exactly when the tax is |
| | `GRADUATION_GAS` | none (measured) | 700,000 (cold need 446,215) | [300,000, 10,000,000]; 0 with no graduation |
| `CoinStakes` | `DEFAULT_DELAY` | `route_coin.unstake_delay` | 86,400 s | (0, 2^32) |
| | `MAX_LOTS` (constant) | none (gas bound) | 8 | |
| | `MAX_DELAY` (constant) | none (type bound) | 2^32 − 1 s | |
| `CoinFetch` | `WINDOW` | **new** | 900 s | [snipe window, 1 day] |
| | `MAX_DRIFT_BPS` | **new** | 100 | [1, 1000] |
| | `FETCH_GAS` | **new** (measure on `V4UnbPool`) | 1,500,000 | [300,000, 10,000,000] |
| `CoinBounties` | `LISTER_SHARE_BPS` | `route_coin.bounty_lister_share` 0.5 | 5000 | [0, 10,000] |
| | `USE_CAP_BPS` | `route_coin.bounty_use_cap` 0.05 | 500 | (0, 10,000] |
| `CoinGraduation` | `LP_FEE` | the model's `POOL_FEE` (v4's 1% tier) | 10,000 pips | < 1,000,000 (no dynamic fee) |
| | `TICK_SPACING` | goes with the 1% tier | 200 | v4's bounds |
| | `OBSERVE_STEP_BPS` | `Twap.STEP_BPS` | 100 | (0, 10,000] |

`WINDOW`, `MAX_DRIFT_BPS`, `FETCH_GAS` and `GRADUATION_GAS` are numbers `params.toml` does not have; the owner sets them.

## `RouteCoin`

One entry's coin: OpenZeppelin's `ERC20` unchanged, deployed by `RouteCoins` as a clone at
`CREATE2(RouteCoins, salt = entryId)` with the entry id as its only immutable argument. It holds nothing.

| Function | Who | What |
|---|---|---|
| `transfer`, `approve`, `transferFrom`, `balanceOf`, `allowance`, `totalSupply`, `decimals` (18) | anyone | ERC-20, with no fee, hook, pause or blacklist |
| `initialize(uint256 supply)` | `FACTORY` (its `RouteCoins`), once | mints the whole fixed supply to the factory, the curve |
| `entryId()`, `name()` ("Unbrowse route 1A2B3C4D"), `symbol()` ("UR1A2B3C4D"), `FACTORY()` | anyone | read from the clone's argument |

Events: `Transfer`, `Approval`. There is no mint after `initialize`, no burn, and no owner (`build.oz-erc20`).

## `RouteCoins`

**Holds:** each curve's real UNB (every buy's net less every sale's gross) and its coins (the held-back ones
included), and the trade fees accrued to `FEE_RECIPIENT`. Reserves are counted, never read from balances: tokens sent
unasked are nobody's and change nothing.

**A coin's states:** `None` → `Trading` ⇄ `SoldOut` → `Graduated`. There is no expiry and no refund state
(`coin.no-expiry`).

| Function | Who | What |
|---|---|---|
| `launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint256 deadline, address to) → (coin, coinsOut)` | the live entry's credited contributor, or `BOUNTIES` | `coin.launch`: asks graduation whether the coin's terminal reserves can seed its pool (no contract, a revert or a no: `NotSeedable`), deploys the coin at `predict(entryId)`, mints the supply to the curve, and makes the first buy for `to`, free of the snipe tax. A launch that buys nothing reverts: no coin without a buy. |
| `buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to) → coinsOut` | anyone, with its own UNB | Trading: a curve buy, paying the 1% fee (to `FEE_RECIPIENT`) and within the snipe window the snipe tax (burned). `minCoins` is a price: on the buy that sells the curve out it scales with the UNB used, and only the UNB needed is taken. That filling buy asks graduation again with the reserves it leaves (no: `NotSeedable`, the buy reverts), marks the coin `SoldOut` and tries graduation at once. SoldOut: retries graduation first; graduated, the buy runs in the pool, otherwise `WrongState(SoldOut)`. Graduated: the pool's buy with `unbIn`, `minCoins` and `deadline` forwarded, the pool's fee and no curve fee or tax. |
| `sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to) → unbOut` | anyone, with its own coins | Trading: a curve sale after the fee, never more than the curve's real UNB. SoldOut: retries graduation first; graduated, the sale runs in the pool; otherwise the curve pays and reopens (`Reopened`). Graduated: the pool's sale, minimum and deadline forwarded. |
| `graduate(address coin)` | anyone | `coin.graduate`: a sold-out coin's real UNB and held coins go to graduation, which seeds and locks its pool. Pays the caller nothing. |
| `graduateFromTrade(address coin)` | this contract only | graduation as a trade tries it, so a failure unwinds only the graduation |
| `withdrawFees() → amount` | anyone, for itself | pays the caller the trade fees accrued to it (pull) |
| `predict(entryId)`, `coinOf(entryId)`, `entryOf(coin)`, `stateOf(coin)`, `curveOf(coin)` | anyone | where a coin is or will be; its entry, state, launch time and real reserves |
| `quoteBuy(coin, unbIn)`, `quoteUnbForCoins(coin, coinsOut)`, `quoteSell(coin, coinsIn)` | anyone | what a trade would do now (the pool's quote once graduated); `quoteUnbForCoins` is the least UNB that buys at least `coinsOut` on the curve (`type(uint256).max` when it can't). Amounts above 2^128 quote zero. |
| `snipeTaxBps(coin)`, `priceOf(coin)`, `observe(coin)`, `lastTradeAt(coin)`, `feesOf(recipient)` | anyone | the tax now; the price (the pool's once graduated); `rank.score`'s time-weighted price record: ∫ price dt in seconds since launch, each price weighed from the first trade at a later timestamp, carried on by the pool's own record once graduated; when the record last moved; fees accrued |

Immutables: `UNB`, `SETTLEMENT`, `BOUNTIES`, `FEE_RECIPIENT`, `GRADUATION`, `GRADUATION_GAS`, `IMPLEMENTATION`, `SUPPLY`,
`HELD`, `VIRTUAL_UNB`, `VIRTUAL_COINS`, `TERMINAL_UNB`, `TRADE_FEE_BPS`, `SNIPE_START_BPS`, `SNIPE_WINDOW`; constants
`MAX_AMOUNT` (2^128 − 1) and the bounds above.

Events: `Launched(entryId, coin, launcher)`, `Bought(coin, buyer, to, unbIn, coinsOut, fee, tax, unbReserve,
coinReserve)` (fee, tax and reserves zero for a pool buy), `Sold(coin, seller, to, coinsIn, unbOut, fee, unbReserve,
coinReserve)`, `SoldOut(coin)`, `Graduated(coin, unb, coins)`, `GraduationFailed(coin)`, `Reopened(coin)`,
`FeesWithdrawn(recipient, amount)`.

Rounding (`CoinMath`, Clank's rule and the model's): coins out, a buy's net and a sale's gross round down; the fee and
the UNB a buy needs round up; the snipe rate is whole basis points, rounded down; the tax is the cut left after the fee.

**Gas guard.** A trade that tries graduation (the filling buy, and any trade of a sold-out coin) must have
`GRADUATION_GAS + GRADUATION_GAS/32 + 10,000` left or reverts whole (`LowGas`), so an estimate always covers graduation
and nobody can starve the try to force an outcome.

### A sold-out coin (audit Medium 1, and the owner's decision)

- **It can't sell out into a graduation that can't take it.** A launch needs graduation to say the coin's terminal
  reserves can seed its pool, and the filling buy asks again with the reserves it would leave: told no, the fill doesn't
  happen, while smaller buys and every sale still do. A `RouteCoins` wired to nothing launches nothing.
- **Graduation then fails only for a passing reason**: the filling buy ran inside another contract's PoolManager unlock
  (v4 allows one at a time), or graduation itself failed unforeseen. The coin is `SoldOut`.
- **Every later trade retries graduation first**, with all of its gas. A buy whose retry fails reverts: there is nothing
  on the curve to buy. A sale whose retry fails is paid by the curve, which reopens (`coin.no-expiry`: a holder exits
  by selling into the curve). `graduate` stays open to anyone.
- **Why it can't be farmed or used to block graduation.** A sale can reopen the curve only when graduation can't run in
  that same call, and a caller can't make it fail by sending too little gas (`LowGas`). The only way to reopen a coin
  whose graduation works is to trade from inside one's own PoolManager unlock; then the next trade by anyone outside an
  unlock graduates it. Fill-and-reopen costs the one doing it two fees and gives nobody anything.

| Attack or case | Test |
|---|---|
| a sale into a sold-out coin whose graduation can run graduates it and sells in the pool | `SoldOut.t.sol: test_a_sale_into_a_sold_out_coin_graduates_it_and_sells_in_the_pool` |
| a buy into it does the same | `test_a_buy_into_a_sold_out_coin_graduates_it_and_buys_in_the_pool` |
| starving the retry of gas to force a reopening | `test_a_sale_cannot_starve_the_retry_to_reopen_the_curve` (`LowGas`) |
| fill and reopen inside one's own unlock | `test_fill_and_reopen_inside_one_unlock_delays_graduation_by_one_buy_at_a_loss` |
| a graduation that always fails | `RouteCoinsHardening.t.sol: test_a_permanently_failing_graduation_traps_nobody` |
| refilling and reopening for profit | `test_reopening_and_refilling_farms_nothing` |
| graduation says no at launch, at the fill, or isn't there | `test_a_launch_is_refused_unless_graduation_says_yes`, `test_a_filling_buy_is_refused_when_graduation_says_no`, `Graduation.t.sol: test_a_curve_wired_to_no_graduation_launches_nothing` (was the KNOWN_GAP test) |

## `CoinStakes`

**Holds:** staked and unstaking coins; USDC paid to holders (owed plus rounding dust); pool fees in UNB and coins owed
to holders, or waiting while nobody earns.

A wallet's stake in a coin is kept in lots, one per exit delay it chose, at most `MAX_LOTS`. Coins staked in an epoch
are `pending` and earn from the next (`coin.stake`). Each lot unlocks after its own delay. Coins the fetch or a bounty
stakes for a wallet go into the lot of the wallet's own fetch delay (`DEFAULT_DELAY` until it sets one), so they never
lengthen or re-lock a lot the holder chose. Earnings accrue through one running sum per coin and currency, which
holders pull. Per coin there is one earning count and one pending bucket, per wallet one pending bucket; every touch
rolls what came due and records the running sums at the epoch's start, so nothing loops over holders. The clock never
runs back here, whatever epoch Settlement reports.

| Function | Who | What |
|---|---|---|
| `stake(address coin, uint256 amount, uint64 delay)` | anyone, its own coins | stakes into its lot of exit `delay` |
| `stakeFor(address coin, address wallet, uint256 amount) → staked` | `FETCH`, `BOUNTIES` | stakes coins the caller holds for `wallet`, in its fetch-delay lot; with 8 other lots already, sends them to `wallet` unstaked and returns false |
| `setFetchDelay(uint64 delay)` | anyone, for itself | the delay a fetch's or grant's stake for it uses (`coin.fetch-stakes`) |
| `requestUnstake(address coin, uint64 delay, uint256 amount)` | anyone, its own lot | newest coins first; they stop earning at once; that lot's clock restarts at `delay` |
| `withdraw(address coin, uint64 delay) → amount` | anyone, its own lot | returns what it asked back, once ready |
| `noteLine(bytes32 entryId, address payer, address server, uint64 epoch, bool passed, bool counting)` | `SETTLEMENT` | `rank.counted-stake`: a counting passed line sets the payer's latest-passed flag, a failed line clears it, an earlier epoch never overwrites a later. `coin.check`: a counting passed line served by another party (`controllerOf`) checks the payer, and the server when it is the entry's credited contributor; once, never lapsing |
| `reportFailed(bytes32 entryId)` | anyone | clears its own latest-passed flag, and nothing else |
| `payHolders(address coin, uint256 routeShare) → toHolders` | anyone, its own USDC | `coin.fetch-pays`: takes `⌊routeShare · e / SUPPLY⌋` (`e` the staked, checked coins earning now) and adds it to the coin's sum |
| `addPoolFees(address coin, uint256 unb, uint256 coins)` | `GRADUATION` | pulls a pool's collected fees for the coin's earning, checked holders; with nobody earning they wait for a later call |
| `claim(address coin) → (usdc, unb, coins)` | anyone, for itself | `coin.claims`: pays what its stake earned |
| `lotsOf`, `checked`, `latestPassed`, `totalStaked`, `earningOf`, `owedOf`, `fetchDelayOf`, `waitingOf` | anyone | what a client ranks with |

Immutables: `COINS`, `USDC`, `UNB`, `SETTLEMENT`, `FETCH`, `BOUNTIES`, `GRADUATION`, `SUPPLY`, `DEFAULT_DELAY`.
Events: `Staked`, `UnstakeRequested`, `Withdrawn`, `FetchDelaySet`, `Checked`, `LineNoted`, `HoldersPaid`,
`PoolFeesAdded`, `Claimed`.

**Solvency.** A payout raises the sum by `⌊paid · 1e36 / e⌋`, so what all holders can ever claim is at most what was
paid in; the rest, under a unit per holder per payout, stays as dust.

## `CoinFetch`

**Holds:** USDC parked per (coin, payer) and owed per contributor, exactly `accounted`. Never UNB or coins at rest.

| Function | Who | What |
|---|---|---|
| `onLine(bytes32 entryId, address payer, uint256 usdc)` | `SETTLEMENT`, after sending `usdc` | `coin.fetch-pays`: pays earlier stake (`payHolders`); then, as one call to itself with `FETCH_GAS`, swaps the rest to UNB at no less than `IUnbPool.steadyQuoteUnbOut`, buys the coin through `RouteCoins` (curve, or pool once graduated) at no fewer coins than its quote in the same call, and stakes them for `payer`. A pool that reverts, quotes nothing steady, pays short or burns its gas, a sold-out coin, or a price more than `MAX_DRIFT_BPS` above its time-weighted mean parks the USDC for (coin, payer). An entry with no coin, or a part too small to buy anything, is owed to the credited contributor (`coin.split`). Reverts only `LowGas` (the claim can't give the buy its whole allowance) or `NotFunded`. |
| `completeBuy(address coin, address payer) → coins` | anyone | finishes a parked buy, ending staked for `payer`; the caller gets nothing; reverts if it still can't buy |
| `poke(address coin)` | anyone | marks the coin's price cumulative for the drift bound |
| `withdraw() → usdc` | a contributor, for itself | takes what `coin.split`'s fallback owes it |
| `buyFor(address coin, address payer, uint256 usdcIn)` | this contract only | the swap, buy and stake as one unit |
| `parked`, `owedOf`, `accounted`, `referenceOf(coin)` | anyone | `referenceOf` is the mean over at least `WINDOW` and the price now |

**The sandwich bound** (brief Part 3 item 4). The reference is the coin's own price record (`IRouteCoins.observe`):
when it hasn't moved for a window its mean is its rate (the curve's price, or the pool record's held value); otherwise
the fetch reads the newest of two marks at least a window old. A coin younger than a window has no mean and its fetches
park, so a fetch never pays the snipe tax. Events: `LinePaid`, `BuyParked`, `BuyCompleted`, `ContributorOwed`,
`ContributorPaid`.

## `CoinBounties`

**Holds:** every bounty's unspent UNB (`amount`) and what posters may take back (`refundable`), exactly.

| Function | Who | What |
|---|---|---|
| `post(bytes32 site, uint256 amount, uint256 limitPrice, uint64 deadline) → id` | anyone, its own UNB | `coin.bounty-launch`, `coin.bounty-limit`: a limit per coin (fees and tax included; zero for market) |
| `confirm(uint256 id, bytes32 entryId, uint256 deadline)` | the poster, before the bounty's deadline | `coin.bounty-confirm`: once its own counting line on the live entry was claimed since posting, buys at once (`coin.bounty-no-slicing`): launches the coin with the bounty as its untaxed first buy, or buys on the curve the most coins whose average is within the limit, or in the pool the largest of the whole, a half … a sixteenth that buys at least `amount · 1e18 / limit`. `LISTER_SHARE_BPS` of the coins to the contributor, the rest to the poster, both through `stakeFor`. A confirmation that would buy nothing reverts and leaves the bounty open. |
| `onCountingLine(bytes32 entryId, address payer, uint256 usdc)` | `SETTLEMENT` | `coin.bounty-by-use`: counts the line's USDC per entry and per site while a bounty for the site is open, unless the payer is the contributor's own party (one function, `_countsForUse`) |
| `settle(uint256 id)` | anyone, after the deadline | fixes the release by use: at most `USE_CAP_BPS` of the USDC the site's counting lines paid while it was open, in UNB at the pool's steady quote, never more than the bounty; the rest becomes the poster's |
| `releaseByUse(uint256 id, bytes32 entryId) → coins` | anyone, after `settle`, once per entry, at any later time | the entry's share, in proportion to its lines' USDC (shares add up exactly to the reserve); what doesn't fill is the poster's |
| `refund(uint256 id) → amount` | the poster | takes back what is its own (settling first if due); never a share use earned |
| `bountyOf`, `refundableOf`, `bountyCount`, `useOf`, `openUntil`, `lastCounted`, `releasedFor` | anyone | |

Use is counted in OpenZeppelin `Checkpoints`, by timestamp, so a line costs the same however many bounties its site
has. Events: `Posted`, `Released(id, entryId, byUse, unbSpent, coins)`, `Settled`, `Refunded`.

## `CoinGraduation` and `CoinInitGuardHook`

**Holds:** each graduated coin's full-range position, inside the PoolManager and owned by this contract, which has no
code path that removes it; seeding dust, nobody's; collected fees the stakes contract has not taken yet.

| Function | Who | What |
|---|---|---|
| `seed(address coin, uint256 unbAmount, uint256 coinAmount)` | `RouteCoins` (`ROUTE_COINS`), once per coin | opens the coin's pool at the curve's last price and adds both amounts as one full-range position |
| `collectFees(address coin)` | anyone | takes the position's fees and has `CoinStakes` pull them; if that fails they wait here and go with the next collection |
| `buy(...)`, `sell(...)` | anyone, its own tokens | exact-in trades in the pool with a minimum and a deadline (`RouteCoins` routes here) |
| `poke(address coin)` | anyone | samples the pool's price for `observe` |
| `unlockCallback(bytes)` | the PoolManager, during this contract's own unlock only | |
| `keyOf`, `poolIdOf`, `positionId`, `liquidityOf`, `seededOf`, `recordOf`, `parkedOf`, `priceOf`, `observe`, `quoteBuy`, `quoteSell`, `preflight`, `seedable`, `terminalReserves` | anyone | `observe` steps at most `OBSERVE_STEP_BPS` a sample, so a push seen once weighs nothing |

Events: `Seeded`, `FeesCollected`, `FeesPaid`, `FeesHeld`, `PoolBought`, `PoolSold`. `CoinInitGuardHook` has one entry
point, `beforeInitialize`, answering only the PoolManager and refusing every opener but graduation; its address carries
that one permission bit.

## What Settlement calls inside `_claim`

Built in stage B (`src/lean/LeanSettlement.sol`). A claimed line of price `p` splits 65 / 30 / 5: the route's
`⌊0.65p⌋`, the site's `⌊0.30p⌋` (to its escrow, or to the wallet `Domains.payee` names), and the remainder, at least
`0.05p` and one unit, to the burn buffer. A claim settles its own books first (the line spent, the deposit debited, the
site paid or escrowed, the burn buffered); then, in this order:

1. For each entry and payer of the call, the price of its counting lines (passed, at least the contributor's fee,
   paid): `ICoinBounties.onCountingLine(entryId, payer, usdc)`.
2. For each entry and payer of the call, its route shares summed: `usdc.safeTransfer(fetch, share)` then
   `ICoinFetch.onLine(entryId, payer, share)`, as one self-call that fails whole. Every paid line pays the route: a
   passed line, and a failed line past the free-failure cap (R4.22).
3. For every line, free failures included: `ICoinStakes.noteLine(entryId, payer, server, epoch, passed, counting)`,
   `server` being the line's first holder, or the payer when it names none. After every payment, so a line's own check
   never makes its payer or lister earn from that line.

Each call gets all of its gas (`COUNT_GAS` 300,000, the route leg's `FETCH_GAS + FETCH_GAS/16 + ROUTE_OVERHEAD`, and
`NOTE_GAS` 500,000) or the claim reverts whole with `LowGas`, so nobody can starve one to change what it does. Whatever a
call does with that gas, the claim stands: a revert is caught (`LegFailed`), and a route share whose call failed waits in
Settlement (`routeHeld`, `heldRoute`) for anyone to send on (`sendHeld`). Every Settlement entry point that changes
state takes one transient lock, so a coin contract can't call back into Settlement while a claim runs. Tests:
`test/lean/ClaimLegs.t.sol`, `test/lean/Claims.t.sol`, `test/lean/ClaimsInvariants.t.sol`.

## The model's numbers

Deployed at the model's own numbers (supply 1,000,000, virtual UNB 3,000, a no-fee UNB pool of 100,000 against
100,000, lines of 100), one base unit is one model unit (a model coin unit is 1,000 coins, a UNB unit 10,000 UNB) and
a model minute is 60 seconds. These match `coins_current` exactly, each expected value naming its Quint expression:

- `RouteCoinsModel.t.sol`: launches of 30, 300 and 3,000, a buy of 3,000 and its sale, the snipe tax by minute, a snipe
  buy, a dust buy, the filling buy; at the spec's scale, within 0.001%.
- `StackModel.t.sol`: `nBase`, `pays_report` (holders paid 63/11, then 126/23/90; dust 1, then 2), `use_report`,
  `wash_pays_report`, `limit_report` (2,337 / −14 / 3,000 filled), `lock_report` (the exit grief now fails),
  `settle_pump_report`.
- `GraduationModel.t.sol`: graduation seeds the curve's reserves at its last price, pool buys and sales, the lock.

## Audit round 1 (`AUDIT-curve-round1.md`)

| Finding | Fix | Tests |
|---|---|---|
| Medium: a permanently reverting graduation strands the curve | launch and the filling buy need `seedable`; a sold-out coin's trades retry graduation; a sale whose retry fails reopens the curve | the sold-out table above |
| Medium: graduated coins can't trade through `IRouteCoins` | `buy`, `sell`, quotes, `priceOf`, `observe` and `lastTradeAt` route a graduated coin to its pool; `CoinFetch` and `CoinBounties` trade it there | `test_a_graduated_coin_trades_in_its_pool_through_buy_and_sell`, `test_fill_graduate_and_round_trip_in_the_pool_through_route_coins`, `test_a_fetch_on_a_graduated_coin_buys_in_its_pool`, `test_a_pushed_pool_price_parks_the_fetch`, `test_a_bounty_fills_a_graduated_coin_in_its_pool_within_its_limit` |
| Low: the constructor accepts numbers that break the economics or graduation | every number bounded in every contract; the gas headroom is computed once, and bounded so it can't overflow; every contract checks the others name it | `test_the_constructor_bounds_every_number`, `test_the_stakes_constructor_bounds_and_wiring`, `test_the_fetch_constructor_bounds_and_wiring`, `test_the_bounty_constructor_bounds_and_wiring`, `test_graduation_refuses_a_deployment_it_could_not_serve` |

The audit's untested list: `uint256.max` and near-overflow inputs (`test_the_largest_amounts_are_quoted_or_refused_cleanly`,
`test_near_overflow_reserves_trade_without_overflowing`, `test_the_largest_amounts_are_refused_cleanly_everywhere`);
one-wei cases (`test_one_wei_everywhere_is_refused_or_harmless`, twice); the tax window's edge seconds
(`test_the_snipe_tax_at_the_windows_edge_seconds`: 4983, 2500, 16 and 0 bps at 1, 150, 299 and 300 s); same-timestamp
orders (`test_launch_then_fill_at_one_timestamp_pays_the_tax_and_graduates`,
`test_a_launch_that_fills_graduates_in_the_launch_untaxed`, `test_fill_and_reopen_at_one_timestamp_weigh_nothing`);
hostile fee recipients (`test_a_refusing_fee_recipient_blocks_no_trade`,
`test_a_fee_recipient_reentering_its_withdrawal_is_refused`); a hostile Settlement
(`test_an_epoch_running_backwards_bricks_nothing_and_pays_nothing_early`, `test_one_controller_for_everyone_checks_nobody`,
`test_a_settlement_that_changes_its_answer_is_followed`); a permanently failing graduation; the real round trip
through the pool; the invariant handler now keeps a failing graduation failing.

## Brief Part 3: what covers each item

| # | Item | Covered by |
|---|---|---|
| 1 | Curve rounding | `testFuzz_a_buy_rounds_for_the_curve`, `testFuzz_a_sale_rounds_for_the_curve`, `testFuzz_buy_then_sell_never_profits`, `invariant_every_curve_can_pay_its_holders` (three suites), `invariant_the_curve_product_never_falls`, the model tests |
| 2 | Forced graduation | `test_a_forced_fill_gains_nothing_from_graduation` (fill, graduate, sell in the pool: nets less than it cost), `test_fill_graduate_and_round_trip_in_the_pool_through_route_coins` (real pool), `testFuzz_a_forced_graduation_then_a_sale_into_the_pool_nets_nothing`, `testFuzz_forcing_graduation_gains_a_holder_nothing_over_selling_on_the_curve` |
| 3 | Sniping, bundled buys | `test_snipe_tax_falls_from_half_to_nothing_over_five_minutes_and_is_burned`, `test_the_snipe_tax_at_the_windows_edge_seconds`, `test_every_buy_in_the_window_pays_the_tax_even_bundled`, `test_the_launch_buy_pays_no_snipe_tax`, `testFuzz_the_snipe_tax_falls_evenly`, `test_model_snipe_tax_by_minute` |
| 4 | Sandwiching the fetch | `test_fetch_buy_rejects_cross_block_manipulation`, `test_a_push_inside_the_drift_buys_and_still_costs_the_pusher`, `test_a_sniper_gains_nothing_from_a_young_coins_fetch`, `test_a_young_coin_parks_until_it_has_a_window`, `test_a_pushed_pool_price_parks_the_fetch`, `test_model_same_minute_fetches_park_under_the_drift_bound` |
| 5 | Reentrancy, the unlock callback | `test_reentry_through_the_token_is_refused_everywhere`, `test_a_graduation_that_re_enters_is_refused`, `test_a_pool_that_re_enters_gets_nowhere`, `test_a_fee_recipient_reentering_its_withdrawal_is_refused`, `test_graduations_callback_is_unreachable_from_another_unlock`, `test_a_reentrant_unb_inside_the_seed_callback_reaches_nothing`, `test_a_reentrant_unb_inside_a_pool_buy_and_a_collection_reaches_nothing`, `test_a_malicious_hook_on_a_sibling_pool_reaches_nothing` |
| 6 | A pool opened early at a wrong price | `test_nobody_but_graduation_opens_a_coins_pool_and_graduation_then_succeeds`, `test_the_hook_answers_only_the_pool_manager_has_one_entry_point_and_holds_nothing`, `test_a_sibling_pool_neither_blocks_nor_captures_graduation` |
| 7 | Donation griefing | `test_donations_change_nothing`, `test_donations_before_seeding_change_nothing`, the turn-1 invariant handler's donations |
| 8 | Forcing, blocking or failing graduation | the sold-out table above; `test_a_graduation_that_burns_its_gas_leaves_the_buy_standing`, `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas`, `test_the_recommended_graduation_gas_graduates_inside_the_filling_buy`, `test_gas_of_graduation_measured_cold`, `testFuzz_any_curve_history_graduates_at_the_terminal_reserves`, `test_graduation_refuses_curve_numbers_that_could_never_seed` |
| 9 | LP-lock bypass | `test_the_locked_position_cannot_be_drawn_through_the_pool_manager`, `testFuzz_no_stranger_call_draws_the_position`, `invariant_the_locked_liquidity_never_falls`, `invariant_the_lp_lock_is_never_withdrawn` (real stack) |
| 10 | Fee-on-transfer tokens | `test_a_fee_on_transfer_unb_is_refused_on_the_first_pull`, `test_a_unb_that_delivers_less_is_refused_on_receipt`, `test_the_coin_is_a_plain_erc20` |
| 11 | Reward-per-share inflation | `testFuzz_a_stake_earns_in_proportion_to_its_size`, `invariant_stakes_hold_what_they_owe_plus_dust`, `test_model_pays_report` |
| 12 | Stake just before a payout | `test_a_stake_earns_from_the_next_epoch_only`, `test_a_check_starts_earning_from_then_and_never_pays_the_past`, `test_an_epoch_running_backwards_bricks_nothing_and_pays_nothing_early`, `test_model_pays_report` |
| 13 | Dust and DoS on lots | `test_stake_refuses_bad_terms`, `test_lots_of_one_delay_are_one_lot`, `test_only_the_fetch_and_bounty_contracts_stake_for_a_wallet`, `test_stake_for_a_wallet_whose_lots_are_full_sends_the_coins_unstaked` |
| 14 | Unstake delay bypass | `test_unstaking_takes_the_newest_coins_and_stops_earning_at_once`, `test_withdraw_returns_coins_after_the_lots_own_delay`, `test_a_grant_never_lengthens_or_relocks_a_holders_lot`, `test_model_lock_report_fails_to_grief`, `invariant_no_exit_is_lengthened_by_anothers_act` (two suites) |
| 15 | CREATE2 squatting | `test_launch_refuses_anyone_else`, `test_a_front_run_launch_reverts_and_the_contributor_still_launches`, `test_a_squatters_clone_lands_elsewhere_and_cannot_mint`, `test_the_coin_lands_where_predicted_and_nowhere_else`, `test_funds_sent_to_the_coin_address_first_do_not_block_its_launch` |
| 16 | Signature replay | does not apply: no contract here takes a signed message |
| 17 | Voucher double-spend | does not apply here: Settlement's `spentLine`; one line is one `onLine` |
| 18 | USDC decimals | `MockUSDC` has 6 decimals in every stack suite; the curve and pool are UNB only |
| 19 | Bounty limit front-running | `test_model_limit_report_*`, `test_a_front_run_above_the_limit_fills_nothing`, `test_a_limit_fills_only_what_its_price_allows`, `testFuzz_a_limited_fill_is_the_most_within_the_limit`, `test_a_bounty_fills_a_graduated_coin_in_its_pool_within_its_limit` |
| 20 | Bounty dust, cancelling, wash release | `test_a_dust_share_fills_nothing`, `test_refund_is_the_posters_pull_of_what_is_its_own`, `test_an_earned_share_waits_for_anyone_while_the_poster_refunds`, `test_lines_from_the_contributors_own_party_release_nothing`, `test_a_one_party_drain_by_use_is_held_to_five_percent`, `test_release_by_use_shares_add_up_to_the_reserve`, `test_a_lines_cost_does_not_grow_with_the_bounties_on_its_site` |
| 21 | Buy-and-burn sandwiching | the snipe tax burns UNB with no swap (`test_snipe_tax_falls_…`, `test_a_unb_without_burn_sends_the_tax_to_the_dead_address`); `burnBatch` is Settlement's and untouched |
| 22 | Self-payment, wash loops | `test_model_wash_pays_report` (loses ≥ 30%), `test_a_lister_paying_its_own_entry_is_an_ordinary_line`, `test_a_one_party_drain_by_use_is_held_to_five_percent` |
| 23 | Cheap griefing of others' funds | `invariant_no_holding_falls_by_anothers_act` (mock and real stacks, with a stranger calling everything), `invariant_nothing_leaves_but_the_strangers_own`, `test_a_report_of_failure_changes_only_the_reporters_flag`, `test_model_false_failures_move_nothing`, `test_no_call_takes_from_a_wallet_but_its_own`, `test_a_failing_stakes_contract_never_blocks_collection_or_loses_a_fee` |
| 24 | Claim gas around a try | `test_a_claim_without_gas_for_the_buy_reverts_low_gas`, `test_a_line_never_reverts_on_the_pools_state`, `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas`, `test_a_sale_cannot_starve_the_retry_to_reopen_the_curve` |
| 25 | Chain-client findings | does not apply: node code |

## Where this departs from the spec or the model

1. **The snipe tax is burned as UNB**, not "sent to the burn buffer" (`coin.snipe-tax`): the buffer holds USDC. The
   model and the brief burn it.
2. **The trade fee goes to one immutable address by pull** (`_accrueFee`). The spec says "to the platform"; who that is
   is the owner's (brief Q3).
3. **A sold-out coin whose graduation fails reopens on a sale** (owner's decision, 11 Nov). The model's `sell` waits
   for graduation; the spec is silent. See the sold-out section for why it can't be farmed or used to block.
4. **Seconds, not blocks, for the snipe window, exit delays and price windows.** R1.28 counts epochs in blocks; these
   are not epochs.
5. **The price record is on chain** (one running sum per coin, no ring).
6. **A launch needs a live entry for the bounty contract too.**
7. **The fetch's buy has a drift bound the model doesn't** (1% over 15 minutes); a coin younger than the window parks
   its fetches, so a fetch never pays the snipe tax (the model's fetch does). At the model's numbers two fetches in one
   minute park the second (`test_model_same_minute_fetches_park_under_the_drift_bound`).
8. **A claim that can't give the buy its gas reverts `LowGas`; it does not park.** Parking on the caller's gas would
   make `eth_estimateGas` pick the parking path every time. Gas a pool burns inside the allowance parks.
9. **The lister is checked when it served the line** (`coin.check`'s wording), not on any counted line (the model).
10. **A passed line that doesn't count leaves the latest-passed flag alone** (R4.33); the model sets it.
11. **A by-use release counts no line from the contributor's own party** (`controllerOf`). The spec says "from any
    wallet"; this is the self-dealing class the security audits asked to design out. It is one function,
    `CoinBounties._countsForUse`; to follow the spec's letter, make it return true.
12. **A limited bounty fills the most coins within its limit on the curve** (the model takes the largest of the whole,
    a half … a sixteenth); in the pool, where no exact-out quote exists, it does as the model does.
13. **Release by use converts the 5% at the pool's steady quote**; the model uses spot.
14. **Only Settlement writes checks**, so a bounty's grant is checked by the approving call's own line (the poster;
    the lister if it served it), not by the bounty contract.

## Open points

- **Graduation can't be checked at `RouteCoins`' construction** (it is deployed after); the launch check stands in.
- **`OpenZeppelin Checkpoints` uses assembly not marked memory-safe**, which stops via-IR moving variables to memory in
  `CoinBounties`. It compiles, but a change there can trip "stack too deep"; replacing it with an annotated copy would
  remove the risk.
- **The node's `chain deploy` must deploy in `DeployLean`'s order** (Domains, the five coin contracts, Settlement last)
  and mine the hook's salt as `DeployCoins.mineHookSalt` does.
- **Nothing vests.** `CoinStakes.claim` and `CoinFetch.withdraw` pay at once; whether they should hold each payment for
  `claims.vest` is the owner's open question (`open.claims-vest`).
- **Unreleased by-use shares wait for ever**, releasable by anyone at any time; the poster can't take them back.
- **`coin.claims` says "Merkle root" and `coin.holders-share` "running sum"** (brief Q1); the contracts use the sum.
- **`params.toml` describes `route_coin.unstake_delay` as "unstaking takes this long"**; it is the default fetch delay.

## Tests

`FOUNDRY_PROFILE=v4 forge build && forge test --match-path 'test/coins/*'`. The PoolManager (v4-core, BUSL-1.1, tests
and private devnets only) is built alone into `out/v4` and deployed from its artifact.

| Suite | What |
|---|---|
| `RouteCoins.t.sol`, `RouteCoinsFuzz.t.sol`, `RouteCoinsAttacks.t.sol`, `RouteCoinsInvariants.t.sol`, `RouteCoinsModel.t.sol`, `RouteCoinsHardening.t.sol` | the curve |
| `CoinStakes.t.sol`, `CoinFetch.t.sol`, `CoinBounties.t.sol`, `StackModel.t.sol`, `StackInvariants.t.sol`, `StackHardening.t.sol` | staking, the fetch, bounties (mock graduation) |
| `Graduation.t.sol`, `GraduationAttacks.t.sol`, `GraduationFuzz.t.sol`, `GraduationInvariants.t.sol`, `GraduationModel.t.sol`, `SoldOut.t.sol` | graduation and the pool, with v4's PoolManager |
| `RealStackInvariants.t.sol` | every contract real (v4 PoolManager, graduation, stakes, fetch, bounties) with a mock Settlement and UNB pool |
| `test/lean/Claims.t.sol`, `ClaimLegs.t.sol`, `ClaimsInvariants.t.sol` | claims through Settlement and the real coin set, including the model's `pays_report`, and against a hostile coin set |
| `test/lean/DeployLean.t.sol` | the deployment of the whole set |
