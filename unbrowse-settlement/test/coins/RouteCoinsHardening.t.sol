// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {ReentrantUNB} from "./utils/CoinsMocks.sol";

/// @notice A fee recipient that refuses every call made to it.
contract RefusingRecipient {
    fallback() external payable {
        revert("no");
    }
}

/// @notice `RouteCoins` against the first audit's list of what the suite did not test: the constructor's bounds, the
///         largest and smallest amounts, the tax window's edge seconds, same-timestamp orderings, and hostile fee
///         recipients.
contract RouteCoinsHardeningTest is CoinsBase {
    // ─────────────────────────────────────────────────────────────── audit Low: the constructor's bounds

    function test_the_constructor_bounds_every_number() public {
        RouteCoins.Config memory c = _config(SUPPLY, VIRTUAL_UNB);
        c.tradeFeeBps = 0;
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.tradeFeeBps = 1001;
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.snipeStartBps = 9001;
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps) = (1000, 9000); // fee and tax would take a whole buy
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.snipeWindow = 0; // a tax with no window to fall over
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        (c.snipeStartBps, c.snipeWindow) = (0, 300); // a window with no tax
        _bad(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.snipeWindow = 1 days + 1;
        _bad(c);
        // The edges themselves are accepted, and with no tax at all the window is zero.
        c = _config(SUPPLY, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps, c.snipeWindow) = (1000, 8999, 1 days);
        new RouteCoins(c);
        c = _config(SUPPLY, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps, c.snipeWindow) = (1, 0, 0);
        new RouteCoins(c);
    }

    function _bad(RouteCoins.Config memory c) private {
        vm.expectRevert(RouteCoins.BadConfig.selector);
        new RouteCoins(c);
    }

    // ─────────────────────────────────────────────────────────────── the largest and smallest amounts

    function test_the_largest_amounts_are_quoted_or_refused_cleanly() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 1000 ether);
        uint256 max = type(uint256).max;
        uint256 big = rc.MAX_AMOUNT();
        (uint256 q,,,) = rc.quoteBuy(coin, max);
        assertEq(q, 0);
        (uint256 s,) = rc.quoteSell(coin, max);
        assertEq(s, 0);
        assertEq(rc.quoteUnbForCoins(coin, max), max);
        (q,,,) = rc.quoteBuy(coin, big); // the largest accepted is quoted, and buys less than the curve holds
        (, uint256 c) = _reserves(coin);
        assertGt(q, 0);
        assertLt(q, c);
        (s,) = rc.quoteSell(coin, big); // more coins than exist: capped at the curve's real UNB
        (uint256 u,) = _reserves(coin);
        assertLe(s, u);
        vm.startPrank(lister);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.AmountTooLarge.selector, max));
        rc.buy(coin, max, 0, _now(), lister);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.AmountTooLarge.selector, max));
        rc.sell(coin, max, 0, _now(), lister);
        vm.stopPrank();
        vm.prank(lister2);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.AmountTooLarge.selector, max));
        rc.launch(ENTRY2, max, 0, _now(), lister2);
        assertGt(coins, 0);
    }

    /// A deployment at the largest numbers it accepts (supply and virtual UNB at 2^128 − 1) trades the largest amounts
    /// without overflowing anywhere.
    function test_near_overflow_reserves_trade_without_overflowing() public {
        rc = new RouteCoins(_config(type(uint128).max, type(uint128).max));
        uint256 big = type(uint128).max;
        unb.faucet(lister, big);
        vm.startPrank(lister);
        unb.approve(address(rc), type(uint256).max);
        (address coin, uint256 out) = rc.launch(ENTRY, big, 0, _now(), lister);
        IERC20(coin).approve(address(rc), out);
        uint256 back = rc.sell(coin, out, 0, _now(), lister);
        vm.stopPrank();
        assertLt(back, big);
        assertGt(rc.observe(coin) + rc.priceOf(coin), 0);
    }

    function test_one_wei_everywhere_is_refused_or_harmless() public {
        _fund(lister, 1);
        vm.prank(lister);
        vm.expectRevert(RouteCoins.NothingBought.selector);
        rc.launch(ENTRY, 1, 0, _now(), lister);
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _fund(alice, 1);
        vm.prank(alice);
        vm.expectRevert(RouteCoins.NothingBought.selector);
        rc.buy(coin, 1, 0, _now(), alice);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), 1);
        vm.expectRevert(RouteCoins.NothingSold.selector);
        rc.sell(coin, 1, 0, _now(), lister);
        vm.stopPrank();
        (uint256 q,,,) = rc.quoteBuy(coin, 1);
        assertEq(q, 0);
        assertLt(rc.quoteUnbForCoins(coin, 1), type(uint256).max); // one coin-wei has a price
        // A fee of one wei is withdrawn like any other.
        _buy(bob, coin, 100); // a 1% fee rounded up: one wei
        assertGe(rc.feesOf(platform), 1);
    }

    // ─────────────────────────────────────────────────────────────── the tax window's edges and same-timestamp orders

    function test_the_snipe_tax_at_the_windows_edge_seconds() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 t0 = _now();
        uint256[4] memory at = [uint256(1), 150, 299, 300];
        uint256[4] memory bps = [uint256(4983), 2500, 16, 0];
        for (uint256 i; i < 4; ++i) {
            vm.warp(t0 + at[i]);
            assertEq(rc.snipeTaxBps(coin), bps[i]);
            (,,, uint256 tax) = rc.quoteBuy(coin, 10_000 ether);
            uint256 supply0 = unb.totalSupply() + 10_000 ether;
            _buy(alice, coin, 10_000 ether);
            assertEq(supply0 - unb.totalSupply(), tax);
            assertEq(tax, 10_000 ether * bps[i] / 10_000);
        }
    }

    /// Launch and a large buy at one timestamp: the buy pays the snipe tax in full, and the price record weighs none of
    /// it until time passes.
    function test_launch_then_a_large_buy_at_one_timestamp_pays_the_tax_and_weighs_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        assertEq(rc.snipeTaxBps(coin), SNIPE_START_BPS);
        uint256 big = 200_000_000 ether;
        (,,, uint256 tax) = rc.quoteBuy(coin, big);
        assertGt(tax, big * 49 / 100);
        uint256 supply0 = unb.totalSupply() + big;
        _buy(alice, coin, big);
        assertEq(supply0 - unb.totalSupply(), tax);
        assertEq(rc.observe(coin), 0); // nothing has held for a second yet
        assertEq(rc.lastTradeAt(coin), _now());
    }

    /// A launch's own first buy is untaxed, however large.
    function test_a_large_launch_buy_is_untaxed() public {
        _fund(lister, 200_000_000 ether);
        uint256 supply0 = unb.totalSupply();
        vm.prank(lister);
        (address coin,) = rc.launch(ENTRY, 200_000_000 ether, 0, _now(), lister);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        assertEq(unb.totalSupply(), supply0);
    }

    /// A large buy and its sale at one timestamp: neither price weighs anything in the record; a second later the price
    /// after the sale is the one that counts.
    function test_a_large_buy_and_its_sale_at_one_timestamp_weigh_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(SNIPE_WINDOW);
        uint256 before = rc.observe(coin);
        uint256 got = _buy(alice, coin, 200_000_000 ether);
        _sell(alice, coin, got);
        assertEq(rc.observe(coin), before);
        uint256 p = rc.priceOf(coin);
        _warpBy(10);
        assertEq(rc.observe(coin), before + p * 10);
    }

    // ─────────────────────────────────────────────────────────────── hostile fee recipients

    /// Trades never call the fee recipient: one that refuses every call changes nothing, and its fees wait for it.
    function test_a_refusing_fee_recipient_blocks_no_trade() public {
        RouteCoins.Config memory c = _config(SUPPLY, VIRTUAL_UNB);
        c.feeRecipient = address(new RefusingRecipient());
        rc = new RouteCoins(c);
        vm.prank(lister);
        unb.approve(address(rc), type(uint256).max);
        (address coin, uint256 coins) = _launch(lister, ENTRY, 1000 ether);
        _sell(lister, coin, coins);
        assertGt(rc.feesOf(c.feeRecipient), 0);
    }

    /// A fee recipient that tries to withdraw twice through a UNB that calls back is refused the second time.
    function test_a_fee_recipient_reentering_its_withdrawal_is_refused() public {
        ReentrantUNB r = new ReentrantUNB();
        RouteCoins.Config memory c = _config(SUPPLY, VIRTUAL_UNB);
        c.unb = IERC20(address(r));
        rc = new RouteCoins(c);
        r.mint(lister, 1000 ether);
        vm.startPrank(lister);
        r.approve(address(rc), type(uint256).max);
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        vm.stopPrank();
        bytes[] memory calls = new bytes[](1);
        calls[0] = abi.encodeCall(RouteCoins.withdrawFees, ());
        r.arm(address(rc), calls);
        vm.prank(platform);
        rc.withdrawFees();
        assertEq(r.succeeded(), 0);
        assertEq(bytes4(r.errors(0)), ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector);
        assertEq(rc.feesOf(platform), 0);
        assertEq(r.balanceOf(platform), 10 ether);
    }
}
