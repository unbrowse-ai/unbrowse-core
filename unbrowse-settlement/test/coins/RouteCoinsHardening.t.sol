// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinState, ICoinGraduation, IRouteCoins} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {MockGraduation, ReentrantUNB} from "./utils/CoinsMocks.sol";

/// @notice A fee recipient that refuses every call made to it.
contract RefusingRecipient {
    fallback() external payable {
        revert("no");
    }
}

/// @notice `RouteCoins` against the first audit's findings and its list of what the suite did not test: a graduation
///         that always fails or says no, the constructor's bounds, the largest and smallest amounts, the tax window's
///         edge seconds, same-timestamp orderings, and hostile fee recipients.
contract RouteCoinsHardeningTest is CoinsBase {
    // ─────────────────────────────────────────────────────────────── audit Medium 1: a graduation that never works

    /// A graduation that says it can seed but whose seed always reverts: the filling buy leaves the coin sold out, every
    /// retry fails, and every holder still gets out by selling into the curve, which reopens. Filled again, it is the
    /// same: nobody is ever trapped and the curve stays able to pay everyone.
    function test_a_permanently_failing_graduation_traps_nobody() public {
        (address coin, uint256 listerCoins) = _launch(lister, ENTRY, 1_000_000 ether);
        _warpBy(SNIPE_WINDOW);
        graduation.setMode(MockGraduation.Mode.Revert);
        uint256 fill = _fillAmount(coin);
        uint256 got = _buy(alice, coin, fill);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        for (uint256 i; i < 3; ++i) {
            _warpBy(30 days);
            vm.expectRevert(MockGraduation.Refused.selector);
            rc.graduate(coin);
        }
        vm.startPrank(alice);
        IERC20(coin).approve(address(rc), got);
        vm.expectEmit(true, false, false, false, address(rc));
        emit IRouteCoins.Reopened(coin);
        uint256 back = rc.sell(coin, got, 0, _now(), alice);
        vm.stopPrank();
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        assertGt(back, fill * 97 / 100); // two 1% fees and rounding
        assertGt(_sell(lister, coin, listerCoins), 0); // the launcher too
        (uint256 u, uint256 c) = _reserves(coin);
        assertEq(c, SUPPLY); // every coin back on the curve
        assertEq(u + rc.feesOf(platform), unb.balanceOf(address(rc))); // nothing lost, nothing stuck
        // Filled again: sold out again, and again nobody is stuck.
        uint256 again = _buy(bob, coin, _fillAmount(coin));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        assertGt(_sell(bob, coin, again), 0);
    }

    /// A sold-out coin whose graduation fails can be filled and reopened again and again; each round costs the one doing
    /// it two fees and gives nobody anything: there is nothing to farm.
    function test_reopening_and_refilling_farms_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 1_000_000 ether);
        _warpBy(SNIPE_WINDOW);
        graduation.setMode(MockGraduation.Mode.Revert);
        _fund(bob, 200_000_000 ether);
        uint256 start = unb.balanceOf(bob);
        uint256 last = start;
        for (uint256 i; i < 4; ++i) {
            uint256 fill = _fillAmount(coin);
            vm.prank(bob);
            uint256 got = rc.buy(coin, fill, 0, _now(), bob);
            assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
            _sell(bob, coin, got);
            assertLt(unb.balanceOf(bob), last); // every round loses
            last = unb.balanceOf(bob);
        }
        assertEq(start - last, rc.feesOf(platform) - 10_000 ether + _roundingKept(coin));
    }

    /// The UNB a round trip leaves in the curve beyond its opening reserve: rounding, which the curve keeps.
    function _roundingKept(address coin) private view returns (uint256) {
        (uint256 u,) = _reserves(coin);
        return u - 990_000 ether;
    }

    /// The filling buy asks graduation again with the reserves it would leave; told no, the fill does not happen,
    /// smaller buys and every sale still do, and the curve never sells out into a graduation that can't take it.
    function test_a_filling_buy_is_refused_when_graduation_says_no() public {
        (address coin, uint256 listerCoins) = _launch(lister, ENTRY, 1_000_000 ether);
        _warpBy(SNIPE_WINDOW);
        graduation.setMode(MockGraduation.Mode.Unseedable);
        uint256 fill = _fillAmount(coin);
        _fund(alice, fill);
        vm.prank(alice);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotSeedable.selector, coin));
        rc.buy(coin, fill, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        _buy(bob, coin, fill / 2);
        assertGt(_sell(lister, coin, listerCoins), 0);
    }

    /// A launch asks graduation about the coin's terminal reserves; a contract that says no, that doesn't answer, or
    /// that isn't there, launches nothing.
    function test_a_launch_is_refused_unless_graduation_says_yes() public {
        graduation.setMode(MockGraduation.Mode.Unseedable);
        _fund(lister, 1000 ether);
        address predicted = rc.predict(ENTRY); // read before the prank: an argument's call would spend it
        vm.prank(lister);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotSeedable.selector, predicted));
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);

        // A contract with code that has no `seedable` at all.
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduation = ICoinGraduation(address(settlement));
        rc = new RouteCoins(c);
        predicted = rc.predict(ENTRY);
        vm.startPrank(lister);
        unb.approve(address(rc), type(uint256).max);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotSeedable.selector, predicted));
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        vm.stopPrank();
        assertEq(rc.TERMINAL_UNB(), _terminal());
    }

    /// `⌈VU·(S + VC)/(H + VC)⌉ − VU`, as `CoinGraduation.terminalReserves` has it.
    function _terminal() private view returns (uint256) {
        uint256 vc = rc.VIRTUAL_COINS();
        return (VIRTUAL_UNB * (SUPPLY + vc) + rc.HELD() + vc - 1) / (rc.HELD() + vc) - VIRTUAL_UNB;
    }

    // ─────────────────────────────────────────────────────────────── audit Low: the constructor's bounds

    function test_the_constructor_bounds_every_number() public {
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.tradeFeeBps = 0;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.tradeFeeBps = 1001;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.snipeStartBps = 9001;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps) = (1000, 9000); // fee and tax would take a whole buy
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.snipeWindow = 0; // a tax with no window to fall over
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        (c.snipeStartBps, c.snipeWindow) = (0, 300); // a window with no tax
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.snipeWindow = 1 days + 1;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduationGas = 499_999;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduationGas = 10_000_001;
        _bad(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduationGas = type(uint256).max; // the audit's case: it used to make every filling buy revert
        _bad(c);
        c = _config(SUPPLY, 10_000, VIRTUAL_UNB);
        (c.graduation, c.graduationGas) = (ICoinGraduation(address(0)), 700_000); // gas with nothing to graduate
        _bad(c);
        // The edges themselves are accepted, and with no tax at all the window is zero.
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps, c.snipeWindow, c.graduationGas) = (1000, 8999, 1 days, 10_000_000);
        new RouteCoins(c);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        (c.tradeFeeBps, c.snipeStartBps, c.snipeWindow, c.graduationGas) = (1, 0, 0, 300_000);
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
        (q,,,) = rc.quoteBuy(coin, big); // the largest accepted fills the curve, and quotes it
        (, uint256 c) = _reserves(coin);
        assertEq(q, c - rc.HELD());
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

    /// A deployment at the largest numbers it accepts (supply and virtual UNB at 2^128 − 1, nothing held back) trades
    /// the largest amounts without overflowing anywhere.
    function test_near_overflow_reserves_trade_without_overflowing() public {
        RouteCoins.Config memory c = _config(type(uint128).max, 10_000, type(uint128).max);
        (c.graduation, c.graduationGas) = (ICoinGraduation(address(0)), 0);
        rc = new RouteCoins(c);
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

    /// Launch and fill at one timestamp: the fill pays the snipe tax in full, graduates in the same transaction, and the
    /// price record weighs none of it until time passes.
    function test_launch_then_fill_at_one_timestamp_pays_the_tax_and_graduates() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        assertEq(rc.snipeTaxBps(coin), SNIPE_START_BPS);
        uint256 fill = _fillAmount(coin);
        (,,, uint256 tax) = rc.quoteBuy(coin, fill);
        assertGt(tax, fill * 49 / 100);
        uint256 supply0 = unb.totalSupply() + fill;
        _buy(alice, coin, fill);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(supply0 - unb.totalSupply(), tax);
        assertEq(rc.observe(coin), 0); // nothing has held for a second yet
        assertEq(rc.lastTradeAt(coin), _now());
    }

    /// A launch whose own first buy fills the curve graduates in the launch, untaxed.
    function test_a_launch_that_fills_graduates_in_the_launch_untaxed() public {
        _fund(lister, 200_000_000 ether);
        uint256 supply0 = unb.totalSupply();
        vm.prank(lister);
        (address coin,) = rc.launch(ENTRY, 200_000_000 ether, 0, _now(), lister);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(unb.totalSupply(), supply0);
    }

    /// Fill, then reopen with a sale, at one timestamp (graduation failing): neither price weighs anything in the
    /// record; a second later the reopened price is the one that counts.
    function test_fill_and_reopen_at_one_timestamp_weigh_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(SNIPE_WINDOW);
        uint256 before = rc.observe(coin);
        graduation.setMode(MockGraduation.Mode.Revert);
        uint256 got = _buy(alice, coin, _fillAmount(coin));
        _sell(alice, coin, got);
        assertEq(rc.observe(coin), before);
        uint256 p = rc.priceOf(coin);
        _warpBy(10);
        assertEq(rc.observe(coin), before + p * 10);
    }

    // ─────────────────────────────────────────────────────────────── hostile fee recipients

    /// Trades never call the fee recipient: one that refuses every call changes nothing, and its fees wait for it.
    function test_a_refusing_fee_recipient_blocks_no_trade() public {
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.feeRecipient = address(new RefusingRecipient());
        rc = new RouteCoins(c);
        graduation.wire(address(rc), IERC20(address(unb)));
        vm.prank(lister);
        unb.approve(address(rc), type(uint256).max);
        (address coin, uint256 coins) = _launch(lister, ENTRY, 1000 ether);
        _sell(lister, coin, coins);
        assertGt(rc.feesOf(c.feeRecipient), 0);
    }

    /// A fee recipient that tries to withdraw twice through a UNB that calls back is refused the second time.
    function test_a_fee_recipient_reentering_its_withdrawal_is_refused() public {
        ReentrantUNB r = new ReentrantUNB();
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.unb = IERC20(address(r));
        rc = new RouteCoins(c);
        graduation.wire(address(rc), IERC20(address(r)));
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
