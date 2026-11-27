// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {IUnbPool} from "./IUnbPool.sol";
import {IUnbPoolMean} from "../coins/IUnbPoolMean.sol";
import {Twap} from "./Twap.sol";

/// @title A stand-in UNB/USDC pool
/// @notice A minimal constant-product market maker of UNB against USDC, with the launch fee of 4% a trade left in the
///         reserves for its liquidity providers (R9.28). It exists so a devnet and a testnet have a pool to swap
///         through. A Settlement's pool is fixed when it is deployed, so the real pool comes with a new deployment.
/// @dev The reserves are counted here, never read from balances, so a token sent to the pool unasked changes no
///      price and is nobody's. Liquidity shares are this contract's own ERC-20; the first deposit locks
///      MINIMUM_LIQUIDITY of them at the burn address, as Uniswap v2 does, so the share price can't be inflated
///      against a later provider. Tokens that take a fee on transfer are not supported.
contract UnbPool is IUnbPool, IUnbPoolMean, ERC20, ReentrancyGuard {
    using SafeERC20 for IERC20;
    using Twap for Twap.State;

    /// @notice The liquidity providers' fee on every swap, in basis points: 4% at launch (R9.28).
    uint256 public constant FEE_BPS = 400;
    uint256 private constant BPS = 10_000;
    /// @notice Shares the first deposit locks forever, so the pool never empties to a price one wei can set.
    uint256 public constant MINIMUM_LIQUIDITY = 1_000;
    address private constant LOCKED = 0x000000000000000000000000000000000000dEaD;

    IERC20 private immutable _usdc;
    IERC20 private immutable _unb;

    uint256 public reserveUsdc;
    uint256 public reserveUnb;

    /// @notice The most the price now may be below its mean over the window, against a buyer of UNB, for
    ///         `steadyQuoteUnbOut` to quote, in basis points (OPEN, owner-tunable; 1%, the impact Settlement's own swaps
    ///         are held to).
    uint256 public constant MAX_DRIFT_BPS = 100;
    /// @notice The blocks the reference price is averaged over (OPEN, owner-tunable): a price pushed against a buyer by
    ///         `d` must be held about `(1 − 1%/d)` of them before Settlement buys at it (`Twap`).
    uint64 public constant WINDOW_BLOCKS = 900;
    /// @dev The price each block began at, summed over blocks (UNB per USDC, a 64-bit fraction).
    Twap.State private _twap;
    /// @dev The reserves as the block `_startBlock` began: taken at the first change of each block, so a transaction
    ///      can't move what Settlement's quotes are held to.
    uint256 private _startUsdc;
    uint256 private _startUnb;
    uint256 private _startBlock;

    event LiquidityAdded(address indexed provider, address indexed to, uint256 usdcIn, uint256 unbIn, uint256 shares);
    event LiquidityRemoved(
        address indexed provider, address indexed to, uint256 usdcOut, uint256 unbOut, uint256 shares
    );
    event Swapped(address indexed trader, address indexed to, bool usdcForUnb, uint256 amountIn, uint256 amountOut);

    error ZeroAddress();
    error SameToken();
    error ZeroAmount();
    error BelowMinimum();
    error NoLiquidity();

    constructor(IERC20 usdc_, IERC20 unb_) ERC20("Unbrowse UNB/USDC pool share", "UNB-USDC") {
        if (address(usdc_) == address(0) || address(unb_) == address(0)) revert ZeroAddress();
        if (address(usdc_) == address(unb_)) revert SameToken();
        _usdc = usdc_;
        _unb = unb_;
    }

    function usdc() external view returns (address) {
        return address(_usdc);
    }

    function unb() external view returns (address) {
        return address(_unb);
    }

    // ─────────────────────────────────────────────────────────────── liquidity

    /// @notice Adds liquidity at the pool's current ratio, taking at most `usdcMax` and `unbMax` and minting shares to
    ///         `to`. The first deposit sets the price. Of the two amounts, the one that buys fewer shares binds; the
    ///         other is taken only in proportion, rounded up in the pool's favour.
    function addLiquidity(uint256 usdcMax, uint256 unbMax, uint256 minShares, address to)
        external
        nonReentrant
        returns (uint256 shares, uint256 usdcIn, uint256 unbIn)
    {
        if (to == address(0)) revert ZeroAddress();
        _snap();
        uint256 supply = totalSupply();
        if (supply == 0) {
            (usdcIn, unbIn) = (usdcMax, unbMax);
            uint256 root = Math.sqrt(usdcIn * unbIn);
            if (root <= MINIMUM_LIQUIDITY) revert ZeroAmount();
            shares = root - MINIMUM_LIQUIDITY;
            _mint(LOCKED, MINIMUM_LIQUIDITY);
        } else {
            shares = Math.min(usdcMax * supply / reserveUsdc, unbMax * supply / reserveUnb);
            if (shares == 0) revert ZeroAmount();
            usdcIn = Math.mulDiv(shares, reserveUsdc, supply, Math.Rounding.Ceil);
            unbIn = Math.mulDiv(shares, reserveUnb, supply, Math.Rounding.Ceil);
        }
        if (shares < minShares) revert BelowMinimum();
        reserveUsdc += usdcIn;
        reserveUnb += unbIn;
        if (supply == 0) _twap.start(_price()); // priced from now: a mean once a whole window has passed
        _mint(to, shares);
        _usdc.safeTransferFrom(msg.sender, address(this), usdcIn);
        _unb.safeTransferFrom(msg.sender, address(this), unbIn);
        emit LiquidityAdded(msg.sender, to, usdcIn, unbIn, shares);
    }

    /// @notice Burns `shares` of the caller's and pays `to` their part of both reserves, rounded down in the pool's
    ///         favour, fees earned included.
    function removeLiquidity(uint256 shares, uint256 minUsdc, uint256 minUnb, address to)
        external
        nonReentrant
        returns (uint256 usdcOut, uint256 unbOut)
    {
        if (to == address(0)) revert ZeroAddress();
        if (shares == 0) revert ZeroAmount();
        _snap();
        uint256 supply = totalSupply();
        usdcOut = shares * reserveUsdc / supply;
        unbOut = shares * reserveUnb / supply;
        if (usdcOut < minUsdc || unbOut < minUnb) revert BelowMinimum();
        _burn(msg.sender, shares);
        reserveUsdc -= usdcOut;
        reserveUnb -= unbOut;
        _usdc.safeTransfer(to, usdcOut);
        _unb.safeTransfer(to, unbOut);
        emit LiquidityRemoved(msg.sender, to, usdcOut, unbOut, shares);
    }

    // ─────────────────────────────────────────────────────────────── the block's start

    /// @dev Keeps the reserves as this block began, before its first change.
    ///      The pool sees every change to its price, so the price a block began at held over every block since the last
    ///      change: it is noted exactly, once a block, before the block's first change.
    function _snap() private {
        if (_startBlock != block.number) {
            (_startUsdc, _startUnb, _startBlock) = (reserveUsdc, reserveUnb, block.number);
            if (reserveUsdc != 0) _twap.note(_price(), WINDOW_BLOCKS, true);
        }
    }

    /// @dev UNB a USDC buys at the reserves, a 64-bit fraction: higher is better for a buyer.
    function _price() private view returns (uint256) {
        return (reserveUnb << 64) / reserveUsdc;
    }

    /// @notice The pool's price averaged over the last `WINDOW_BLOCKS` blocks or a little more, each block at the price
    ///         it began at (UNB per USDC, a 64-bit fraction); zero until the pool has been priced a whole window.
    function meanPrice() public view returns (uint256) {
        return reserveUsdc == 0 ? 0 : _twap.mean(_price(), WINDOW_BLOCKS);
    }

    /// @notice The reserves as this block began.
    function startOfBlock() public view returns (uint256 usdcReserve, uint256 unbReserve) {
        return _startBlock == block.number ? (_startUsdc, _startUnb) : (reserveUsdc, reserveUnb);
    }

    function steadyReserveUsdc() external view returns (uint256) {
        (uint256 u,) = startOfBlock();
        return u < reserveUsdc ? u : reserveUsdc;
    }

    /// @notice `quoteUnbOut`, or zero when the price now gives a buyer of UNB less than its mean over the window
    ///         (`meanPrice`) by more than MAX_DRIFT_BPS, or there is no mean yet.
    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        uint256 m = meanPrice();
        if (m == 0 || _price() * BPS < m * (BPS - MAX_DRIFT_BPS)) return 0;
        return _out(usdcIn, reserveUsdc, reserveUnb);
    }

    /// @notice The UNB `usdcIn` buys at the pool's mean price over its window, with no fee and no price impact: zero
    ///         while there is no mean. What the route-coin bounties value their use cap at (`IUnbPoolMean`).
    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return Math.mulDiv(usdcIn, meanPrice(), 1 << 64);
    }

    // ─────────────────────────────────────────────────────────────── quotes

    function quoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return _out(usdcIn, reserveUsdc, reserveUnb);
    }

    function quoteUsdcIn(uint256 unbOut) external view returns (uint256) {
        return _in(unbOut, reserveUsdc, reserveUnb);
    }

    /// @notice The USDC `swapUnbForUsdc(unbIn, …)` would pay right now, after the fee.
    function quoteUsdcOut(uint256 unbIn) external view returns (uint256) {
        return _out(unbIn, reserveUnb, reserveUsdc);
    }

    /// @dev What `amountIn` buys from reserves `rIn`/`rOut` after the fee: the constant-product rule with the fee kept
    ///      in the pool, rounded down.
    function _out(uint256 amountIn, uint256 rIn, uint256 rOut) private pure returns (uint256) {
        if (amountIn == 0 || rIn == 0 || rOut == 0) return 0;
        uint256 net = amountIn * (BPS - FEE_BPS);
        return net * rOut / (rIn * BPS + net);
    }

    /// @dev The least `amountIn` whose `_out` is at least `amountOut` (Uniswap v2's getAmountIn), or the largest number
    ///      when the pool doesn't hold that much.
    function _in(uint256 amountOut, uint256 rIn, uint256 rOut) private pure returns (uint256) {
        if (amountOut == 0) return 0;
        if (rIn == 0 || amountOut >= rOut) return type(uint256).max;
        return rIn * amountOut * BPS / ((rOut - amountOut) * (BPS - FEE_BPS)) + 1;
    }

    // ─────────────────────────────────────────────────────────────── swaps

    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to)
        external
        nonReentrant
        returns (uint256 unbOut)
    {
        unbOut = _swap(_usdc, _unb, true, usdcIn, minUnbOut, to);
    }

    /// @notice The other way, for anyone: sells exactly `unbIn` UNB for at least `minUsdcOut` USDC.
    function swapUnbForUsdc(uint256 unbIn, uint256 minUsdcOut, address to)
        external
        nonReentrant
        returns (uint256 usdcOut)
    {
        usdcOut = _swap(_unb, _usdc, false, unbIn, minUsdcOut, to);
    }

    function _swap(IERC20 tin, IERC20 tout, bool usdcForUnb, uint256 amountIn, uint256 minOut, address to)
        private
        returns (uint256 amountOut)
    {
        if (to == address(0)) revert ZeroAddress();
        if (amountIn == 0) revert ZeroAmount();
        _snap();
        (uint256 rIn, uint256 rOut) = usdcForUnb ? (reserveUsdc, reserveUnb) : (reserveUnb, reserveUsdc);
        amountOut = _out(amountIn, rIn, rOut);
        if (amountOut == 0) revert NoLiquidity();
        if (amountOut < minOut) revert BelowMinimum();
        if (usdcForUnb) {
            reserveUsdc = rIn + amountIn;
            reserveUnb = rOut - amountOut;
        } else {
            reserveUnb = rIn + amountIn;
            reserveUsdc = rOut - amountOut;
        }
        tin.safeTransferFrom(msg.sender, address(this), amountIn);
        tout.safeTransfer(to, amountOut);
        emit Swapped(msg.sender, to, usdcForUnb, amountIn, amountOut);
    }
}
