// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
// v4-core, MIT files only, and only MIT files in their own imports (each file's SPDX line; lib/v4-core/UPSTREAM).
// Nothing BUSL-1.1 is in this file's import closure: v4's StateLibrary is not used because it imports Position.sol.
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {IUnlockCallback} from "@uniswap/v4-core/src/interfaces/callback/IUnlockCallback.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {PoolId, PoolIdLibrary} from "@uniswap/v4-core/src/types/PoolId.sol";
import {Currency} from "@uniswap/v4-core/src/types/Currency.sol";
import {BalanceDelta, BalanceDeltaLibrary} from "@uniswap/v4-core/src/types/BalanceDelta.sol";
import {ModifyLiquidityParams, SwapParams} from "@uniswap/v4-core/src/types/PoolOperation.sol";
import {TickMath} from "@uniswap/v4-core/src/libraries/TickMath.sol";
import {FullMath} from "@uniswap/v4-core/src/libraries/FullMath.sol";
import {SwapMath} from "@uniswap/v4-core/src/libraries/SwapMath.sol";
import {BitMath} from "@uniswap/v4-core/src/libraries/BitMath.sol";
import {ProtocolFeeLibrary} from "@uniswap/v4-core/src/libraries/ProtocolFeeLibrary.sol";
// Clank, MIT, byte for byte (lib/clank/UPSTREAM): the square-root price of a reserve ratio.
import {ClankMigrationMath} from "../../lib/clank/contracts/libraries/ClankMigrationMath.sol";
import {ICoinGraduation, ICoinStakes, IRouteCoins} from "./ICoins.sol";
import {CoinInitGuardHook} from "./CoinInitGuardHook.sol";

/// @title A v4 PoolManager's pool state, read through `extsload`
/// @notice The reads graduation needs: a pool's `slot0`, its active liquidity, its tick bitmap, a tick's net liquidity
///         and a position's liquidity. The slots are v4-core's `Pool.State` under `PoolManager._pools` (storage slot 6),
///         laid out as v4's own MIT `StateLibrary` reads them. That library is not imported because it imports
///         `Position.sol`, which is BUSL-1.1; tests check these reads against it.
library CoinPoolReads {
    bytes32 internal constant POOLS_SLOT = bytes32(uint256(6));
    uint256 internal constant LIQUIDITY_OFFSET = 3;
    uint256 internal constant TICKS_OFFSET = 4;
    uint256 internal constant TICK_BITMAP_OFFSET = 5;
    uint256 internal constant POSITIONS_OFFSET = 6;

    function getSlot0(IPoolManager manager, PoolId id)
        internal
        view
        returns (uint160 sqrtPriceX96, int24 tick, uint24 protocolFee, uint24 lpFee)
    {
        bytes32 data = manager.extsload(_state(id));
        assembly ("memory-safe") {
            sqrtPriceX96 := and(data, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF)
            tick := signextend(2, shr(160, data))
            protocolFee := and(shr(184, data), 0xFFFFFF)
            lpFee := and(shr(208, data), 0xFFFFFF)
        }
    }

    function getLiquidity(IPoolManager manager, PoolId id) internal view returns (uint128) {
        return uint128(uint256(manager.extsload(bytes32(uint256(_state(id)) + LIQUIDITY_OFFSET))));
    }

    function getTickBitmap(IPoolManager manager, PoolId id, int16 word) internal view returns (uint256) {
        bytes32 mapping_ = bytes32(uint256(_state(id)) + TICK_BITMAP_OFFSET);
        return uint256(manager.extsload(keccak256(abi.encodePacked(int256(word), mapping_))));
    }

    function getTickLiquidityNet(IPoolManager manager, PoolId id, int24 tick) internal view returns (int128 net) {
        bytes32 mapping_ = bytes32(uint256(_state(id)) + TICKS_OFFSET);
        bytes32 value = manager.extsload(keccak256(abi.encodePacked(int256(tick), mapping_)));
        assembly ("memory-safe") {
            net := sar(128, value)
        }
    }

    function getPositionLiquidity(IPoolManager manager, PoolId id, bytes32 positionId) internal view returns (uint128) {
        bytes32 mapping_ = bytes32(uint256(_state(id)) + POSITIONS_OFFSET);
        return uint128(uint256(manager.extsload(keccak256(abi.encodePacked(positionId, mapping_)))));
    }

    function _state(PoolId id) private pure returns (bytes32) {
        return keccak256(abi.encodePacked(PoolId.unwrap(id), POOLS_SLOT));
    }
}

/// @title What a graduated coin's pool offers beyond `ICoinGraduation`: trades, quotes, its price record and the
///        preflight the curve can read
/// @notice `IRouteCoins.buy`/`sell` are to route a graduated coin here (`coin.fetch-buys`: "on the coin's curve, or in
///         its pool once graduated"); `ICoinGraduation` (in `ICoins.sol`) does not name these yet.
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

    /// @notice `preflight` as a yes or no, for the curve to read on a buy.
    function seedable(address coin, uint256 unbAmount, uint256 coinAmount) external view returns (bool);
}

/// @title Graduation: a sold-out curve becomes a full-range Uniswap v4 pool whose liquidity is locked for good
///        (`coin.graduate`, `arc.v4-poolmanager`, `build.clank`, brief Part 3 items 2, 5, 6, 8, 9)
/// @notice When a coin's curve sells out, `RouteCoins` sends this contract the curve's real UNB and the held-back coins
///         and calls `seed`. `seed` opens the coin's pool against UNB in the PoolManager at the curve's last price
///         (the effective reserves the curve traded at, `ClankMigrationMath.sqrtPriceX96`), so the pool's first price is
///         the curve's last and nothing can be gained between them, and adds the whole of both as one full-range
///         position that this contract owns in the PoolManager.
///
///         The position is locked by construction: the PoolManager lets only a position's owner change it, and the
///         only `modifyLiquidity` calls this contract can make add the seeded liquidity once or add zero (which
///         collects fees). There is no function, role, owner, upgrade, delegatecall, approval of the position or
///         arbitrary call that could remove it; no NFT exists to transfer (brief Part 3 item 9's simpler option).
///
///         Anyone may collect the position's fees (`collectFees`); they go only to the coin's staked, checked holders
///         through `ICoinStakes.addPoolFees`, which pulls them. If that call fails, the fees wait here for that coin and
///         go with the next collection: a failing recipient never blocks collection and never loses a fee.
///
///         After graduation anyone can trade the coin here (`buy`/`sell`, with a minimum and a deadline) or through any
///         v4 router: the pool is an ordinary v4 pool whose hook does nothing but guard its opening
///         (`CoinInitGuardHook`).
/// @dev No owner, admin, pause, upgrade or oracle. Every number is a constructor immutable; the PoolManager, the curve
///      and the stakes contract are named at construction, never hard-coded. Reserves of coins and UNB held here are
///      never read as anyone's from a balance: fees waiting for the stakes contract are counted, and anything else held
///      (seeding dust, donations) is nobody's and stays put.
contract CoinGraduation is ICoinGraduationPool, IUnlockCallback, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;
    using BalanceDeltaLibrary for BalanceDelta;
    using CoinPoolReads for IPoolManager;
    using PoolIdLibrary for PoolKey;
    using ProtocolFeeLibrary for uint24;

    /// @notice A deployment's addresses and numbers.
    /// @param lpFee the pool's static LP fee in pips (10_000 = 1%: v4's 1% tier, the model's `POOL_FEE`).
    /// @param tickSpacing the pool's tick spacing (200 goes with the 1% tier).
    /// @param observeStepBps the most one stretch of `observe` may step from the one before (`Twap.STEP_BPS`, 1%).
    /// @param hookSalt the CREATE2 salt, mined by the deploy, that puts `CoinInitGuardHook` at an address carrying
    ///        exactly its permission bit when this contract deploys it.
    struct Config {
        IPoolManager poolManager;
        IRouteCoins routeCoins;
        ICoinStakes stakes;
        uint24 lpFee;
        int24 tickSpacing;
        uint256 observeStepBps;
        bytes32 hookSalt;
    }

    /// @dev A coin's graduated pool, as this contract keeps it. `liquidity` is what `seed` added and never changes.
    ///      `cumulative` is ∫ price dt up to `observedAt`; `held` is the value of the last stretch and `sample` the
    ///      last price seen. `parkedUnb`/`parkedCoins` are fees the stakes contract has not taken yet.
    struct Pool {
        uint128 liquidity;
        uint64 seededAt;
        uint64 observedAt;
        uint256 cumulative;
        uint256 held;
        uint256 sample;
        uint256 parkedUnb;
        uint256 parkedCoins;
    }

    enum Op {
        Seed,
        Collect,
        Buy,
        Sell
    }

    uint256 private constant BPS = 10_000;
    uint256 private constant PRICE_SCALE = 1e18;
    uint256 private constant Q96 = 1 << 96;
    /// @dev v4's `LPFeeLibrary.MAX_LP_FEE` (100%); the dynamic-fee flag (0x800000) is above it, so it is refused too.
    uint24 private constant MAX_LP_FEE = 1_000_000;
    /// @dev The position's salt in the PoolManager: one full-range position per coin pool, owned by this contract.
    bytes32 private constant POSITION_SALT = bytes32(0);

    IPoolManager public immutable POOL_MANAGER;
    address public immutable ROUTE_COINS;
    ICoinStakes public immutable STAKES;
    address public immutable UNB;
    CoinInitGuardHook public immutable HOOK;
    uint24 public immutable LP_FEE;
    int24 public immutable TICK_SPACING;
    int24 public immutable TICK_LOWER;
    int24 public immutable TICK_UPPER;
    /// @notice v4's per-tick liquidity cap at `TICK_SPACING`: a full-range position above it can't be added.
    uint128 public immutable MAX_LIQUIDITY_PER_TICK;
    /// @notice The curve's virtual reserves (`RouteCoins.VIRTUAL_UNB`, `VIRTUAL_COINS`): the last price is read from them.
    uint256 public immutable VIRTUAL_UNB;
    uint256 public immutable VIRTUAL_COINS;
    uint256 public immutable OBSERVE_STEP_BPS;

    mapping(address coin => Pool) private _pools;
    /// @dev Σ `parkedUnb` over every coin: the UNB held here that is owed to the stakes contract.
    uint256 private _parkedUnbTotal;
    /// @dev Set only while this contract's own `unlock` runs: the PoolManager's callback is answered only then.
    bool private transient _unlocking;

    error ZeroAddress();
    error NoCode(address account);
    error NotWired(address named);
    error BadConfig();
    error NotRouteCoins();
    error NotPoolManager();
    error NotUnlocking();
    error AlreadySeeded(address coin);
    error NotSeeded(address coin);
    error BadCoin(address coin);
    error ZeroAmount();
    error AmountTooLarge(uint256 amount);
    error NotReceived(address token, uint256 needed, uint256 held);
    error PriceOutOfBounds(uint160 sqrtPriceX96);
    error PriceOutOfRange(uint160 sqrtPriceX96);
    error NoLiquidity();
    error LiquidityAboveTickCap(uint256 liquidity, uint128 cap);
    error PoolInitialised(address coin);
    error PastDeadline();
    error Slippage(uint256 got, uint256 least);
    error NothingOut();
    error PartialFill(uint256 taken, uint256 asked);
    error Unsettled(uint256 paid, uint256 owed);

    /// @dev `RouteCoins` must already name this contract as its `GRADUATION` (deploy it at the address `RouteCoins` was
    ///      given), and the stakes contract must exist. Deploys the hook at `cfg.hookSalt`; a salt that doesn't give the
    ///      hook's address exactly its permission bit reverts. Then checks, for both orderings of the coin and UNB,
    ///      that the reserves every curve of this deployment sells out at can seed a pool, so no coin can sell out into
    ///      a graduation that can never succeed on its numbers.
    constructor(Config memory cfg) {
        if (
            address(cfg.poolManager) == address(0) || address(cfg.routeCoins) == address(0)
                || address(cfg.stakes) == address(0)
        ) revert ZeroAddress();
        if (address(cfg.poolManager).code.length == 0) revert NoCode(address(cfg.poolManager));
        if (address(cfg.routeCoins).code.length == 0) revert NoCode(address(cfg.routeCoins));
        if (address(cfg.stakes).code.length == 0) revert NoCode(address(cfg.stakes));
        // A PoolManager answers `extsload`; an address that doesn't is refused here rather than at every seed.
        cfg.poolManager.extsload(bytes32(0));
        if (address(cfg.routeCoins.GRADUATION()) != address(this)) {
            revert NotWired(address(cfg.routeCoins.GRADUATION()));
        }
        if (cfg.lpFee >= MAX_LP_FEE) revert BadConfig();
        if (cfg.tickSpacing < TickMath.MIN_TICK_SPACING || cfg.tickSpacing > TickMath.MAX_TICK_SPACING) {
            revert BadConfig();
        }
        if (cfg.observeStepBps == 0 || cfg.observeStepBps > BPS) revert BadConfig();

        POOL_MANAGER = cfg.poolManager;
        ROUTE_COINS = address(cfg.routeCoins);
        STAKES = cfg.stakes;
        UNB = cfg.routeCoins.UNB();
        LP_FEE = cfg.lpFee;
        TICK_SPACING = cfg.tickSpacing;
        TICK_LOWER = TickMath.minUsableTick(cfg.tickSpacing);
        TICK_UPPER = TickMath.maxUsableTick(cfg.tickSpacing);
        MAX_LIQUIDITY_PER_TICK = _maxLiquidityPerTick(cfg.tickSpacing);
        VIRTUAL_UNB = cfg.routeCoins.VIRTUAL_UNB();
        VIRTUAL_COINS = cfg.routeCoins.VIRTUAL_COINS();
        OBSERVE_STEP_BPS = cfg.observeStepBps;
        HOOK = new CoinInitGuardHook{salt: cfg.hookSalt}(address(cfg.poolManager));

        (uint256 unbEnd, uint256 coinsEnd) =
            _terminal(cfg.routeCoins.SUPPLY(), cfg.routeCoins.HELD(), VIRTUAL_UNB, VIRTUAL_COINS);
        _terms(true, unbEnd, coinsEnd);
        _terms(false, unbEnd, coinsEnd);
    }

    // ─────────────────────────────────────────────────────────────── graduation

    /// @inheritdoc ICoinGraduation
    /// @dev `RouteCoins` has just sent `unbAmount` UNB and `coinAmount` coins. Opens the pool at the curve's last price,
    ///      adds both as one full-range position owned here, and starts the price record. What the position can't take
    ///      at that price (a few units of rounding) stays here, nobody's, as Clank's locker keeps its token dust.
    function seed(address coin, uint256 unbAmount, uint256 coinAmount) external nonReentrant {
        if (msg.sender != ROUTE_COINS) revert NotRouteCoins();
        Pool storage p = _pools[coin];
        if (p.liquidity != 0) revert AlreadySeeded(coin);
        // The amounts arrived. Fees waiting for the stakes contract are never counted as seed.
        _checkHeld(UNB, _parkedUnbTotal + unbAmount);
        _checkHeld(coin, coinAmount);
        (uint160 sqrtP, uint128 liquidity) = preflight(coin, unbAmount, coinAmount);

        uint64 now_ = uint64(block.timestamp);
        uint256 price = _priceAt(coin, sqrtP);
        (p.liquidity, p.seededAt, p.observedAt, p.held, p.sample) = (liquidity, now_, now_, price, price);

        POOL_MANAGER.initialize(keyOf(coin), sqrtP);
        (uint256 unbIn, uint256 coinsIn) = abi.decode(
            _unlock(abi.encode(Op.Seed, coin, address(0), address(0), uint256(liquidity))), (uint256, uint256)
        );
        // Checked: the position never takes more than it was given (a shortfall would have been paid from fees).
        emit Seeded(coin, sqrtP, liquidity, unbIn, coinsIn, unbAmount - unbIn, coinAmount - coinsIn);
    }

    /// @inheritdoc ICoinGraduation
    /// @dev Takes the position's fees out of the PoolManager (a zero-liquidity change) and has the stakes contract pull
    ///      them with any that waited from earlier collections. Anyone may call; it pays the caller nothing.
    function collectFees(address coin) external nonReentrant {
        Pool storage p = _seeded(coin);
        _sample(coin, p);
        (uint256 unbFees, uint256 coinFees) =
            abi.decode(_unlock(abi.encode(Op.Collect, coin, address(0), address(0), uint256(0))), (uint256, uint256));
        emit FeesCollected(coin, unbFees, coinFees);
        _payStakes(coin, p, unbFees, coinFees);
    }

    // ─────────────────────────────────────────────────────────────── trading a graduated coin

    /// @inheritdoc ICoinGraduationPool
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        nonReentrant
        returns (uint256 coinsOut)
    {
        Pool storage p = _tradable(coin, unbIn, deadline, to);
        _sample(coin, p);
        coinsOut = abi.decode(_unlock(abi.encode(Op.Buy, coin, msg.sender, to, unbIn)), (uint256));
        if (coinsOut == 0) revert NothingOut();
        if (coinsOut < minCoins) revert Slippage(coinsOut, minCoins);
        _sample(coin, p);
        emit PoolBought(coin, msg.sender, to, unbIn, coinsOut);
    }

    /// @inheritdoc ICoinGraduationPool
    function sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        external
        nonReentrant
        returns (uint256 unbOut)
    {
        Pool storage p = _tradable(coin, coinsIn, deadline, to);
        _sample(coin, p);
        unbOut = abi.decode(_unlock(abi.encode(Op.Sell, coin, msg.sender, to, coinsIn)), (uint256));
        if (unbOut == 0) revert NothingOut();
        if (unbOut < minUnbOut) revert Slippage(unbOut, minUnbOut);
        _sample(coin, p);
        emit PoolSold(coin, msg.sender, to, coinsIn, unbOut);
    }

    /// @inheritdoc ICoinGraduationPool
    function poke(address coin) external nonReentrant {
        _sample(coin, _seeded(coin));
    }

    // ─────────────────────────────────────────────────────────────── the PoolManager's callback

    /// @notice The PoolManager's call back into this contract's own `unlock`. Answers only the PoolManager, and only
    ///         while this contract's `unlock` is running (a transient flag it sets and this clears first), so the data
    ///         is always what this contract encoded. Each branch only reads and calls out: the state it depends on was
    ///         written before `unlock`.
    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        if (msg.sender != address(POOL_MANAGER)) revert NotPoolManager();
        if (!_unlocking) revert NotUnlocking();
        _unlocking = false;
        (Op op, address coin, address payer, address to, uint256 amount) =
            abi.decode(data, (Op, address, address, address, uint256));
        PoolKey memory key = keyOf(coin);
        if (op == Op.Seed) return _seedInPool(key, amount);
        if (op == Op.Collect) return _collectInPool(key, coin);
        return _swapInPool(key, coin, op == Op.Buy, payer, to, amount);
    }

    function _seedInPool(PoolKey memory key, uint256 liquidity) private returns (bytes memory) {
        (BalanceDelta delta,) = POOL_MANAGER.modifyLiquidity(
            key, ModifyLiquidityParams(TICK_LOWER, TICK_UPPER, int256(liquidity), POSITION_SALT), ""
        );
        // A fresh position owes both currencies and has no fees: both deltas are negative.
        uint256 owed0 = uint256(uint128(-delta.amount0()));
        uint256 owed1 = uint256(uint128(-delta.amount1()));
        _pay(key.currency0, address(this), owed0);
        _pay(key.currency1, address(this), owed1);
        return Currency.unwrap(key.currency0) == UNB ? abi.encode(owed0, owed1) : abi.encode(owed1, owed0);
    }

    function _collectInPool(PoolKey memory key, address coin) private returns (bytes memory) {
        // Zero liquidity change: the PoolManager pays out the position's fees and nothing of its principal.
        (BalanceDelta delta,) =
            POOL_MANAGER.modifyLiquidity(key, ModifyLiquidityParams(TICK_LOWER, TICK_UPPER, 0, POSITION_SALT), "");
        uint256 fees0 = uint256(uint128(delta.amount0()));
        uint256 fees1 = uint256(uint128(delta.amount1()));
        if (fees0 != 0) POOL_MANAGER.take(key.currency0, address(this), fees0);
        if (fees1 != 0) POOL_MANAGER.take(key.currency1, address(this), fees1);
        return Currency.unwrap(key.currency0) == coin ? abi.encode(fees1, fees0) : abi.encode(fees0, fees1);
    }

    /// @dev Exact in: the pool must take all of `amountIn`, paid straight from `payer` (the caller of `buy`/`sell`) to
    ///      the PoolManager, and the output goes straight to `to`. Nothing stays here.
    function _swapInPool(PoolKey memory key, address coin, bool buyCoin, address payer, address to, uint256 amountIn)
        private
        returns (bytes memory)
    {
        bool zeroForOne = buyCoin == (UNB < coin);
        BalanceDelta d = POOL_MANAGER.swap(
            key,
            SwapParams(
                zeroForOne, -int256(amountIn), zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1
            ),
            ""
        );
        (int128 dIn, int128 dOut) = zeroForOne ? (d.amount0(), d.amount1()) : (d.amount1(), d.amount0());
        uint256 taken = uint256(uint128(-dIn));
        if (taken != amountIn) revert PartialFill(taken, amountIn);
        uint256 out = uint256(uint128(dOut));
        (Currency cIn, Currency cOut) = zeroForOne ? (key.currency0, key.currency1) : (key.currency1, key.currency0);
        _pay(cIn, payer, amountIn);
        if (out != 0) POOL_MANAGER.take(cOut, to, out);
        return abi.encode(out);
    }

    // ─────────────────────────────────────────────────────────────── views

    /// @notice `coin`'s pool key: the coin against UNB, `LP_FEE`, `TICK_SPACING`, guarded by `HOOK`.
    function keyOf(address coin) public view returns (PoolKey memory) {
        (address c0, address c1) = coin < UNB ? (coin, UNB) : (UNB, coin);
        return PoolKey(Currency.wrap(c0), Currency.wrap(c1), LP_FEE, TICK_SPACING, IHooks(address(HOOK)));
    }

    function poolIdOf(address coin) public view returns (PoolId) {
        return keyOf(coin).toId();
    }

    /// @notice The locked position's id in the PoolManager: owner this contract, full range, salt zero (v4's
    ///         `keccak256(abi.encodePacked(owner, tickLower, tickUpper, salt))`).
    function positionId() public view returns (bytes32) {
        return keccak256(abi.encodePacked(address(this), TICK_LOWER, TICK_UPPER, POSITION_SALT));
    }

    /// @notice The locked position's liquidity as the PoolManager holds it now; equal to `seededLiquidityOf` for ever.
    function liquidityOf(address coin) external view returns (uint128) {
        return POOL_MANAGER.getPositionLiquidity(poolIdOf(coin), positionId());
    }

    /// @notice The liquidity `seed` added for `coin` (zero before graduation) and when.
    function seededOf(address coin) external view returns (uint128 liquidity, uint64 seededAt) {
        Pool storage p = _pools[coin];
        return (p.liquidity, p.seededAt);
    }

    /// @notice `coin`'s price record: `observe` up to `observedAt`, the value the seconds since then count at, the last
    ///         sample, and when it was booked. A node pokes when `observedAt` grows old, as it does for UNB's pool.
    function recordOf(address coin)
        external
        view
        returns (uint256 cumulative, uint256 held, uint256 sample, uint64 observedAt)
    {
        Pool storage p = _pools[coin];
        return (p.cumulative, p.held, p.sample, p.observedAt);
    }

    /// @notice Fees collected for `coin` that the stakes contract has not taken yet; they go with the next collection.
    function parkedOf(address coin) external view returns (uint256 unb, uint256 coins) {
        Pool storage p = _pools[coin];
        return (p.parkedUnb, p.parkedCoins);
    }

    /// @inheritdoc ICoinGraduation
    function priceOf(address coin) public view returns (uint256) {
        if (_pools[coin].liquidity == 0) return 0;
        (uint160 sqrtP,,,) = POOL_MANAGER.getSlot0(poolIdOf(coin));
        return _priceAt(coin, sqrtP);
    }

    /// @inheritdoc ICoinGraduation
    /// @dev ∫ price dt in seconds since `seed`, from samples (this contract's own trades and collections, and anyone's
    ///      `poke`), after `Twap`'s rule for an adapter's samples: the seconds after a sample count at whichever of that
    ///      sample and the one before it is nearer what the seconds before them counted at, stepping at most
    ///      `OBSERVE_STEP_BPS` from it. A price pushed and let go between two samples, or seen by one sample alone,
    ///      never counts; a push held across samples moves it 1% a sample. Unlike `Twap`, a stretch's value is fixed at
    ///      its first sample, so what `observe` shows is never revised: it never decreases, and a client's
    ///      time-weighted price over `[a, b]` is `(observe at b − observe at a) / (b − a)` from any two reads.
    function observe(address coin) external view returns (uint256) {
        Pool storage p = _pools[coin];
        if (p.liquidity == 0) return 0;
        return p.cumulative + p.held * (block.timestamp - p.observedAt);
    }

    /// @inheritdoc ICoinGraduationPool
    function quoteBuy(address coin, uint256 unbIn) external view returns (uint256) {
        return _quote(coin, true, unbIn);
    }

    /// @inheritdoc ICoinGraduationPool
    function quoteSell(address coin, uint256 coinsIn) external view returns (uint256) {
        return _quote(coin, false, coinsIn);
    }

    /// @inheritdoc ICoinGraduationPool
    function preflight(address coin, uint256 unbAmount, uint256 coinAmount)
        public
        view
        returns (uint160 sqrtPriceX96, uint128 liquidity)
    {
        if (coin == address(0) || coin == UNB) revert BadCoin(coin);
        (sqrtPriceX96, liquidity) = _terms(coin < UNB, unbAmount, coinAmount);
        (uint160 now_,,,) = POOL_MANAGER.getSlot0(poolIdOf(coin));
        if (now_ != 0) revert PoolInitialised(coin);
    }

    /// @inheritdoc ICoinGraduationPool
    function seedable(address coin, uint256 unbAmount, uint256 coinAmount) external view returns (bool) {
        try this.preflight(coin, unbAmount, coinAmount) returns (uint160, uint128) {
            return true;
        } catch {
            return false;
        }
    }

    /// @notice The reserves a curve of this deployment holds when it sells out, before rounding drift: UNB
    ///         `⌈VIRTUAL_UNB·(SUPPLY + VIRTUAL_COINS) / (HELD + VIRTUAL_COINS)⌉ − VIRTUAL_UNB` and `HELD` coins.
    function terminalReserves() external view returns (uint256 unb, uint256 coins) {
        IRouteCoins rc = IRouteCoins(ROUTE_COINS);
        return _terminal(rc.SUPPLY(), rc.HELD(), VIRTUAL_UNB, VIRTUAL_COINS);
    }

    // ─────────────────────────────────────────────────────────────── internals

    /// @dev The price and full-range liquidity for seeding `unbAmount` and `coinAmount`, or a revert. The price is the
    ///      curve's last: its effective reserves, real plus virtual, so the curve's marginal price as it sold out.
    function _terms(bool coinIs0, uint256 unbAmount, uint256 coinAmount)
        private
        view
        returns (uint160 sqrtP, uint128 liquidity)
    {
        if (unbAmount == 0 || coinAmount == 0) revert ZeroAmount();
        uint256 cap = uint256(uint128(type(int128).max));
        if (unbAmount > cap) revert AmountTooLarge(unbAmount);
        if (coinAmount > cap) revert AmountTooLarge(coinAmount);
        uint256 unbEff = unbAmount + VIRTUAL_UNB;
        uint256 coinEff = coinAmount + VIRTUAL_COINS;
        sqrtP = coinIs0
            ? ClankMigrationMath.sqrtPriceX96(coinEff, unbEff)
            : ClankMigrationMath.sqrtPriceX96(unbEff, coinEff);
        if (sqrtP < TickMath.MIN_SQRT_PRICE || sqrtP >= TickMath.MAX_SQRT_PRICE) revert PriceOutOfBounds(sqrtP);
        uint160 sa = TickMath.getSqrtPriceAtTick(TICK_LOWER);
        uint160 sb = TickMath.getSqrtPriceAtTick(TICK_UPPER);
        // Strictly inside the range, so the position is live and takes both sides.
        if (sqrtP <= sa || sqrtP >= sb) revert PriceOutOfRange(sqrtP);
        (uint256 a0, uint256 a1) = coinIs0 ? (coinAmount, unbAmount) : (unbAmount, coinAmount);
        // The most liquidity each side pays for at `sqrtP`, rounded down, so v4's rounded-up amounts never exceed it.
        uint256 l0 = FullMath.mulDiv(a0, FullMath.mulDiv(sqrtP, sb, Q96), sb - sqrtP);
        uint256 l1 = FullMath.mulDiv(a1, Q96, sqrtP - sa);
        uint256 l = l0 < l1 ? l0 : l1;
        if (l == 0) revert NoLiquidity();
        if (l > MAX_LIQUIDITY_PER_TICK) revert LiquidityAboveTickCap(l, MAX_LIQUIDITY_PER_TICK);
        liquidity = uint128(l);
    }

    function _terminal(uint256 supply, uint256 held, uint256 vUnb, uint256 vCoins)
        private
        pure
        returns (uint256 unb, uint256 coins)
    {
        unb = FullMath.mulDivRoundingUp(vUnb, supply + vCoins, held + vCoins) - vUnb;
        coins = held;
    }

    /// @dev v4's per-tick liquidity cap (`Pool.tickSpacingToMaxLiquidityPerTick`, whose file is BUSL-1.1 and not
    ///      imported): `type(uint128).max` over the number of usable ticks at `spacing`. A test checks it equals v4's.
    function _maxLiquidityPerTick(int24 spacing) private pure returns (uint128) {
        int24 minTick = TickMath.MIN_TICK / spacing;
        if (TickMath.MIN_TICK % spacing != 0) minTick--;
        int24 maxTick = TickMath.MAX_TICK / spacing;
        uint256 numTicks = uint256(int256(maxTick) - int256(minTick)) + 1;
        return uint128(type(uint128).max / numTicks);
    }

    /// @dev UNB per coin, scaled by 1e18, at a square-root price of currency1 in currency0.
    function _priceAt(address coin, uint160 sqrtP) private view returns (uint256) {
        if (sqrtP == 0) return 0;
        if (coin < UNB) return FullMath.mulDiv(FullMath.mulDiv(sqrtP, sqrtP, Q96), PRICE_SCALE, Q96);
        return FullMath.mulDiv(FullMath.mulDiv(PRICE_SCALE, Q96, sqrtP), Q96, sqrtP);
    }

    /// @dev One sample of the pool's price (see `observe`). The first sample at a later timestamp books the seconds
    ///      since the last at `held`, exactly what `observe` showed for them, then sets the value of the seconds to come:
    ///      whichever of this sample and the last one before it is nearer `held`, at most `OBSERVE_STEP_BPS` away.
    ///      Later samples at the same timestamp only replace `sample`, so repeating them moves nothing.
    function _sample(address coin, Pool storage p) private {
        uint256 spot = priceOf(coin);
        uint64 now_ = uint64(block.timestamp);
        if (now_ > p.observedAt) {
            uint256 h = p.held;
            p.cumulative += h * (now_ - p.observedAt);
            p.observedAt = now_;
            uint256 v = _dist(spot, h) < _dist(p.sample, h) ? spot : p.sample;
            uint256 step = h * OBSERVE_STEP_BPS / BPS;
            if (step == 0) step = 1;
            if (v > h + step) v = h + step;
            else if (v + step < h) v = h - step;
            p.held = v;
        }
        p.sample = spot;
    }

    /// @dev The stakes contract pulls `unbFees`, `coinFees` and whatever waited. If the call fails, or pulls less than
    ///      it was allowed, the rest waits here for this coin.
    function _payStakes(address coin, Pool storage p, uint256 unbFees, uint256 coinFees) private {
        uint256 unbOut = p.parkedUnb + unbFees;
        uint256 coinsOut = p.parkedCoins + coinFees;
        _parkedUnbTotal -= p.parkedUnb;
        (p.parkedUnb, p.parkedCoins) = (0, 0);
        address stakes = address(STAKES);
        IERC20(UNB).forceApprove(stakes, unbOut);
        IERC20(coin).forceApprove(stakes, coinsOut);
        try STAKES.addPoolFees(coin, unbOut, coinsOut) {
            uint256 unbLeft = IERC20(UNB).allowance(address(this), stakes);
            uint256 coinsLeft = IERC20(coin).allowance(address(this), stakes);
            if (unbLeft != 0 || coinsLeft != 0) _park(coin, p, unbLeft, coinsLeft);
            emit FeesPaid(coin, unbOut - unbLeft, coinsOut - coinsLeft);
        } catch {
            _park(coin, p, unbOut, coinsOut);
        }
        IERC20(UNB).forceApprove(stakes, 0);
        IERC20(coin).forceApprove(stakes, 0);
    }

    function _park(address coin, Pool storage p, uint256 unb, uint256 coins) private {
        p.parkedUnb += unb;
        p.parkedCoins += coins;
        _parkedUnbTotal += unb;
        emit FeesHeld(coin, unb, coins);
    }

    /// @dev Pays the PoolManager `amount` of `currency` from `payer` and checks it was credited in full, so a token
    ///      that delivers less than it is asked is refused here, whatever the PoolManager does after.
    function _pay(Currency currency, address payer, uint256 amount) private {
        if (amount == 0) return;
        POOL_MANAGER.sync(currency);
        IERC20 token = IERC20(Currency.unwrap(currency));
        if (payer == address(this)) token.safeTransfer(address(POOL_MANAGER), amount);
        else token.safeTransferFrom(payer, address(POOL_MANAGER), amount);
        uint256 paid = POOL_MANAGER.settle();
        if (paid != amount) revert Unsettled(paid, amount);
    }

    function _unlock(bytes memory data) private returns (bytes memory result) {
        _unlocking = true;
        result = POOL_MANAGER.unlock(data);
        _unlocking = false;
    }

    function _checkHeld(address token, uint256 needed) private view {
        uint256 held = IERC20(token).balanceOf(address(this));
        if (held < needed) revert NotReceived(token, needed, held);
    }

    function _seeded(address coin) private view returns (Pool storage p) {
        p = _pools[coin];
        if (p.liquidity == 0) revert NotSeeded(coin);
    }

    function _tradable(address coin, uint256 amountIn, uint256 deadline, address to)
        private
        view
        returns (Pool storage)
    {
        if (block.timestamp > deadline) revert PastDeadline();
        if (to == address(0)) revert ZeroAddress();
        if (amountIn == 0) revert ZeroAmount();
        if (amountIn > uint256(uint128(type(int128).max))) revert AmountTooLarge(amountIn);
        return _seeded(coin);
    }

    // ─────────────────────────────────────────────────────────────── the swap, as a view

    struct Step {
        uint160 sqrtP;
        int24 tick;
        uint128 liquidity;
        int256 remaining;
        uint256 amountIn;
        uint256 amountOut;
    }

    /// @dev v4's swap loop (`Pool.swap`) for an exact-in swap, without writing: reads the pool through `extsload` and
    ///      steps v4's own `SwapMath` across initialised ticks (anyone may add liquidity at any range, so the walk
    ///      reads them all). Returns zero when the swap would not take all of `amountIn`, as `buy`/`sell` revert then.
    function _quote(address coin, bool buyCoin, uint256 amountIn) private view returns (uint256) {
        if (_pools[coin].liquidity == 0 || amountIn == 0 || amountIn > uint256(uint128(type(int128).max))) return 0;
        bool zeroForOne = buyCoin == (UNB < coin);
        PoolId id = poolIdOf(coin);
        (uint160 sqrtP, int24 tick, uint24 protocolFee, uint24 lpFee) = POOL_MANAGER.getSlot0(id);
        uint24 swapFee;
        {
            uint256 pFee = zeroForOne ? protocolFee.getZeroForOneFee() : protocolFee.getOneForZeroFee();
            swapFee = pFee == 0 ? lpFee : ProtocolFeeLibrary.calculateSwapFee(uint16(pFee), lpFee);
        }
        uint160 limit = zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1;
        Step memory s = Step(sqrtP, tick, POOL_MANAGER.getLiquidity(id), -int256(amountIn), 0, 0);
        while (s.remaining != 0 && s.sqrtP != limit) {
            uint160 start = s.sqrtP;
            (int24 next, bool initialized) = _nextInitializedTick(id, s.tick, zeroForOne);
            if (next <= TickMath.MIN_TICK) next = TickMath.MIN_TICK;
            if (next >= TickMath.MAX_TICK) next = TickMath.MAX_TICK;
            uint160 sqrtNext = TickMath.getSqrtPriceAtTick(next);
            uint256 stepIn;
            uint256 stepOut;
            uint256 feeAmount;
            (s.sqrtP, stepIn, stepOut, feeAmount) = SwapMath.computeSwapStep(
                s.sqrtP, SwapMath.getSqrtPriceTarget(zeroForOne, sqrtNext, limit), s.liquidity, s.remaining, swapFee
            );
            unchecked {
                s.remaining += int256(stepIn + feeAmount);
            }
            s.amountIn += stepIn + feeAmount;
            s.amountOut += stepOut;
            if (s.sqrtP == sqrtNext) {
                if (initialized) {
                    int128 net = POOL_MANAGER.getTickLiquidityNet(id, next);
                    if (zeroForOne) net = -net;
                    s.liquidity = net < 0 ? s.liquidity - uint128(-net) : s.liquidity + uint128(net);
                }
                unchecked {
                    s.tick = zeroForOne ? next - 1 : next;
                }
            } else if (s.sqrtP != start) {
                s.tick = TickMath.getTickAtSqrtPrice(s.sqrtP);
            }
        }
        return s.amountIn == amountIn ? s.amountOut : 0;
    }

    /// @dev v4's `TickBitmap.nextInitializedTickWithinOneWord` (MIT), reading the bitmap through `extsload`.
    function _nextInitializedTick(PoolId id, int24 tick, bool lte) private view returns (int24 next, bool initialized) {
        int24 spacing = TICK_SPACING;
        unchecked {
            int24 compressed = tick / spacing;
            if (tick < 0 && tick % spacing != 0) compressed--;
            if (lte) {
                int16 wordPos = int16(compressed >> 8);
                uint8 bitPos = uint8(uint24(compressed) & 0xff);
                uint256 mask = type(uint256).max >> (uint256(type(uint8).max) - bitPos);
                uint256 masked = POOL_MANAGER.getTickBitmap(id, wordPos) & mask;
                initialized = masked != 0;
                next = initialized
                    ? (compressed - int24(uint24(bitPos - BitMath.mostSignificantBit(masked)))) * spacing
                    : (compressed - int24(uint24(bitPos))) * spacing;
            } else {
                ++compressed;
                int16 wordPos = int16(compressed >> 8);
                uint8 bitPos = uint8(uint24(compressed) & 0xff);
                uint256 mask = ~((1 << bitPos) - 1);
                uint256 masked = POOL_MANAGER.getTickBitmap(id, wordPos) & mask;
                initialized = masked != 0;
                next = initialized
                    ? (compressed + int24(uint24(BitMath.leastSignificantBit(masked) - bitPos))) * spacing
                    : (compressed + int24(uint24(type(uint8).max - bitPos))) * spacing;
            }
        }
    }

    function _dist(uint256 a, uint256 b) private pure returns (uint256) {
        return a > b ? a - b : b - a;
    }
}
