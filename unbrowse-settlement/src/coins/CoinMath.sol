// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ClankCurveMath} from "../../lib/clank/contracts/libraries/ClankCurveMath.sol";

/// @title The route-coin curve's arithmetic (`coin.curve`, `coin.snipe-tax`, `build.clank`)
/// @notice A constant-product curve against UNB with virtual UNB. The whole supply starts on the curve and every coin
///         on it is for sale; with no virtual coins, a buy of any size gets fewer coins than are left, so the curve never
///         runs out (its price rises without bound towards its last coin).
/// @dev The quotes are Clank's (`lib/clank`, MIT, vendored byte for byte): outputs round down, required inputs and fees
///      round up, so every rounding error stays with the curve. This library only feeds them the deployment's numbers,
///      as the Quint model's `quoteBuy` and `quoteSell` do (`spec/coins/coins.qnt`, module `coins_current`).
library CoinMath {
    uint256 internal constant BPS = 10_000;
    uint256 internal constant PRICE_SCALE = 1e18;

    /// @notice A buy's terms: all the UNB offered is taken from the buyer; `net` enters the curve; `fee` and `tax` are
    ///         the rest.
    struct Buy {
        uint256 coinsOut;
        uint256 net;
        uint256 fee;
        uint256 tax;
    }

    /// @notice `coin.snipe-tax`: `startBps` at launch, falling evenly to nothing at `window` seconds, in whole bps.
    function snipeTaxBps(uint256 startBps, uint256 window, uint256 elapsed) internal pure returns (uint256) {
        if (elapsed >= window) return 0;
        return startBps * (window - elapsed) / window;
    }

    /// @notice A buy of `unbIn` UNB at effective reserves `ur` (real + virtual UNB) and `cr` (the coins on the curve).
    ///         The trade fee and the tax are both shares of the UNB offered. `coinsOut = ⌊net·cr/(ur + net)⌋ < cr`:
    ///         no buy takes the last coin, so there is never a rest to refund.
    function quoteBuy(uint256 ur, uint256 cr, uint256 unbIn, uint256 feeBps, uint256 taxBps)
        internal
        pure
        returns (Buy memory q)
    {
        q.net = ClankCurveMath.netFromGross(unbIn, feeBps + taxBps);
        q.coinsOut = ClankCurveMath.buyOutput(ur, cr, q.net);
        q.fee = ClankCurveMath.feeFromGross(unbIn, feeBps);
        // The cut `unbIn − net` is at least `unbIn · cutBps / BPS` rounded up, so it covers the fee rounded up.
        q.tax = unbIn - q.net - q.fee;
    }

    /// @notice The least UNB that buys at least `coinsOut` coins (`coinsOut < cr`): the net they need, rounded up,
    ///         grossed up for the fee and tax, rounded up.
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
