// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";

/// @notice Fuzzed properties of one curve step at the spec's numbers (brief Part 3 item 1: rounding favours the curve).
contract RouteCoinsFuzzTest is CoinsBase {
    uint256 private constant MAX_IN = 200_000_000 ether; // more than fills a curve from any state

    address private coin;

    /// A coin at a fuzzed state: launched with `launchIn`, then bought by bob with `preIn`, `dt` seconds later.
    function _at(uint256 launchIn, uint256 preIn, uint256 dt) private {
        launchIn = bound(launchIn, 1 ether, 50_000_000 ether);
        (coin,) = _launch(lister, ENTRY, launchIn);
        _warpBy(bound(dt, 0, 2 * SNIPE_WINDOW));
        preIn = bound(preIn, 0, 50_000_000 ether);
        if (preIn >= 1 ether && rc.stateOf(coin) == CoinState.Trading) _buy(bob, coin, preIn);
        vm.assume(rc.stateOf(coin) == CoinState.Trading);
    }

    function testFuzz_a_buy_raises_the_price(uint256 launchIn, uint256 preIn, uint256 dt, uint256 unbIn) public {
        _at(launchIn, preIn, dt);
        unbIn = bound(unbIn, 1 ether, MAX_IN);
        uint256 p0 = rc.priceOf(coin);
        (uint256 k0) = _k();
        _buy(alice, coin, unbIn);
        if (rc.stateOf(coin) != CoinState.Trading) return; // graduated: priced by the pool from here
        assertGt(rc.priceOf(coin), p0);
        assertGe(_k(), k0);
    }

    function testFuzz_a_sale_lowers_the_price(uint256 launchIn, uint256 preIn, uint256 dt, uint256 share) public {
        _at(launchIn, preIn, dt);
        uint256 held = IERC20(coin).balanceOf(lister);
        uint256 n = bound(share, 1, held);
        (uint256 q,) = rc.quoteSell(coin, n);
        vm.assume(q > 0);
        uint256 p0 = rc.priceOf(coin);
        uint256 k0 = _k();
        _sell(lister, coin, n);
        assertLe(rc.priceOf(coin), p0);
        assertGe(_k(), k0);
    }

    /// A buy and an immediate sale of everything it bought never return more than was paid.
    function testFuzz_buy_then_sell_never_profits(uint256 launchIn, uint256 preIn, uint256 dt, uint256 unbIn) public {
        _at(launchIn, preIn, dt);
        unbIn = bound(unbIn, 1 ether, MAX_IN);
        (, uint256 used,,) = rc.quoteBuy(coin, unbIn);
        uint256 got = _buy(alice, coin, unbIn);
        vm.assume(rc.stateOf(coin) == CoinState.Trading); // a filled curve trades no more on it
        uint256 back = _sell(alice, coin, got);
        assertLt(back, used);
    }

    /// Coins out round down, the net rounds down, the fee rounds up, and the parts add up to the UNB used.
    function testFuzz_a_buy_rounds_for_the_curve(uint256 launchIn, uint256 preIn, uint256 dt, uint256 unbIn) public {
        _at(launchIn, preIn, dt);
        unbIn = bound(unbIn, 1, MAX_IN);
        (uint256 ur, uint256 cr) = _effective(coin);
        uint256 taxBps = rc.snipeTaxBps(coin);
        (uint256 out, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, unbIn);
        uint256 net = used - fee - tax;
        assertLe(used, unbIn);
        // out ≤ net · cr / (ur + net) exactly: the buyer never gets a fraction of a coin it did not pay for.
        assertLe(out * (ur + net), net * cr);
        // fee = ⌈used · 1%⌉.
        assertGe(fee * 10_000, used * TRADE_FEE_BPS);
        if (fee > 0) assertLt((fee - 1) * 10_000, used * TRADE_FEE_BPS);
        // net ≤ used · (1 − fee − tax): the curve takes no more of the UNB than the rates leave it.
        assertLe(net * 10_000, used * (10_000 - TRADE_FEE_BPS - taxBps));
    }

    /// A sale's gross rounds down and never exceeds the curve's real UNB; the fee on it rounds up.
    function testFuzz_a_sale_rounds_for_the_curve(uint256 launchIn, uint256 preIn, uint256 dt, uint256 share) public {
        _at(launchIn, preIn, dt);
        uint256 n = bound(share, 1, IERC20(coin).balanceOf(lister));
        (uint256 ur, uint256 cr) = _effective(coin);
        (uint256 realUnb,) = _reserves(coin);
        (uint256 out, uint256 fee) = rc.quoteSell(coin, n);
        uint256 gross = out + fee;
        assertLe(gross * (cr + n), ur * n);
        assertLe(gross, realUnb);
        assertGe(fee * 10_000, gross * TRADE_FEE_BPS);
    }

    /// `quoteUnbForCoins(n)` is the least UNB that buys `n`: it buys at least `n`, and one unit less buys fewer.
    function testFuzz_quote_unb_for_coins_is_the_least_that_buys_them(
        uint256 launchIn,
        uint256 preIn,
        uint256 dt,
        uint256 want
    ) public {
        _at(launchIn, preIn, dt);
        (, uint256 c) = _reserves(coin);
        uint256 n = bound(want, 1, c - rc.HELD());
        uint256 g = rc.quoteUnbForCoins(coin, n);
        (uint256 out,,,) = rc.quoteBuy(coin, g);
        assertGe(out, n);
        (uint256 less,,,) = rc.quoteBuy(coin, g - 1);
        assertLt(less, n);
        assertEq(_buy(alice, coin, g), out);
    }

    function testFuzz_the_snipe_tax_falls_evenly(uint256 a, uint256 b) public {
        (coin,) = _launch(lister, ENTRY, 1 ether);
        uint256 t0 = _now();
        a = bound(a, 0, 2 * SNIPE_WINDOW);
        b = bound(b, a, 2 * SNIPE_WINDOW);
        vm.warp(t0 + a);
        uint256 ta = rc.snipeTaxBps(coin);
        assertEq(ta, a >= SNIPE_WINDOW ? 0 : SNIPE_START_BPS * (SNIPE_WINDOW - a) / SNIPE_WINDOW);
        vm.warp(t0 + b);
        assertLe(rc.snipeTaxBps(coin), ta);
    }

    /// The launch's buy is the curve's formula at the opening reserves, with no tax whenever it is made.
    function testFuzz_the_launch_buy_is_the_formula(uint256 unbIn) public {
        unbIn = bound(unbIn, 1 ether, 50_000_000 ether);
        uint256 fee = (unbIn * TRADE_FEE_BPS + 9999) / 10_000;
        uint256 net = unbIn * (10_000 - TRADE_FEE_BPS) / 10_000;
        uint256 cr = SUPPLY + rc.VIRTUAL_COINS();
        uint256 expected = net * cr / (VIRTUAL_UNB + net);
        if (expected > SUPPLY - rc.HELD()) return; // a launch that fills: covered in the unit tests
        (, uint256 out) = _launch(lister, ENTRY, unbIn);
        assertEq(out, expected);
        assertEq(rc.feesOf(platform), fee);
        assertEq(fee + net, unbIn);
    }

    function _k() private view returns (uint256) {
        (uint256 ur, uint256 cr) = _effective(coin);
        return ur * cr;
    }
}
