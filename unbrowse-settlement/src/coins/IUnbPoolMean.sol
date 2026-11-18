// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title What the bounties ask of UNB's pool beyond `IUnbPool`: its mean price
/// @notice `IUnbPool.steadyQuoteUnbOut` refuses only a price pushed against a buyer of UNB; a price pushed the other way
///         (UNB made cheap inside the transaction) passes, and a settlement valued at it reserved several times the use
///         cap (audit round 2 M-1). The pool's own mean over its window is what no transaction can move.
interface IUnbPoolMean {
    /// @notice The UNB `usdcIn` USDC buys at the pool's mean price over its window (`meanPrice`), with no fee and no
    ///         price impact; zero while the pool has no mean yet. `V4UnbPool`: `usdcIn · meanPrice() / 2^96`;
    ///         `UnbPool`: `usdcIn · meanPrice() / 2^64`.
    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256 unbOut);
}
