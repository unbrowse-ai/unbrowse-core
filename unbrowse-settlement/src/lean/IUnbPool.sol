// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title The UNB/USDC pool, as Settlement sees it
/// @notice Every swap the protocol makes goes through one pool of UNB against USDC named in the Settlement contract
///         (R9.27): the burn buffer (`burnBatch`) and a route's held income bought for its bounty (`fundBounty`).
///         Settlement only ever buys UNB with USDC, an exact amount in, so this is all it asks of a pool. Any pool can
///         stand behind it, through an adapter if its own interface differs; the one this repository ships (`UnbPool`)
///         is a stand-in until the real one exists.
interface IUnbPool {
    /// @notice The USDC this pool trades. Settlement refuses a pool whose pair isn't its own.
    function usdc() external view returns (address);

    /// @notice The UNB this pool trades.
    function unb() external view returns (address);

    /// @notice The pool's USDC reserve. A burn batch swaps at most a share of it (R4.6).
    function reserveUsdc() external view returns (uint256);

    /// @notice The UNB `swapUsdcForUnb(usdcIn, …)` would pay right now, after the pool's fee.
    function quoteUnbOut(uint256 usdcIn) external view returns (uint256 unbOut);

    /// @notice Takes exactly `usdcIn` USDC from the caller and pays `to` the UNB it buys, at least `minUnbOut`, or
    ///         reverts. The caller approves the pool for `usdcIn` first.
    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to) external returns (uint256 unbOut);
}
