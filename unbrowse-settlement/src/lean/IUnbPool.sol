// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title The UNB/USDC pool, as Settlement sees it
/// @notice Every swap the protocol makes goes through one pool of UNB against USDC named in the Settlement contract
///         (R9.27): the burn buffer's batches and `CoinFetch`'s buys for the route share. Settlement only ever buys UNB with USDC,
///         an exact amount in, so this is all it asks of a pool. Any pool can stand behind it, through an adapter if its
///         own interface differs; the one this repository ships (`UnbPool`) is a stand-in until the real one exists.
interface IUnbPool {
    /// @notice The USDC this pool trades. Settlement refuses a pool whose pair isn't its own.
    function usdc() external view returns (address);

    /// @notice The UNB this pool trades.
    function unb() external view returns (address);

    /// @notice The pool's USDC reserve, as it stands now. A burn batch's cap reads the steady one (`steadyReserveUsdc`).
    function reserveUsdc() external view returns (uint256);

    /// @notice The UNB `swapUsdcForUnb(usdcIn, …)` would pay right now, after the pool's fee.
    function quoteUnbOut(uint256 usdcIn) external view returns (uint256 unbOut);

    /// @notice The least USDC that buys at least `unbOut` UNB right now, after the pool's fee;
    ///         `type(uint256).max` when the pool can't pay that much UNB at any price.
    function quoteUsdcIn(uint256 unbOut) external view returns (uint256 usdcIn);

    /// @notice The pool's USDC reserve as it stood in an earlier block, or now if that is less: what Settlement sizes a
    ///         burn batch or a waiting swap by (R4.6). Nothing a transaction does to the pool raises it.
    function steadyReserveUsdc() external view returns (uint256);

    /// @notice `quoteUnbOut(usdcIn)`, or zero when the pool's price now gives a buyer of UNB less than it gave in an
    ///         earlier block by more than the pool's `MAX_DRIFT_BPS`, or when no earlier price is known. What Settlement
    ///         quotes and guards its swaps with: a transaction that pushed the price up first can't have Settlement buy
    ///         into it, since its quote, and the impact guard's, are then zero.
    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256 unbOut);

    /// @notice Takes exactly `usdcIn` USDC from the caller and pays `to` the UNB it buys, at least `minUnbOut`, or
    ///         reverts. The caller approves the pool for `usdcIn` first.
    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to) external returns (uint256 unbOut);
}
