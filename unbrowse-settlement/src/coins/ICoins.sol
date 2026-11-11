// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IUnbPool} from "../lean/IUnbPool.sol";

/// @title The route-coin contracts' interfaces
/// @notice What the rest of the system calls: Settlement calls `ICoinFetch`, `ICoinStakes` and `ICoinBounties` from a
///         claim; wallets, nodes and the bounty contract call `IRouteCoins`; clients read the views to rank entries off
///         chain (`rank.score`, `rank.counted-stake`, `rank.collateral`, `rank.last-out`, `rank.twap-cap` are client
///         rules: the contracts only expose what a client reads). Rule ids are the spec's
///         (`protocol/spec/06-route-coins.md`, `04-fees.md`, `05-ranking.md`, `08-bounties.md`).
///
///         Amounts: USDC in its 6-decimal ERC-20 units (`arc.usdc`); UNB and coins in 18-decimal base units. Prices are
///         UNB per coin scaled by 1e18. Epochs are Settlement's, counted in blocks (R1.28). The snipe window and exit
///         delays are in seconds.

/// @notice A coin's life (`coin.curve`, `coin.graduate`, `coin.no-expiry`): none before launch; trading on its curve;
///         sold out, waiting to graduate; graduated into its pool. Nothing else: no expiry and no refund state.
enum CoinState {
    None,
    Trading,
    SoldOut,
    Graduated
}

/// @title What the coin contracts read of Settlement (`LeanSettlement`'s existing views, called, never copied)
interface ICoinSettlement {
    /// @notice An entry by its id (`keccak256("unbrowse/content/", contentId)`, `Listings.entryIdOf`): its credited
    ///         contributor (R2.18), its site, the contributor's fee, and whether it is live.
    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 fee, bool live);

    /// @notice The one controller behind `who`: wallets joined by agent keys share it. Every "another identity" test in
    ///         the coin contracts compares `controllerOf(a) != controllerOf(b)` (`coin.check`, `coin.bounty-by-use`).
    function controllerOf(address who) external view returns (address);

    /// @notice The current epoch, counted in blocks (R1.28). Stake earns from the epoch after it is staked.
    function epoch() external view returns (uint64);
}

/// @title Route coins: one coin per entry, its curve, and its graduation (`coin.per-entry`, `coin.launch`, `coin.curve`)
interface IRouteCoins {
    /// @notice `coin.launch`: `entryId`'s coin was deployed at `predict(entryId)` and its curve opened.
    event Launched(bytes32 indexed entryId, address indexed coin, address indexed launcher);
    /// @notice A buy: `unbIn` UNB taken from `buyer` (fee and tax included), `coinsOut` coins to `to`. The reserves are
    ///         the curve's real ones after the trade, so an indexer can price every trade without a call.
    event Bought(
        address indexed coin,
        address indexed buyer,
        address indexed to,
        uint256 unbIn,
        uint256 coinsOut,
        uint256 fee,
        uint256 tax,
        uint256 unbReserve,
        uint256 coinReserve
    );
    /// @notice A sale: `coinsIn` coins from `seller`, `unbOut` UNB to `to` after the fee.
    event Sold(
        address indexed coin,
        address indexed seller,
        address indexed to,
        uint256 coinsIn,
        uint256 unbOut,
        uint256 fee,
        uint256 unbReserve,
        uint256 coinReserve
    );
    /// @notice The curve's last coin for sale was bought; graduation is tried in the same transaction.
    event SoldOut(address indexed coin);
    /// @notice `coin.graduate`: the curve's UNB and the held-back coins went to the graduation contract's pool.
    event Graduated(address indexed coin, uint256 unb, uint256 coins);
    /// @notice Graduation tried inside a trade failed; the trade stands and anyone may call `graduate`.
    event GraduationFailed(address indexed coin);
    /// @notice A sale into a sold-out coin whose graduation retry failed was paid by the curve, which trades again.
    event Reopened(address indexed coin);
    /// @notice A fee recipient took the trade fees accrued to it.
    event FeesWithdrawn(address indexed recipient, uint256 amount);

    /// @notice `coin.launch`, `coin.per-entry`: deploys `entryId`'s coin at `CREATE2(this, salt = entryId)`, mints its
    ///         fixed supply to the curve, and makes the first buy of `unbIn` UNB for `to`, free of the snipe tax
    ///         (`coin.snipe-tax`). Only the live entry's credited contributor (R2.18) or the bounty contract
    ///         (`coin.bounty-launch`) may launch. Reverts unless it buys at least one coin (no coin without a buy), and
    ///         unless the graduation contract exists and says the coin's terminal reserves can seed its pool.
    /// @param minCoins the least coins accepted for all of `unbIn` (a price: scaled down with the UNB used when the
    ///        buy sells the curve out).
    /// @param deadline the last timestamp the launch may run (CL-03).
    function launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        returns (address coin, uint256 coinsOut);

    /// @notice `coin.curve`: buys with up to `unbIn` UNB for `to`. Pays the trade fee and, within the snipe window,
    ///         the snipe tax (burned). On the buy that sells the curve out, only the UNB needed is taken, the coin is
    ///         `SoldOut` and graduation is tried at once (brief Q4); that buy reverts if graduation says it can't take
    ///         the reserves it would leave. A sold-out coin's buy retries graduation first. A graduated coin's buy runs
    ///         in its pool with exactly `unbIn`, `minCoins` and `deadline` forwarded, paying the pool's fee and no
    ///         curve fee or tax (`coin.fetch-buys`: "on the coin's curve, or in its pool once graduated").
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        returns (uint256 coinsOut);

    /// @notice `coin.curve`, `coin.no-expiry`: sells `coinsIn` coins back to the curve for at least `minUnbOut`, paid
    ///         to `to` after the trade fee, never more than the curve's real UNB. A sold-out coin's sale retries
    ///         graduation first; if that fails the curve pays and reopens. A graduated coin's sale runs in its pool.
    function sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        external
        returns (uint256 unbOut);

    /// @notice `coin.graduate`: anyone graduates a sold-out coin. Pays the caller nothing.
    function graduate(address coin) external;

    /// @notice Pays the caller the trade fees accrued to it (pull; `coin.curve`'s fee recipient).
    function withdrawFees() external returns (uint256 amount);

    /// @notice Where `entryId`'s coin is or will be: its address before and after launch (`coin.per-entry`).
    function predict(bytes32 entryId) external view returns (address);

    /// @notice `entryId`'s coin, or zero before it launches.
    function coinOf(bytes32 entryId) external view returns (address);

    /// @notice The entry a launched coin is for; zero for any other address.
    function entryOf(address coin) external view returns (bytes32);

    function stateOf(address coin) external view returns (CoinState);

    /// @notice The curve's real reserves (`rank.last-out` and `rank.twap-cap` are computed from these and the
    ///         virtual reserves) and when it launched.
    function curveOf(address coin)
        external
        view
        returns (CoinState state, uint64 launchedAt, uint256 unbReserve, uint256 coinReserve);

    /// @notice What `unbIn` UNB buys now: coins out, UNB used (less than `unbIn` on the filling buy), fee and tax.
    ///         For a graduated coin, the pool's quote with no curve fee or tax. Zero when nothing can be bought.
    function quoteBuy(address coin, uint256 unbIn)
        external
        view
        returns (uint256 coinsOut, uint256 unbUsed, uint256 fee, uint256 tax);

    /// @notice The least UNB that buys at least `coinsOut` coins now, fee and tax included; `type(uint256).max` when
    ///         the curve can't sell that many. `coin.bounty-limit` fills against this.
    function quoteUnbForCoins(address coin, uint256 coinsOut) external view returns (uint256 unbIn);

    /// @notice What selling `coinsIn` pays now, after the fee (`rank.twap-cap`'s sale value): the curve's (also for a
    ///         sold-out coin, as if its graduation retry failed), or the pool's once graduated. Zero when it can't sell.
    function quoteSell(address coin, uint256 coinsIn) external view returns (uint256 unbOut, uint256 fee);

    /// @notice The snipe tax a curve buy pays now, in bps (`coin.snipe-tax`); zero in the pool.
    function snipeTaxBps(address coin) external view returns (uint256);

    /// @notice The coin's price now, UNB per coin scaled by 1e18.
    function priceOf(address coin) external view returns (uint256);

    /// @notice `rank.score`'s time-weighted price: ∫ price dt in seconds from launch to now, each price weighed from
    ///         the first trade at a later timestamp, so a price set and undone at one timestamp weighs nothing. A
    ///         client's average over [a, b] is `(observe at b − observe at a) / (b − a)`, read at two blocks or rebuilt from
    ///         `Bought`/`Sold`. Zero before launch.
    function observe(address coin) external view returns (uint256 cumulative);

    /// @notice When the coin's price record last moved: the curve's last trade (its launch if none since), or for a
    ///         graduated coin the pool record's last sample. Since then the record has grown at one rate: the curve's
    ///         price, or the pool record's held value. `CoinFetch` reads it.
    function lastTradeAt(address coin) external view returns (uint64);

    /// @notice Trade fees accrued to `recipient` and not yet withdrawn.
    function feesOf(address recipient) external view returns (uint256);

    // Deployment immutables (brief Q10: every `route_coin.*` number is fixed per deployment).
    function UNB() external view returns (address);
    function SETTLEMENT() external view returns (ICoinSettlement);
    function BOUNTIES() external view returns (address);
    function FEE_RECIPIENT() external view returns (address);
    function GRADUATION() external view returns (ICoinGraduation);
    /// @notice The gas a trade forwards to graduation.
    function GRADUATION_GAS() external view returns (uint256);
    /// @notice The real UNB a curve holds when it sells out, before rounding; what a launch asks graduation about.
    function TERMINAL_UNB() external view returns (uint256);
    function IMPLEMENTATION() external view returns (address);
    /// @notice `route_coin.supply`, in base units.
    function SUPPLY() external view returns (uint256);
    /// @notice The coins held back for graduation, `supply · (1 − route_coin.curve_share)`.
    function HELD() external view returns (uint256);
    /// @notice `route_coin.virtual_unb`, in base units.
    function VIRTUAL_UNB() external view returns (uint256);
    /// @notice The virtual coin reserve, `HELD² / (SUPPLY − 2·HELD)`: the curve's last price is the pool's first.
    function VIRTUAL_COINS() external view returns (uint256);
    /// @notice `route_coin.trade_fee`, bps of each trade's UNB.
    function TRADE_FEE_BPS() external view returns (uint256);
    /// @notice `route_coin.snipe_start`, bps.
    function SNIPE_START_BPS() external view returns (uint256);
    /// @notice `route_coin.snipe_window`, seconds.
    function SNIPE_WINDOW() external view returns (uint256);
}

/// @title Graduation, as `RouteCoins` calls it (`coin.graduate`, `arc.v4-poolmanager`; built in the next stage)
interface ICoinGraduation {
    /// @notice Seeds `coin`'s full-range pool against UNB in Arc's v4 PoolManager with the `unbAmount` UNB and
    ///         `coinAmount` coins `RouteCoins` has just sent, at the curve's terminal price, and locks the position
    ///         for good. Only `RouteCoins` calls it; a revert leaves the coin `SoldOut` and retryable.
    function seed(address coin, uint256 unbAmount, uint256 coinAmount) external;

    /// @notice `coin.graduate`: anyone collects the position's fees for the coin's staked, checked holders.
    function collectFees(address coin) external;

    /// @notice A graduated coin's price in its pool, UNB per coin scaled by 1e18.
    function priceOf(address coin) external view returns (uint256);

    /// @notice ∫ price dt in seconds since the coin's pool was seeded, weighed as `IRouteCoins.observe` is.
    function observe(address coin) external view returns (uint256 cumulative);
}

/// @title What a graduated coin's pool offers beyond `ICoinGraduation`: trades, quotes, its price record and the
///        preflight the curve reads before it lets a coin launch or sell out
/// @notice `IRouteCoins.buy`/`sell` route a graduated coin here (`coin.fetch-buys`: "on the coin's curve, or in its pool
///         once graduated"). Anyone may also trade here directly, or through any v4 router.
interface ICoinGraduationPool is ICoinGraduation {
    event Seeded(
        address indexed coin,
        uint160 sqrtPriceX96,
        uint128 liquidity,
        uint256 unbSeeded,
        uint256 coinsSeeded,
        uint256 unbDust,
        uint256 coinDust
    );
    event FeesCollected(address indexed coin, uint256 unb, uint256 coins);
    event FeesPaid(address indexed coin, uint256 unb, uint256 coins);
    event FeesHeld(address indexed coin, uint256 unb, uint256 coins);
    event PoolBought(address indexed coin, address indexed buyer, address indexed to, uint256 unbIn, uint256 coinsOut);
    event PoolSold(address indexed coin, address indexed seller, address indexed to, uint256 coinsIn, uint256 unbOut);

    /// @notice Buys `coin` in its pool with exactly `unbIn` of the caller's UNB (approve this contract first), at least
    ///         `minCoins` to `to`, by `deadline` (CL-03). Reverts if the pool can't take all of `unbIn`, or if it would
    ///         buy nothing.
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        returns (uint256 coinsOut);

    /// @notice Sells exactly `coinsIn` of the caller's coins in the pool, at least `minUnbOut` UNB to `to`, by `deadline`.
    function sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        external
        returns (uint256 unbOut);

    /// @notice What `buy` of `unbIn` would pay now, to the unit; zero when it would revert (not seeded, partial fill).
    function quoteBuy(address coin, uint256 unbIn) external view returns (uint256 coinsOut);

    /// @notice What `sell` of `coinsIn` would pay now, to the unit; zero when it would revert.
    function quoteSell(address coin, uint256 coinsIn) external view returns (uint256 unbOut);

    /// @notice Anyone takes a sample of the pool's price for `observe` (as `V4UnbPool.poke` does for UNB's pool).
    function poke(address coin) external;

    /// @notice The checks `seed` makes before it touches the PoolManager: the price and full-range liquidity `seed`
    ///         would use for `unbAmount` UNB and `coinAmount` coins, or a revert naming what fails.
    function preflight(address coin, uint256 unbAmount, uint256 coinAmount)
        external
        view
        returns (uint160 sqrtPriceX96, uint128 liquidity);

    /// @notice `preflight` as a yes or no, for the curve to read at launch and on the filling buy.
    function seedable(address coin, uint256 unbAmount, uint256 coinAmount) external view returns (bool);

    /// @notice `coin`'s price record: `observe` up to `observedAt`, the value the seconds since count at, the last
    ///         sample, and when it was booked.
    function recordOf(address coin)
        external
        view
        returns (uint256 cumulative, uint256 held, uint256 sample, uint64 observedAt);
}

/// @title Staked coins, checks and holders' earnings (`coin.stake`, `coin.check`, `coin.holders-share`, `coin.claims`,
///        `rank.exit-delay`, `rank.counted-stake`)
/// @notice A wallet's stake in a coin is kept in lots, one per exit delay the wallet chose (`rank.exit-delay`), at most
///         `MAX_LOTS` per coin. Each lot unlocks after its own delay. Coins the fetch or a bounty stakes for a wallet go
///         into the lot of the wallet's own fetch delay, so they never lengthen or re-lock a lot the holder chose.
///         Coins staked this epoch are `pending` and earn from the next epoch (`coin.stake`). Earnings accrue through
///         one running sum per coin (and per currency) over the fixed supply, which holders pull (`coin.claims`).
///         Nothing takes coins, UNB or USDC from a wallet except at that wallet's own call: there is no slashing, bond,
///         court or reward for a report (`fraud.none`, `bond.none`).
interface ICoinStakes {
    /// @notice A wallet's lot in one coin: its exit delay, coins earning now, coins staked this epoch and earning from
    ///         `pendingFrom`, and coins asked back, returned at `readyAt`.
    struct Lot {
        uint64 delay;
        uint256 earning;
        uint256 pending;
        uint64 pendingFrom;
        uint256 unstaking;
        uint64 readyAt;
    }

    event Staked(address indexed coin, address indexed wallet, address indexed from, uint64 delay, uint256 amount);
    event UnstakeRequested(address indexed coin, address indexed wallet, uint64 delay, uint256 amount, uint64 readyAt);
    event Withdrawn(address indexed coin, address indexed wallet, uint64 delay, uint256 amount);
    event FetchDelaySet(address indexed wallet, uint64 delay);
    event Checked(bytes32 indexed entryId, address indexed wallet);
    event LineNoted(bytes32 indexed entryId, address indexed wallet, uint64 epoch, bool passed);
    event HoldersPaid(address indexed coin, uint256 usdc);
    event PoolFeesAdded(address indexed coin, uint256 unb, uint256 coins);
    event Claimed(address indexed coin, address indexed wallet, uint256 usdc, uint256 unb, uint256 coins);

    /// @notice `coin.stake`: stakes `amount` of the caller's coins in its lot of exit `delay` (seconds).
    function stake(address coin, uint256 amount, uint64 delay) external;

    /// @notice `coin.fetch-stakes`, `coin.bounty-launch`: the fetch or bounty contract stakes `amount` coins it holds
    ///         for `wallet`, in `wallet`'s fetch-delay lot. Only those two contracts. When the wallet already has
    ///         `MAX_LOTS` other lots it sends the coins to `wallet` unstaked and returns false, so a fetch never fails on
    ///         it.
    function stakeFor(address coin, address wallet, uint256 amount) external returns (bool staked);

    /// @notice The exit delay a fetch's or a bounty's stake for the caller uses (`coin.fetch-stakes`: "the exit delay
    ///         the payer's client names"); `DEFAULT_DELAY` (`route_coin.unstake_delay`) until set.
    function setFetchDelay(uint64 delay) external;

    /// @notice `coin.stake`, `rank.exit-delay`: asks `amount` back from the caller's lot of `delay`, newest coins first.
    ///         They stop earning at once and return after that lot's delay. Asking again restarts that lot's clock only.
    function requestUnstake(address coin, uint64 delay, uint256 amount) external;

    /// @notice Returns the caller's coins asked back from its lot of `delay`, once ready.
    function withdraw(address coin, uint64 delay) external returns (uint256 amount);

    /// @notice Settlement's hook for every claimed line on `entryId` paid by `payer` and served by `server`, of the
    ///         voucher's `epoch`. Only Settlement.
    ///         - `rank.counted-stake`: a counting passed line sets the payer's latest-passed flag, a failed line clears
    ///           it; a line of an earlier epoch than the one recorded changes nothing.
    ///         - `coin.check`, R4.33: a counting passed line served by another identity (`controllerOf`) checks the
    ///           payer, and checks the server when the server is the entry's credited contributor. Once per wallet and
    ///           entry, never lapsing.
    function noteLine(bytes32 entryId, address payer, address server, uint64 epoch, bool passed, bool counting) external;

    /// @notice A wallet marks its own latest call on `entryId` failed. It changes only the caller's own flag.
    function reportFailed(bytes32 entryId) external;

    /// @notice `coin.fetch-pays`: of `routeShare` USDC, takes from the caller the part of the staked, checked coins that
    ///         earn this epoch (`⌊routeShare · earning / SUPPLY⌋`) and adds it to the coin's running sum. The caller
    ///         buys with the rest. The caller's own money only.
    function payHolders(address coin, uint256 routeShare) external returns (uint256 toHolders);

    /// @notice `coin.graduate`: the graduation contract adds a pool's collected fees for the coin's staked, checked
    ///         holders, pulled from it (approve first). With nobody earning, they wait and are shared on a later call.
    ///         Only the graduation contract.
    function addPoolFees(address coin, uint256 unb, uint256 coins) external;

    /// @notice `coin.claims`: pays the caller what its stake in `coin` has earned. Never loops over holders.
    function claim(address coin) external returns (uint256 usdc, uint256 unb, uint256 coins);

    // Views a client ranks with (`rank.counted-stake`, `rank.exit-delay`, `rank.last-out`).
    function lotsOf(address coin, address wallet) external view returns (Lot[] memory);
    function checked(bytes32 entryId, address wallet) external view returns (bool);
    function latestPassed(bytes32 entryId, address wallet) external view returns (bool passed, uint64 epoch);
    /// @notice Coins staked in `coin` and not asked back, by anyone, checked or not.
    function totalStaked(address coin) external view returns (uint256);
    /// @notice Staked, checked coins of `coin` that earn this epoch: what `payHolders` pays over.
    function earningOf(address coin) external view returns (uint256);
    function owedOf(address coin, address wallet) external view returns (uint256 usdc, uint256 unb, uint256 coins);
    function fetchDelayOf(address wallet) external view returns (uint64);
    function DEFAULT_DELAY() external view returns (uint64);
    function MAX_LOTS() external view returns (uint256);
    // Wiring, which each contract deployed after this one checks names it.
    function COINS() external view returns (IRouteCoins);
    function USDC() external view returns (IERC20);
    function UNB() external view returns (IERC20);
    function SETTLEMENT() external view returns (ICoinSettlement);
    function FETCH() external view returns (address);
    function BOUNTIES() external view returns (address);
    function GRADUATION() external view returns (address);
    function SUPPLY() external view returns (uint256);
}

/// @title What a claimed line pays the route (`coin.fetch-pays`, `coin.fetch-buys`, `coin.fetch-stakes`, `coin.split`)
interface ICoinFetch {
    event LinePaid(bytes32 indexed entryId, address indexed payer, uint256 usdc, uint256 toHolders, uint256 coins);
    event BuyParked(address indexed coin, address indexed payer, uint256 usdc);
    event BuyCompleted(address indexed coin, address indexed payer, uint256 usdc, uint256 coins);
    event ContributorOwed(bytes32 indexed entryId, address indexed contributor, uint256 usdc);
    event ContributorPaid(address indexed contributor, uint256 usdc);

    /// @notice Settlement has sent `usdc`, the route's share of a claimed line, and calls this. It pays earlier stake
    ///         (`ICoinStakes.payHolders`), then swaps the rest to UNB on the pool's steady quote and buys the coin for
    ///         `payer`, staked for it. A swap or buy that can't run now parks the USDC for (coin, payer); an entry with
    ///         no coin, or a part too small to buy anything, is owed to the credited contributor (`coin.split`). It never
    ///         reverts on a pool's or a curve's state; it reverts `LowGas` when the claim can't give the buy its gas.
    ///         Only Settlement.
    function onLine(bytes32 entryId, address payer, uint256 usdc) external;

    /// @notice Anyone completes a parked buy for `payer`, ending staked for `payer`; the caller gets nothing.
    function completeBuy(address coin, address payer) external returns (uint256 coins);

    /// @notice Anyone records the coin's time-weighted price anchor, which the fetch's drift bound reads.
    function poke(address coin) external;

    /// @notice A credited contributor takes what `coin.split`'s fallback owes it (pull).
    function withdraw() external returns (uint256 usdc);

    function parked(address coin, address payer) external view returns (uint256 usdc);
    function owedOf(address contributor) external view returns (uint256 usdc);

    /// @notice The deployment this fetch is wired to, which Settlement's constructor checks, and the gas its buy gets.
    function SETTLEMENT() external view returns (ICoinSettlement);
    function COINS() external view returns (IRouteCoins);
    function STAKES() external view returns (ICoinStakes);
    function POOL() external view returns (IUnbPool);
    function USDC() external view returns (IERC20);
    function FETCH_GAS() external view returns (uint256);
}

/// @title Bounties as limit orders (`coin.bounty-launch`, `-confirm`, `-by-use`, `-limit`, `-no-slicing`)
interface ICoinBounties {
    /// @notice A bounty. `amount` is the UNB it still holds for buying; after its deadline, `reserved` of it is set aside
    ///         for release by use over `useUsdc`, the USDC its site's counting lines paid while it was open.
    struct Bounty {
        address poster;
        bytes32 site; // the domain hash Settlement's `entry` names (`open.coin-bounty-site`)
        uint256 amount;
        uint256 limitPrice; // most paid per coin, fees and tax included, UNB per coin × 1e18; zero: market
        uint64 postedAt;
        uint64 deadline;
        bool confirmed;
        bool settled;
        uint256 reserved;
        uint256 useUsdc;
    }

    event Posted(
        uint256 indexed id,
        address indexed poster,
        bytes32 indexed site,
        uint256 amount,
        uint256 limitPrice,
        uint64 deadline
    );
    event Released(uint256 indexed id, bytes32 indexed entryId, bool byUse, uint256 unbSpent, uint256 coins);
    event Settled(uint256 indexed id, uint256 useUsdc, uint256 reserved);
    event Refunded(uint256 indexed id, address indexed poster, uint256 amount);

    /// @notice `coin.bounty-launch`, `coin.bounty-limit`: posts `amount` of the caller's UNB for `site`.
    function post(bytes32 site, uint256 amount, uint256 limitPrice, uint64 deadline) external returns (uint256 id);

    /// @notice `coin.bounty-confirm`: the poster releases bounty `id` to `entryId` once its own paid call on it has
    ///         been claimed as a counting line after posting. Launches the coin or buys at market up to the limit, at
    ///         once (`coin.bounty-no-slicing`); `route_coin.bounty_lister_share` of the coins is staked for the credited
    ///         contributor and the rest for the poster. What does not fill is the poster's to take back. `deadline`
    ///         bounds when the buy may run (CL-03); the limit is its least.
    function confirm(uint256 id, bytes32 entryId, uint256 deadline) external;

    /// @notice `coin.bounty-by-use`, R4.33: Settlement reports a counting line on `entryId`, paid by `payer`, of `usdc`.
    ///         Only lines whose payer is another identity than the entry's contributor (`controllerOf`) count.
    function onCountingLine(bytes32 entryId, address payer, uint256 usdc) external;

    /// @notice After the deadline anyone fixes what an unconfirmed bounty releases by use: at most
    ///         `route_coin.bounty_use_cap` of the USDC its site's counting lines paid, in UNB at the pool's steady quote,
    ///         and never more than the bounty. The rest becomes the poster's to take back.
    function settle(uint256 id) external;

    /// @notice `coin.bounty-by-use`: after `settle`, anyone releases `entryId`'s share of bounty `id`, in proportion to
    ///         the USDC its counting lines paid while the bounty was open. Once per entry. What does not fill at the
    ///         limit is the poster's.
    function releaseByUse(uint256 id, bytes32 entryId) external returns (uint256 coins);

    /// @notice The poster takes back what is its own: what a confirmation did not fill, and after settlement what
    ///         nobody's use reserved (pull).
    function refund(uint256 id) external returns (uint256 amount);

    function bountyOf(uint256 id) external view returns (Bounty memory);
    function refundableOf(uint256 id) external view returns (uint256);

    /// @notice The deployment these bounties are wired to, which Settlement's constructor checks.
    function SETTLEMENT() external view returns (ICoinSettlement);
    function COINS() external view returns (IRouteCoins);
    function STAKES() external view returns (ICoinStakes);
    function POOL() external view returns (IUnbPool);
}
