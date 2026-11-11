// SPDX-License-Identifier: MIT
pragma solidity ^0.8.26;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";

/// @title Clank bonding-curve mathematics
/// @notice Contains fee conversions and virtual-reserve XYK quote functions.
/// @dev Rounding deliberately favours protocol solvency: outputs round down while required
/// inputs and fees round up.
library ClankCurveMath {
    uint256 internal constant BPS = 10_000;

    /// @notice Calculates a fee included in a gross amount.
    /// @param grossAmount Total amount including the fee.
    /// @param feeBps Fee rate in basis points.
    /// @return Fee amount rounded up.
    function feeFromGross(uint256 grossAmount, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(grossAmount, feeBps, BPS, Math.Rounding.Ceil);
    }

    /// @notice Converts a gross amount into the amount available after its included fee.
    /// @param grossAmount Total amount including the fee.
    /// @param feeBps Fee rate in basis points.
    /// @return Net amount rounded down.
    function netFromGross(uint256 grossAmount, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(grossAmount, BPS - feeBps, BPS);
    }

    /// @notice Calculates the gross amount required to produce an exact net amount.
    /// @param netAmount Amount that must remain after the fee.
    /// @param feeBps Fee rate in basis points.
    /// @return Gross amount rounded up.
    function grossFromNet(uint256 netAmount, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(netAmount, BPS, BPS - feeBps, Math.Rounding.Ceil);
    }

    /// @notice Quotes token output for a net quote-asset input.
    /// @param effectiveQuote Virtual plus tracked real quote reserve before the trade.
    /// @param tokenReserve Virtual plus tracked real token reserve before the trade.
    /// @param netQuoteIn Quote amount entering the pricing reserve after fees.
    /// @return Token output rounded down.
    function buyOutput(uint256 effectiveQuote, uint256 tokenReserve, uint256 netQuoteIn)
        internal
        pure
        returns (uint256)
    {
        return Math.mulDiv(netQuoteIn, tokenReserve, effectiveQuote + netQuoteIn);
    }

    /// @notice Quotes the net quote input required for an exact token output.
    /// @param effectiveQuote Virtual plus tracked real quote reserve before the trade.
    /// @param tokenReserve Virtual plus tracked real token reserve before the trade.
    /// @param tokensOut Exact token amount requested.
    /// @return Required quote input rounded up.
    function requiredBuyInput(uint256 effectiveQuote, uint256 tokenReserve, uint256 tokensOut)
        internal
        pure
        returns (uint256)
    {
        return Math.mulDiv(effectiveQuote, tokensOut, tokenReserve - tokensOut, Math.Rounding.Ceil);
    }

    /// @notice Quotes gross quote output for a token input.
    /// @param effectiveQuote Virtual plus tracked real quote reserve before the trade.
    /// @param tokenReserve Virtual plus tracked real token reserve before the trade.
    /// @param tokensIn Token amount entering the reserve.
    /// @return Gross quote output rounded down.
    function sellOutput(uint256 effectiveQuote, uint256 tokenReserve, uint256 tokensIn)
        internal
        pure
        returns (uint256)
    {
        return Math.mulDiv(effectiveQuote, tokensIn, tokenReserve + tokensIn);
    }
}
