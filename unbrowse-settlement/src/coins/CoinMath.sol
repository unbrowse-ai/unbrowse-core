// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";

/// @title The route-coin curve's arithmetic (R6.4, spec §101 item 3)
/// @notice A constant-product curve against UNB with virtual reserves on both sides. `CURVE` of the supply is for sale;
///         `HELD` is held back to seed the coin's UNB pool at graduation. The virtual coin reserve is set so that the
///         curve's price when its last coin sells equals the price the pool opens at: `V = HELD² / (CURVE − HELD)`.
/// @dev Ported from Clank's `ClankCurveMath` and `ClankMigrationMath` (MIT; recovered byte for byte in
///      lalalune/daosfun-source, clank/verified/target-factory/sources/contracts/libraries). Kept: the virtual-reserve
///      quotes, rounding that favours the curve's solvency (outputs down, required inputs and fees up), and the
///      square-root price. Changed: the supply split is Unbrowse's own (`route_coin.supply`, `route_coin.curve_share`),
///      and the virtual UNB reserve is a constant of the deployment (`route_coin.virtual_unb`), not a launcher's choice.
library CoinMath {
    error ZeroAmount();
    error UnsupportedPrice();

    uint256 internal constant BPS = 10_000;
    /// @notice `route_coin.supply`: 1,000,000,000 coins of 18 decimals.
    uint256 internal constant SUPPLY = 1_000_000_000 ether;
    /// @notice The coins held back to seed the pool: `1 − route_coin.curve_share` = 22% of supply.
    uint256 internal constant HELD = 220_000_000 ether;
    /// @notice The coins for sale on the curve: `route_coin.curve_share` = 78% of supply.
    uint256 internal constant CURVE = SUPPLY - HELD;
    /// @notice The virtual coin reserve, `HELD² / (CURVE − HELD)`, rounded down by less than one base unit.
    uint256 internal constant VIRTUAL_COINS = HELD * HELD / (CURVE - HELD);

    /// @notice The real UNB the curve holds once its last coin sells, net of fees: `virtualUnb · (CURVE − HELD) / HELD`.
    function graduationReserve(uint256 virtualUnb) internal pure returns (uint256) {
        return Math.mulDiv(virtualUnb, CURVE - HELD, HELD);
    }

    function feeFromGross(uint256 gross, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(gross, feeBps, BPS, Math.Rounding.Ceil);
    }

    function netFromGross(uint256 gross, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(gross, BPS - feeBps, BPS);
    }

    function grossFromNet(uint256 net, uint256 feeBps) internal pure returns (uint256) {
        return Math.mulDiv(net, BPS, BPS - feeBps, Math.Rounding.Ceil);
    }

    /// @notice Coins out for `netIn` UNB entering a curve whose effective reserves are `unbReserve` and `coinReserve`.
    function buyOutput(uint256 unbReserve, uint256 coinReserve, uint256 netIn) internal pure returns (uint256) {
        return Math.mulDiv(netIn, coinReserve, unbReserve + netIn);
    }

    /// @notice The net UNB needed to take exactly `coinsOut`, rounded up.
    function requiredBuyInput(uint256 unbReserve, uint256 coinReserve, uint256 coinsOut)
        internal
        pure
        returns (uint256)
    {
        return Math.mulDiv(unbReserve, coinsOut, coinReserve - coinsOut, Math.Rounding.Ceil);
    }

    /// @notice Gross UNB out for `coinsIn` coins returned to the curve, rounded down.
    function sellOutput(uint256 unbReserve, uint256 coinReserve, uint256 coinsIn) internal pure returns (uint256) {
        return Math.mulDiv(unbReserve, coinsIn, coinReserve + coinsIn);
    }

    /// @notice The price of one coin in UNB, scaled by 1e18, at effective reserves `unbReserve` and `coinReserve`.
    function price(uint256 unbReserve, uint256 coinReserve) internal pure returns (uint256) {
        return Math.mulDiv(unbReserve, 1e18, coinReserve);
    }

    /// @notice Uniswap's Q64.96 square-root price for an amount1/amount0 ratio: `floor(sqrt(amount1 / amount0) · 2^96)`.
    function sqrtPriceX96(uint256 amount0, uint256 amount1) internal pure returns (uint160 result) {
        if (amount0 == 0 || amount1 == 0) revert ZeroAmount();
        if (amount0 > type(uint192).max || amount1 < (amount0 << 64)) {
            uint256 root = Math.sqrt(Math.mulDiv(amount1, 1 << 192, amount0));
            if (root > type(uint160).max) revert UnsupportedPrice();
            return uint160(root);
        }
        if (amount0 <= type(uint128).max && amount1 >= (amount0 << 128)) revert UnsupportedPrice();
        uint256 rootX64 = Math.sqrt(Math.mulDiv(amount1, 1 << 128, amount0));
        if (rootX64 > type(uint128).max) revert UnsupportedPrice();
        result = uint160(rootX64 << 32);
    }
}
