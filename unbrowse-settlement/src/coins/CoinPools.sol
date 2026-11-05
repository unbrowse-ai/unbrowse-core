// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {IUnlockCallback} from "@uniswap/v4-core/src/interfaces/callback/IUnlockCallback.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {PoolId, PoolIdLibrary} from "@uniswap/v4-core/src/types/PoolId.sol";
import {Currency} from "@uniswap/v4-core/src/types/Currency.sol";
import {BalanceDelta} from "@uniswap/v4-core/src/types/BalanceDelta.sol";
import {ModifyLiquidityParams, SwapParams} from "@uniswap/v4-core/src/types/PoolOperation.sol";
import {TickMath} from "@uniswap/v4-core/src/libraries/TickMath.sol";
import {FullMath} from "@uniswap/v4-core/src/libraries/FullMath.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";

/// @dev The low 14 bits of a v4 hook's address say which hooks it runs (v4-core `Hooks`).
uint160 constant HOOK_ALL_FLAGS = (1 << 14) - 1;
/// @dev `CoinPools` runs `beforeInitialize` (1 << 13) and `afterSwap` (1 << 6), and nothing else.
uint160 constant HOOK_FLAGS = (1 << 13) | (1 << 6);

interface IRecordsPrice {
    function record(address coin, uint256 price) external;
}

interface IRewards {
    function reward(address coin, address token, uint256 amount) external;
}

/// @title Graduated coins' UNB pools, held forever (R6.5, spec §101 item 3)
/// @notice At graduation `RouteCoins` hands this contract a coin's raised UNB and its held-back coins, and this contract
///         opens the coin's Uniswap v4 pool against UNB at the curve's last price and adds them as one full-range
///         position that it owns. Nothing here can remove that liquidity, approve it or move it: the position is
///         locked by having no code that touches it except fee collection. Anyone may collect a pool's trading fees,
///         which go to the coin's staked, checked holders (`CoinStakes.reward`). It is also the pools' hook: it alone
///         may open a pool keyed to it, so nobody can open a coin's pool at a false price before graduation, and after
///         each swap it reports the price for the coin's time-weighted price (R8.1).
/// @dev Clank splits this across a graduation executor, a liquidity locker and an initialisation-guard hook, and owns
///      its position as a PositionManager NFT that needs Permit2. Here one contract is the hook, the position's owner and
///      the fee collector, and it talks to the PoolManager alone: no PositionManager, no Permit2, no NFT to guard. Its
///      address must carry exactly the hook flags it uses (`FLAGS`); `RouteCoins` deploys it with a mined CREATE2 salt
///      and checks them.
contract CoinPools is IUnlockCallback {
    using SafeERC20 for IERC20;
    using PoolIdLibrary for PoolKey;

    uint160 public constant FLAGS = HOOK_FLAGS;
    /// @notice The pools' LP fee, 1%, and tick spacing.
    uint24 public constant FEE = 10_000;
    int24 public constant SPACING = 200;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    enum Op {
        Seed,
        Collect,
        Swap
    }

    IPoolManager public immutable manager;
    address public immutable coins;
    address public immutable stakes;
    address public immutable unb;

    mapping(address coin => bool) public seeded;

    event Seeded(address indexed coin, uint128 liquidity, uint256 unb, uint256 coins);
    event Collected(address indexed coin, uint256 unb, uint256 coins);
    event Swapped(address indexed coin, address indexed by, bool bought, uint256 amountIn, uint256 amountOut);

    error NotManager();
    error NotCoins();
    error NotSelf();
    error NotSeeded();
    error AlreadySeeded();
    error PastDeadline();
    error Slippage(uint256 got, uint256 minimum);
    error ZeroAmount();

    constructor(IPoolManager manager_, address coins_, address stakes_, address unb_) {
        manager = manager_;
        coins = coins_;
        stakes = stakes_;
        unb = unb_;
    }

    /// @notice The pool key of `coin`'s pool against UNB.
    function keyOf(address coin) public view returns (PoolKey memory key) {
        (address c0, address c1) = coin < unb ? (coin, unb) : (unb, coin);
        key = PoolKey(Currency.wrap(c0), Currency.wrap(c1), FEE, SPACING, IHooks(address(this)));
    }

    function poolId(address coin) external view returns (PoolId) {
        return keyOf(coin).toId();
    }

    /// @notice The coin's price in its pool now, UNB per coin scaled by 1e18.
    function priceOf(address coin) public view returns (uint256) {
        (uint160 sqrtP,,,) = StateLibrary.getSlot0(manager, keyOf(coin).toId());
        return _price(coin, sqrtP);
    }

    // ─────────────────────────────────────────────────────────────── graduation

    /// @notice Opens `coin`'s pool at `sqrtPriceX96` and adds the UNB and coins `RouteCoins` sent as one full-range
    ///         position owned here for good. What the position can't take at that price (rounding dust) is burned if
    ///         UNB, and given to the coin's stakers if coins.
    function seed(address coin, uint256 unbAmount, uint256 coinAmount, uint160 sqrtPriceX96) external {
        if (msg.sender != coins) revert NotCoins();
        if (seeded[coin]) revert AlreadySeeded();
        seeded[coin] = true;
        manager.initialize(keyOf(coin), sqrtPriceX96);
        manager.unlock(abi.encode(Op.Seed, coin, unbAmount, coinAmount, address(0), sqrtPriceX96));
        uint256 unbLeft = IERC20(unb).balanceOf(address(this));
        if (unbLeft != 0) IERC20(unb).safeTransfer(BURN, unbLeft);
        uint256 coinLeft = IERC20(coin).balanceOf(address(this));
        if (coinLeft != 0) _reward(coin, coin, coinLeft);
    }

    // ─────────────────────────────────────────────────────────────── fees

    /// @notice Collects `coin`'s pool position's trading fees and gives them to the coin's staked, checked holders.
    ///         Anyone may call it.
    function collect(address coin) external returns (uint256 unbFees, uint256 coinFees) {
        if (!seeded[coin]) revert NotSeeded();
        bytes memory r = manager.unlock(abi.encode(Op.Collect, coin, uint256(0), uint256(0), address(0), uint160(0)));
        (unbFees, coinFees) = abi.decode(r, (uint256, uint256));
        if (unbFees != 0) _reward(coin, unb, unbFees);
        if (coinFees != 0) _reward(coin, coin, coinFees);
        emit Collected(coin, unbFees, coinFees);
    }

    // ─────────────────────────────────────────────────────────────── swaps

    /// @notice Swaps exactly `amountIn` in a graduated coin's pool: UNB for the coin when `buyCoin`, else the coin for
    ///         UNB. Pays at least `minOut` to `to`. A convenience over the PoolManager: any v4 router reaches the same pool.
    function swap(address coin, bool buyCoin, uint256 amountIn, uint256 minOut, uint64 deadline, address to)
        external
        returns (uint256 amountOut)
    {
        if (block.timestamp > deadline) revert PastDeadline();
        if (!seeded[coin]) revert NotSeeded();
        if (amountIn == 0) revert ZeroAmount();
        address tokenIn = buyCoin ? unb : coin;
        IERC20(tokenIn).safeTransferFrom(msg.sender, address(this), amountIn);
        bytes memory r = manager.unlock(abi.encode(Op.Swap, coin, amountIn, buyCoin ? 1 : 0, to, uint160(0)));
        amountOut = abi.decode(r, (uint256));
        if (amountOut < minOut) revert Slippage(amountOut, minOut);
        emit Swapped(coin, msg.sender, buyCoin, amountIn, amountOut);
    }

    // ─────────────────────────────────────────────────────────────── the PoolManager's callbacks

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        if (msg.sender != address(manager)) revert NotManager();
        (Op op, address coin, uint256 a, uint256 b, address to, uint160 sqrtP) =
            abi.decode(data, (Op, address, uint256, uint256, address, uint160));
        PoolKey memory key = keyOf(coin);
        int24 lower = TickMath.minUsableTick(SPACING);
        int24 upper = TickMath.maxUsableTick(SPACING);
        if (op == Op.Seed) {
            (uint256 amount0, uint256 amount1) = coin < unb ? (b, a) : (a, b);
            uint128 liquidity = _fullRangeLiquidity(sqrtP, lower, upper, amount0, amount1);
            (BalanceDelta delta,) = manager.modifyLiquidity(
                key, ModifyLiquidityParams(lower, upper, int256(uint256(liquidity)), bytes32(0)), ""
            );
            _pay(key.currency0, uint256(uint128(-delta.amount0())));
            _pay(key.currency1, uint256(uint128(-delta.amount1())));
            emit Seeded(coin, liquidity, a, b);
            return "";
        }
        if (op == Op.Collect) {
            (BalanceDelta delta,) =
                manager.modifyLiquidity(key, ModifyLiquidityParams(lower, upper, 0, bytes32(0)), "");
            uint256 f0 = uint256(uint128(delta.amount0()));
            uint256 f1 = uint256(uint128(delta.amount1()));
            if (f0 != 0) manager.take(key.currency0, address(this), f0);
            if (f1 != 0) manager.take(key.currency1, address(this), f1);
            return coin < unb ? abi.encode(f1, f0) : abi.encode(f0, f1);
        }
        // Op.Swap: `a` in, `b` == 1 to buy the coin.
        bool buyCoin = b == 1;
        bool zeroForOne = buyCoin ? unb < coin : coin < unb;
        BalanceDelta d = manager.swap(
            key,
            SwapParams(
                zeroForOne, -int256(a), zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1
            ),
            ""
        );
        (int128 in_, int128 out_) = zeroForOne ? (d.amount0(), d.amount1()) : (d.amount1(), d.amount0());
        _pay(zeroForOne ? key.currency0 : key.currency1, uint256(uint128(-in_)));
        uint256 got = uint256(uint128(out_));
        manager.take(zeroForOne ? key.currency1 : key.currency0, to, got);
        // Input the pool didn't take (it ran out of liquidity) goes back to the swapper.
        uint256 unused = a - uint256(uint128(-in_));
        if (unused != 0) IERC20(buyCoin ? unb : coin).safeTransfer(to, unused);
        // The PoolManager calls no hook on a swap the hook itself makes, so this swap's price is reported here.
        _report(coin, key);
        return abi.encode(got);
    }

    /// @notice Only this contract may open a pool keyed to it, and only during `seed`.
    function beforeInitialize(address sender, PoolKey calldata, uint160) external view returns (bytes4) {
        if (msg.sender != address(manager)) revert NotManager();
        if (sender != address(this)) revert NotSelf();
        return IHooks.beforeInitialize.selector;
    }

    /// @notice Reports the pool's price to `RouteCoins` after each swap.
    function afterSwap(address, PoolKey calldata key, SwapParams calldata, BalanceDelta, bytes calldata)
        external
        returns (bytes4, int128)
    {
        if (msg.sender != address(manager)) revert NotManager();
        address coin = Currency.unwrap(key.currency0) == unb ? Currency.unwrap(key.currency1) : Currency.unwrap(key.currency0);
        _report(coin, key);
        return (IHooks.afterSwap.selector, 0);
    }

    function _report(address coin, PoolKey memory key) private {
        (uint160 sqrtP,,,) = StateLibrary.getSlot0(manager, key.toId());
        IRecordsPrice(coins).record(coin, _price(coin, sqrtP));
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _pay(Currency c, uint256 amount) private {
        if (amount == 0) return;
        manager.sync(c);
        IERC20(Currency.unwrap(c)).safeTransfer(address(manager), amount);
        manager.settle();
    }

    function _reward(address coin, address token, uint256 amount) private {
        IERC20(token).safeTransfer(stakes, amount);
        IRewards(stakes).reward(coin, token, amount);
    }

    /// @dev UNB per coin, scaled by 1e18, from a pool's square-root price.
    function _price(address coin, uint160 sqrtP) private view returns (uint256) {
        uint256 pX96 = FullMath.mulDiv(sqrtP, sqrtP, 1 << 96); // currency1 per currency0, Q96
        if (pX96 == 0) return 0;
        return coin < unb ? FullMath.mulDiv(pX96, 1e18, 1 << 96) : FullMath.mulDiv(1e18, 1 << 96, pX96);
    }

    /// @dev The liquidity `amount0` and `amount1` provide over [lower, upper] at `sqrtP`: the smaller of the two.
    function _fullRangeLiquidity(uint160 sqrtP, int24 lower, int24 upper, uint256 amount0, uint256 amount1)
        private
        pure
        returns (uint128)
    {
        uint160 sa = TickMath.getSqrtPriceAtTick(lower);
        uint160 sb = TickMath.getSqrtPriceAtTick(upper);
        uint256 l0 = FullMath.mulDiv(amount0, FullMath.mulDiv(sqrtP, sb, 1 << 96), sb - sqrtP);
        uint256 l1 = FullMath.mulDiv(amount1, 1 << 96, sqrtP - sa);
        uint256 l = l0 < l1 ? l0 : l1;
        return l > type(uint128).max ? type(uint128).max : uint128(l);
    }
}
