// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {IUnbPool} from "./IUnbPool.sol";
import {IUnbPoolMean} from "../coins/IUnbPoolMean.sol";
import {BitMath} from "./v4/BitMath.sol";
import {FixedPoint96} from "./v4/FixedPoint96.sol";
import {FullMath} from "./v4/FullMath.sol";
import {ProtocolFeeLibrary} from "./v4/ProtocolFeeLibrary.sol";
import {SwapMath} from "./v4/SwapMath.sol";
import {TickMath} from "./v4/TickMath.sol";
import {Twap} from "./Twap.sol";

/// @notice A Uniswap v4 pool's key, laid out as v4's `PoolKey` (its `Currency` and `IHooks` are addresses).
struct V4PoolKey {
    address currency0;
    address currency1;
    uint24 fee;
    int24 tickSpacing;
    address hooks;
}

/// @notice v4's `SwapParams`.
struct V4SwapParams {
    bool zeroForOne;
    int256 amountSpecified;
    uint160 sqrtPriceLimitX96;
}

/// @notice The part of a v4 PoolManager this adapter calls.
interface IV4PoolManager {
    function unlock(bytes calldata data) external returns (bytes memory);
    function swap(V4PoolKey memory key, V4SwapParams memory params, bytes calldata hookData)
        external
        returns (int256 swapDelta);
    function sync(address currency) external;
    function settle() external payable returns (uint256 paid);
    function take(address currency, address to, uint256 amount) external;
    function extsload(bytes32 slot) external view returns (bytes32 value);
}

/// @title UNB/USDC through a Uniswap v4 pool
/// @notice Settlement's pool (`IUnbPool`) over a v4 PoolManager and one pool of UNB against USDC in it, both named at
///         construction. Settlement only buys UNB with an exact amount of USDC, so that is the one swap made here:
///         exact in, USDC for UNB, through the manager's `unlock`. The quotes are views: they step v4's own swap math
///         (`SwapMath`, `TickMath`, vendored from v4-core under MIT in `./v4`) over the pool's initialized ticks, read
///         from the manager's storage with `extsload`, so a quote is what the swap pays at the same state, to the unit.
/// @dev The pool's hook may charge a buy. The one this adapter is built for takes `inFeeBps` of the USDC in, rounded up,
///      before the swap (a `beforeSwap` delta on the specified currency) and sets the swap's LP fee (`lpFee`, in
///      pips, as a dynamic-fee override); both are fixed here at construction. A hook that charged more than that
///      would make a swap pay under its quote, which the swap's minimum out refuses, so the error only ever costs a
///      reverted swap, never USDC. Holds nothing between calls: USDC goes from the payer straight to the manager.
contract V4UnbPool is IUnbPool, IUnbPoolMean {
    using SafeERC20 for IERC20;
    using ProtocolFeeLibrary for uint24;
    using Twap for Twap.State;

    uint256 private constant BPS = 10_000;
    /// @dev v4's `StateLibrary.POOLS_SLOT` and the offsets of a pool's fields in `Pool.State`.
    uint256 private constant POOLS_SLOT = 6;
    uint256 private constant LIQUIDITY_OFFSET = 3;
    uint256 private constant TICKS_OFFSET = 4;
    uint256 private constant TICK_BITMAP_OFFSET = 5;

    IV4PoolManager public immutable manager;
    bytes32 public immutable poolId;
    /// @notice Of each buy's USDC in, the share the pool's hook takes before the swap, rounded up, in basis points.
    uint256 public immutable inFeeBps;
    /// @notice The LP fee a buy swaps at, in pips (millionths): the key's own fee, or the hook's for a dynamic-fee pool.
    uint24 public immutable lpFee;

    address private immutable _currency0;
    address private immutable _currency1;
    uint24 private immutable _fee;
    int24 private immutable _tickSpacing;
    address private immutable _hooks;
    /// @dev Buying UNB sells USDC, so the swap is zero-for-one exactly when USDC is currency0.
    bool private immutable _usdcIs0;
    bytes32 private immutable _stateSlot;

    error ZeroAddress();
    error NotInPool();
    error FeeTooHigh();
    error ZeroAmount();
    error BelowMinimum();
    error NotManager();
    error PartialFill();

    /// @notice The most the price now may be below its mean over the window, against a buyer of UNB, for
    ///         `steadyQuoteUnbOut` to quote, in basis points (OPEN, owner-tunable; 1%, the impact Settlement's own swaps
    ///         are held to).
    uint256 public constant MAX_DRIFT_BPS = 100;
    /// @notice The blocks the reference price is averaged over (OPEN, owner-tunable).
    uint64 public constant WINDOW_BLOCKS = 900;
    /// @notice How old the last sample may grow before a new one is due (`sampleDue`): an eighth of the window.
    uint64 public constant SAMPLE_BLOCKS = WINDOW_BLOCKS / 8;
    /// @dev The adapter's samples of the pool's price (UNB per USDC, a 96-bit fraction), summed over blocks: the
    ///      blocks between two samples count at whichever of the two is nearer what the stretch before counted at
    ///      (`Twap.note`), so a sample taken at a price pushed either way weighs nothing unless the price is held to the
    ///      next one.
    Twap.State private _twap;

    /// @notice The pool's price and active liquidity as this adapter last saw them, in block `at`.
    struct Seen {
        uint160 sqrtP;
        uint64 at;
        uint128 liquidity;
    }

    /// @dev The latest sighting, and the one before it from an earlier block. The reference a quote is held to is the
    ///      latest from a block before this one: a transaction can record a price, but only for the blocks after it.
    Seen private _last;
    Seen private _prior;

    /// @notice The adapter noted the pool's price and liquidity (`poke`, a swap, or construction).
    event Seen_(uint160 sqrtP, uint128 liquidity);

    /// @param manager_ The v4 PoolManager.
    /// @param key The pool's key: one currency is `usdc_`, the other is UNB.
    /// @param usdc_ The USDC the pool trades against UNB.
    /// @param inFeeBps_ What the hook takes of a buy's USDC in, rounded up, before the swap.
    /// @param lpFee_ The LP fee a buy swaps at, in pips.
    constructor(IV4PoolManager manager_, V4PoolKey memory key, address usdc_, uint256 inFeeBps_, uint24 lpFee_) {
        if (address(manager_) == address(0) || usdc_ == address(0)) revert ZeroAddress();
        if (key.currency0 != usdc_ && key.currency1 != usdc_) revert NotInPool();
        if (key.currency0 == address(0) || key.currency1 == address(0)) revert ZeroAddress();
        if (inFeeBps_ >= BPS || lpFee_ >= SwapMath.MAX_SWAP_FEE) revert FeeTooHigh();
        manager = manager_;
        inFeeBps = inFeeBps_;
        lpFee = lpFee_;
        (_currency0, _currency1, _fee, _tickSpacing, _hooks) =
        (key.currency0, key.currency1, key.fee, key.tickSpacing, key.hooks);
        _usdcIs0 = key.currency0 == usdc_;
        bytes32 id = keccak256(abi.encode(key));
        poolId = id;
        _stateSlot = keccak256(abi.encode(id, POOLS_SLOT));
        // A key that names no initialized pool (a typo, the wrong fee or spacing) is refused here, not at the first swap.
        if (uint256(manager_.extsload(keccak256(abi.encode(id, POOLS_SLOT)))) == 0) revert NotInPool();
        _see();
    }

    // ─────────────────────────────────────────────────────────────── the reference price

    /// @notice Samples the pool's price and liquidity now. Anyone may; a swap through this adapter does it too, and a
    ///         node does once a sample is due (`sampleDue`). A sample alone can't move the reference, either way: the
    ///         blocks around it count at its neighbours' price, so a price pushed for one sample and let go weighs
    ///         nothing; only a price held across samples, at arbitrage risk, moves the mean (`Twap`).
    function poke() external {
        _see();
    }

    function _see() private {
        (uint160 sqrtP,,) = _slot0();
        uint128 l = _liquidity();
        if (_last.at < block.number) _prior = _last;
        _last = Seen(sqrtP, uint64(block.number), l);
        _twap.note(_unbPerUsdc(sqrtP), WINDOW_BLOCKS, false);
        emit Seen_(sqrtP, l);
    }

    /// @dev UNB a USDC buys at `sqrtP`, a 96-bit fraction: `P` with USDC as currency0, `1/P` as currency1.
    function _unbPerUsdc(uint160 sqrtP) private view returns (uint256) {
        uint256 p = FullMath.mulDiv(sqrtP, sqrtP, FixedPoint96.Q96);
        if (_usdcIs0) return p;
        return p == 0 ? type(uint160).max : FullMath.mulDiv(FixedPoint96.Q96, FixedPoint96.Q96, p);
    }

    /// @notice The UNB `usdcIn` buys at the pool's mean price over its window, with no fee and no price impact: zero
    ///         while there is no mean. What the route-coin bounties value their use cap at (`IUnbPoolMean`).
    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return FullMath.mulDiv(usdcIn, meanPrice(), FixedPoint96.Q96);
    }

    /// @notice Whether the last sample is `SAMPLE_BLOCKS` old or more: what a node reads before it pokes.
    function sampleDue() external view returns (bool) {
        return block.number - _twap.last >= SAMPLE_BLOCKS;
    }

    /// @notice The samples' mean over the last `WINDOW_BLOCKS` blocks or a little more (UNB per USDC, a 96-bit
    ///         fraction); zero until a window has passed since construction.
    function meanPrice() public view returns (uint256) {
        return _twap.mean(_twap.trailingSample(), WINDOW_BLOCKS);
    }

    /// @notice The reference: the latest sighting from a block before this one (zero `at`: none).
    function seenBefore() public view returns (uint160 sqrtP, uint64 at, uint128 liquidity) {
        Seen memory r = _last.at < block.number ? _last : _prior;
        return (r.sqrtP, r.at, r.liquidity);
    }

    /// @dev `L·√P` or `L/√P`: the depth in USDC of `l` at `sqrtP`, as `reserveUsdc` reads it.
    function _depth(uint160 sqrtP, uint128 l) private view returns (uint256) {
        if (sqrtP == 0) return 0;
        return _usdcIs0 ? FullMath.mulDiv(l, FixedPoint96.Q96, sqrtP) : FullMath.mulDiv(l, sqrtP, FixedPoint96.Q96);
    }

    function steadyReserveUsdc() external view returns (uint256) {
        (uint160 sqrtP,, uint128 l) = seenBefore();
        uint256 then = _depth(sqrtP, l);
        (uint160 nowP,,) = _slot0();
        uint256 now_ = _depth(nowP, _liquidity());
        return then < now_ ? then : now_;
    }

    /// @notice `quoteUnbOut`, or zero when the price now gives a buyer of UNB less than the samples' mean over the
    ///         window (`meanPrice`) by more than MAX_DRIFT_BPS, or there is no mean yet.
    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        uint256 m = meanPrice();
        (uint160 nowP,,) = _slot0();
        if (m == 0 || _unbPerUsdc(nowP) * BPS < m * (BPS - MAX_DRIFT_BPS)) return 0;
        return quoteUnbOut(usdcIn);
    }

    /// @notice The pool's key, as given at construction.
    function poolKey() public view returns (V4PoolKey memory) {
        return V4PoolKey(_currency0, _currency1, _fee, _tickSpacing, _hooks);
    }

    function usdc() public view returns (address) {
        return _usdcIs0 ? _currency0 : _currency1;
    }

    function unb() public view returns (address) {
        return _usdcIs0 ? _currency1 : _currency0;
    }

    // ─────────────────────────────────────────────────────────────── quotes

    /// @notice The pool's depth in USDC at its current price: the USDC a constant-product pool with the same active
    ///         liquidity would hold here, `L·√P` for USDC as currency1 and `L/√P` as currency0.
    /// @dev What Settlement reads it for is the size of a burn batch (R4.6), a share of this, so that the batch moves
    ///      the price by about twice that share, as it would on a constant-product pool. The USDC that the pool's
    ///      positions hold isn't that: it depends on how far below the price their ranges reach, not on how deep the
    ///      pool is where the swap runs, and summing it means walking every range, which anyone can lengthen by adding
    ///      positions. This is two storage reads; a batch whose swap still moves the price too far is refused by
    ///      Settlement's own impact check.
    function reserveUsdc() external view returns (uint256) {
        (uint160 sqrtP,,) = _slot0();
        uint128 l = _liquidity();
        return _usdcIs0 ? FullMath.mulDiv(l, FixedPoint96.Q96, sqrtP) : FullMath.mulDiv(l, sqrtP, FixedPoint96.Q96);
    }

    /// @notice The UNB `swapUsdcForUnb(usdcIn, …)` pays right now: the hook's share comes off first, the rest swaps at
    ///         the LP fee across the pool's ticks. Zero when nothing would be bought, or when the pool can't take all
    ///         of `usdcIn` (the swap then reverts).
    function quoteUnbOut(uint256 usdcIn) public view returns (uint256 unbOut) {
        uint256 net = usdcIn - _hookCut(usdcIn);
        if (net == 0 || net > uint256(type(int256).max)) return 0;
        (uint256 used, uint256 out) = _walk(-int256(net));
        return used == net ? out : 0;
    }

    /// @notice The least USDC whose `quoteUnbOut` is at least `unbOut`: the USDC an exact-output swap of `unbOut`
    ///         takes, grossed up by the hook's share; `type(uint256).max` when the pool can't pay that much UNB.
    function quoteUsdcIn(uint256 unbOut) external view returns (uint256 usdcIn) {
        if (unbOut == 0) return 0;
        if (unbOut > uint256(type(int256).max)) return type(uint256).max;
        (uint256 net, uint256 out) = _walk(int256(unbOut));
        if (out < unbOut) return type(uint256).max;
        // The least x with x − ⌈x·f⌉ ≥ net: x − ⌈x·f⌉ = ⌊x·(1 − f)⌋, so x = ⌈net / (1 − f)⌉.
        usdcIn = FullMath.mulDivRoundingUp(net, BPS, BPS - inFeeBps);
        // Exact-output and exact-input round apart by a unit at most a step; settle it against the swap's own quote,
        // upwards so the answer always buys `unbOut`, and down so it is the least that does.
        for (uint256 i; i < 4 && quoteUnbOut(usdcIn) < unbOut; ++i) {
            ++usdcIn;
        }
        if (quoteUnbOut(usdcIn) < unbOut) return type(uint256).max;
        for (uint256 i; i < 4 && usdcIn > 1 && quoteUnbOut(usdcIn - 1) >= unbOut; ++i) {
            --usdcIn;
        }
    }

    /// @dev What the hook takes of `usdcIn`, rounded up as it rounds.
    function _hookCut(uint256 usdcIn) private view returns (uint256) {
        return FullMath.mulDivRoundingUp(usdcIn, inFeeBps, BPS);
    }

    // ─────────────────────────────────────────────────────────────── swaps

    /// @notice Takes exactly `usdcIn` USDC from the caller and pays `to` the UNB it buys, at least `minUnbOut`, or
    ///         reverts. The caller approves this contract for `usdcIn` first.
    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to) external returns (uint256 unbOut) {
        if (to == address(0)) revert ZeroAddress();
        if (usdcIn == 0 || usdcIn > uint256(uint128(type(int128).max))) revert ZeroAmount();
        unbOut = abi.decode(manager.unlock(abi.encode(msg.sender, usdcIn, to)), (uint256));
        if (unbOut < minUnbOut) revert BelowMinimum();
        _see();
    }

    /// @notice The manager's call back into `unlock`: swaps, pays the manager the USDC from the payer and takes the
    ///         UNB to the recipient. Only the manager calls it, and the manager only calls back the contract that
    ///         unlocked it, so the payer is always the one who called `swapUsdcForUnb`.
    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        if (msg.sender != address(manager)) revert NotManager();
        (address payer, uint256 usdcIn, address to) = abi.decode(data, (address, uint256, address));
        bool zeroForOne = _usdcIs0;
        int256 delta = manager.swap(
            poolKey(),
            V4SwapParams({
                zeroForOne: zeroForOne,
                amountSpecified: -int256(usdcIn),
                sqrtPriceLimitX96: zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1
            }),
            ""
        );
        (int128 usdcDelta, int128 unbDelta) =
            zeroForOne ? (int128(delta >> 128), int128(delta)) : (int128(delta), int128(delta >> 128));
        // The swap must take all the USDC (a pool that runs out of UNB first takes less) and pay UNB for it.
        if (usdcDelta != -int128(int256(usdcIn))) revert PartialFill();
        if (unbDelta <= 0) revert ZeroAmount();
        address u = usdc();
        manager.sync(u);
        IERC20(u).safeTransferFrom(payer, address(manager), usdcIn);
        manager.settle();
        uint256 out = uint256(int256(unbDelta));
        manager.take(unb(), to, out);
        return abi.encode(out);
    }

    // ─────────────────────────────────────────────────────────────── the swap's math, as a view

    struct Step {
        uint160 sqrtP;
        int24 tick;
        uint128 liquidity;
        int256 remaining;
        uint256 amountIn;
        uint256 amountOut;
    }

    /// @dev v4's swap loop (`Pool.swap`) for a buy of UNB, without writing anything: `amountSpecified` below zero is
    ///      exact USDC in after the hook's share, above zero exact UNB out. Returns the USDC the swap takes (fees in)
    ///      and the UNB it pays. The swap runs to v4's price bound, as `swapUsdcForUnb` does; a swap that reaches it
    ///      first takes less than it was given, or pays less than it was asked.
    function _walk(int256 amountSpecified) private view returns (uint256 amountIn, uint256 amountOut) {
        bool zeroForOne = _usdcIs0;
        (uint160 sqrtP, int24 tick, uint24 protocolFee) = _slot0();
        uint256 pFee = zeroForOne ? protocolFee.getZeroForOneFee() : protocolFee.getOneForZeroFee();
        uint24 swapFee = pFee == 0 ? lpFee : ProtocolFeeLibrary.calculateSwapFee(uint16(pFee), lpFee);
        uint160 limit = zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1;
        Step memory s = Step(sqrtP, tick, _liquidity(), amountSpecified, 0, 0);
        int24 spacing = _tickSpacing;
        while (s.remaining != 0 && s.sqrtP != limit) {
            uint160 start = s.sqrtP;
            (int24 next, bool initialized) = _nextInitializedTick(s.tick, spacing, zeroForOne);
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
                if (amountSpecified > 0) s.remaining -= int256(stepOut);
                else s.remaining += int256(stepIn + feeAmount);
            }
            s.amountIn += stepIn + feeAmount;
            s.amountOut += stepOut;
            if (s.sqrtP == sqrtNext) {
                if (initialized) {
                    int128 net = _liquidityNet(next);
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
        return (s.amountIn, s.amountOut);
    }

    // ─────────────────────────────────────────────────────────────── the manager's storage

    function _slot0() private view returns (uint160 sqrtP, int24 tick, uint24 protocolFee) {
        bytes32 data = manager.extsload(_stateSlot);
        assembly ("memory-safe") {
            sqrtP := and(data, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF)
            tick := signextend(2, shr(160, data))
            protocolFee := and(shr(184, data), 0xFFFFFF)
        }
    }

    function _liquidity() private view returns (uint128) {
        return uint128(uint256(manager.extsload(bytes32(uint256(_stateSlot) + LIQUIDITY_OFFSET))));
    }

    function _liquidityNet(int24 tick) private view returns (int128 net) {
        bytes32 v = manager.extsload(keccak256(abi.encode(tick, uint256(_stateSlot) + TICKS_OFFSET)));
        assembly ("memory-safe") {
            net := sar(128, v)
        }
    }

    function _bitmapWord(int16 wordPos) private view returns (uint256) {
        return uint256(manager.extsload(keccak256(abi.encode(wordPos, uint256(_stateSlot) + TICK_BITMAP_OFFSET))));
    }

    /// @dev v4's `TickBitmap.nextInitializedTickWithinOneWord` (MIT), reading the bitmap through `extsload`.
    function _nextInitializedTick(int24 tick, int24 spacing, bool lte)
        private
        view
        returns (int24 next, bool initialized)
    {
        unchecked {
            int24 compressed = tick / spacing;
            if (tick < 0 && tick % spacing != 0) compressed--;
            if (lte) {
                int16 wordPos = int16(compressed >> 8);
                uint8 bitPos = uint8(uint24(compressed) & 0xff);
                uint256 mask = type(uint256).max >> (uint256(type(uint8).max) - bitPos);
                uint256 masked = _bitmapWord(wordPos) & mask;
                initialized = masked != 0;
                next = initialized
                    ? (compressed - int24(uint24(bitPos - BitMath.mostSignificantBit(masked)))) * spacing
                    : (compressed - int24(uint24(bitPos))) * spacing;
            } else {
                ++compressed;
                int16 wordPos = int16(compressed >> 8);
                uint8 bitPos = uint8(uint24(compressed) & 0xff);
                uint256 mask = ~((1 << bitPos) - 1);
                uint256 masked = _bitmapWord(wordPos) & mask;
                initialized = masked != 0;
                next = initialized
                    ? (compressed + int24(uint24(BitMath.leastSignificantBit(masked) - bitPos))) * spacing
                    : (compressed + int24(uint24(type(uint8).max - bitPos))) * spacing;
            }
        }
    }
}
