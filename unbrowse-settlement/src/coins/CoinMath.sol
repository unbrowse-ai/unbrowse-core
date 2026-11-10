// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ClankCurveMath} from "../../lib/clank/contracts/libraries/ClankCurveMath.sol";

/// @title The route-coin curve's arithmetic (`coin.curve`, `coin.snipe-tax`, `build.clank`)
/// @notice A constant-product curve against UNB with virtual reserves on both sides. The whole supply starts on the
///         curve; `held` of it is never sold there and seeds the pool at graduation. The virtual coin reserve
///         `held² / (supply − 2·held)` makes the curve's price as its last coin for sale sells equal the price of a pool
///         seeded with the curve's real UNB and the held coins.
/// @dev The quotes are Clank's (`lib/clank`, MIT, vendored byte for byte): outputs round down, required inputs and fees
///      round up, so every rounding error stays with the curve. This library only feeds them the deployment's numbers
///      and composes the buy that sells the curve out, as the Quint model's `quoteBuy` and `quoteSell` do
///      (`spec/coins/coins.qnt`, module `coins_current`).
library CoinMath {
    uint256 internal constant BPS = 10_000;
    uint256 internal constant PRICE_SCALE = 1e18;

    /// @notice A buy's terms. `used` UNB is taken from the buyer; `net` enters the curve; `fee` and `tax` are the rest.
    struct Buy {
        uint256 coinsOut;
        uint256 used;
        uint256 net;
        uint256 fee;
        uint256 tax;
    }

    /// @notice The coins held back for graduation: `supply · (1 − curve_share)`, rounded down.
    function heldOf(uint256 supply, uint256 curveShareBps) internal pure returns (uint256) {
        return Math.mulDiv(supply, BPS - curveShareBps, BPS);
    }

    /// @notice The virtual coin reserve `held² / (supply − 2·held)`, rounded down (Clank's `VIRTUAL_TOKENS`). Needs
    ///         `2·held < supply`.
    function virtualCoinsOf(uint256 supply, uint256 held) internal pure returns (uint256) {
        return Math.mulDiv(held, held, supply - 2 * held);
    }

    /// @notice `coin.snipe-tax`: `startBps` at launch, falling evenly to nothing at `window` seconds, in whole bps.
    function snipeTaxBps(uint256 startBps, uint256 window, uint256 elapsed) internal pure returns (uint256) {
        if (elapsed >= window) return 0;
        return startBps * (window - elapsed) / window;
    }

    /// @notice A buy of up to `unbIn` UNB at effective reserves `ur` (real + virtual UNB) and `cr` (real + virtual
    ///         coins), with `sellable` coins left for sale. The trade fee and the tax are both shares of the UNB used.
    ///         When `unbIn` would take every coin for sale, the buy takes exactly those and uses only the UNB they
    ///         need.
    function quoteBuy(uint256 ur, uint256 cr, uint256 sellable, uint256 unbIn, uint256 feeBps, uint256 taxBps)
        internal
        pure
        returns (Buy memory q)
    {
        q.used = unbIn;
        q.net = ClankCurveMath.netFromGross(unbIn, feeBps + taxBps);
        q.coinsOut = ClankCurveMath.buyOutput(ur, cr, q.net);
        if (q.coinsOut >= sellable) _fillTo(q, ur, cr, sellable, feeBps + taxBps);
        q.fee = ClankCurveMath.feeFromGross(q.used, feeBps);
        // The cut `used − net` is at least `used · cutBps / BPS` rounded up, so it covers the fee rounded up.
        q.tax = q.used - q.net - q.fee;
    }

    /// @dev The buy that takes every coin for sale: exactly `sellable`, for the net they need and its gross. Never above
    ///      the buyer's offer: its floored net already bought `sellable`, so it covers this net.
    function _fillTo(Buy memory q, uint256 ur, uint256 cr, uint256 sellable, uint256 cutBps) private pure {
        q.coinsOut = sellable;
        q.net = ClankCurveMath.requiredBuyInput(ur, cr, sellable);
        q.used = ClankCurveMath.grossFromNet(q.net, cutBps);
    }

    /// @notice The least UNB that buys at least `coinsOut` coins (`coinsOut ≤ sellable`): the net they need, rounded
    ///         up, grossed up for the fee and tax, rounded up.
    function unbForCoins(uint256 ur, uint256 cr, uint256 coinsOut, uint256 feeBps, uint256 taxBps)
        internal
        pure
        returns (uint256)
    {
        return ClankCurveMath.grossFromNet(ClankCurveMath.requiredBuyInput(ur, cr, coinsOut), feeBps + taxBps);
    }

    /// @notice A sale of `coinsIn` coins: the UNB they take off the curve (`gross`, never above the curve's real UNB
    ///         `realUnb`), the fee on it rounded up, and what the seller is paid.
    function quoteSell(uint256 ur, uint256 cr, uint256 realUnb, uint256 coinsIn, uint256 feeBps)
        internal
        pure
        returns (uint256 unbOut, uint256 fee, uint256 gross)
    {
        gross = Math.min(ClankCurveMath.sellOutput(ur, cr, coinsIn), realUnb);
        fee = ClankCurveMath.feeFromGross(gross, feeBps);
        unbOut = gross - fee;
    }

    /// @notice UNB per coin, scaled by `PRICE_SCALE`, at effective reserves `ur` and `cr`.
    function price(uint256 ur, uint256 cr) internal pure returns (uint256) {
        return Math.mulDiv(ur, PRICE_SCALE, cr);
    }
}
