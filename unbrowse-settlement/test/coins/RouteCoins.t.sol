// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Errors} from "@openzeppelin/contracts/interfaces/IERC6093.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {RouteCoin} from "../../src/coins/RouteCoin.sol";
import {CoinState, ICoinSettlement, IRouteCoins} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {Permit2Pull} from "../../src/lean/Permit2Pull.sol";

/// @notice Every function of `RouteCoins` and `RouteCoin`, and every revert.
contract RouteCoinsTest is CoinsBase {
    // ─────────────────────────────────────────────────────────────── constructor

    function test_constructor_fixes_the_spec_numbers() public view {
        assertEq(rc.SUPPLY(), SUPPLY);
        assertEq(rc.VIRTUAL_UNB(), VIRTUAL_UNB);
        assertEq(rc.TRADE_FEE_BPS(), 100);
        assertEq(rc.SNIPE_START_BPS(), 5000);
        assertEq(rc.SNIPE_WINDOW(), 300);
        assertEq(rc.UNB(), address(unb));
        assertEq(address(rc.SETTLEMENT()), address(settlement));
        assertEq(rc.BOUNTIES(), bounties);
        assertEq(rc.FEE_RECIPIENT(), platform);
        assertEq(RouteCoin(rc.IMPLEMENTATION()).FACTORY(), address(rc));
    }

    function test_constructor_refuses_zero_addresses() public {
        RouteCoins.Config memory c = _config(SUPPLY, VIRTUAL_UNB);
        c.unb = IERC20(address(0));
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.settlement = ICoinSettlement(address(0));
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.bounties = address(0);
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.feeRecipient = address(0);
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
    }

    function test_constructor_refuses_bad_numbers() public {
        _expectBadDeploy(_config(0, VIRTUAL_UNB), RouteCoins.BadConfig.selector);
        _expectBadDeploy(_config(uint256(type(uint128).max) + 1, VIRTUAL_UNB), RouteCoins.BadConfig.selector);
        _expectBadDeploy(_config(SUPPLY, 0), RouteCoins.BadConfig.selector);
        _expectBadDeploy(_config(SUPPLY, uint256(type(uint128).max) + 1), RouteCoins.BadConfig.selector);
        RouteCoins.Config memory c = _config(SUPPLY, VIRTUAL_UNB);
        c.snipeStartBps = 9900; // fee + tax would take every unit of a buy
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.tradeFeeBps = 0;
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
        c = _config(SUPPLY, VIRTUAL_UNB);
        c.snipeWindow = 0; // a tax with no window to fall over
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
    }

    // ─────────────────────────────────────────────────────────────── the top of the curve

    /// @notice The whole supply is on the curve and there are no virtual coins, so a buy gets
    ///         `⌊net·coins/(unb + virtualUnb + net)⌋`, always fewer than the coins left: the most UNB one trade takes,
    ///         after as much UNB as exists has bought, still leaves coins on the curve, takes all its UNB (there is no
    ///         rest to refund), and the coin trades on. The model's `quoteBuy` with no holdback is the same rule.
    function test_the_curve_never_runs_out_a_buy_of_any_size_leaves_coins_on_it() public {
        (address coin,) = _launch(lister, ENTRY, 1_000_000_000 ether); // as much UNB as exists
        uint256 most = rc.MAX_AMOUNT();
        uint256 got = _buy(alice, coin, most);
        (uint256 u, uint256 c) = _reserves(coin);
        assertGt(c, 0, "coins left on the curve");
        assertEq(unb.balanceOf(alice), 0, "all of it taken, nothing to refund");
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        assertEq(rc.quoteUnbForCoins(coin, c), type(uint256).max, "the last coin is never for sale");
        assertLe(u, unb.balanceOf(address(rc)));
        // So high a price buys nothing for a million UNB; sold back, the coin trades on.
        _fund(bob, 1_000_000 ether);
        vm.prank(bob);
        vm.expectRevert(RouteCoins.NothingBought.selector);
        rc.buy(coin, 1_000_000 ether, 0, _now(), bob);
        assertGt(_sell(alice, coin, got), 0);
        assertGt(_buy(bob, coin, 1_000_000 ether), 0, "and it trades on");
    }

    // ─────────────────────────────────────────────────────────────── launch

    function test_launch_by_the_credited_contributor() public {
        address predicted = rc.predict(ENTRY);
        assertEq(predicted.code.length, 0);
        // 1% fee rounded up, the net floored into the opening reserves, no tax.
        uint256 fee = 3000 ether;
        uint256 net = 297_000 ether;
        uint256 expected = net * SUPPLY / (VIRTUAL_UNB + net);
        _fund(lister, 300_000 ether);
        vm.expectEmit(true, true, true, true, address(rc));
        emit IRouteCoins.Launched(ENTRY, predicted, lister);
        vm.prank(lister);
        (address coin, uint256 out) = rc.launch(ENTRY, 300_000 ether, expected, _now(), lister);

        assertEq(coin, predicted);
        assertEq(out, expected);
        assertEq(rc.coinOf(ENTRY), coin);
        assertEq(rc.entryOf(coin), ENTRY);
        assertEq(RouteCoin(coin).entryId(), ENTRY);
        assertEq(IERC20(coin).totalSupply(), SUPPLY);
        assertEq(IERC20(coin).balanceOf(lister), out);
        assertEq(IERC20(coin).balanceOf(address(rc)), SUPPLY - out);
        (CoinState s, uint64 launchedAt, uint256 u, uint256 c) = rc.curveOf(coin);
        assertEq(uint8(s), uint8(CoinState.Trading));
        assertEq(launchedAt, _now());
        assertEq(u, net);
        assertEq(c, SUPPLY - out);
        assertEq(rc.feesOf(platform), fee);
        assertEq(unb.balanceOf(lister), 0);
        assertEq(unb.balanceOf(address(rc)), net + fee);
    }

    function test_the_launch_buy_pays_no_snipe_tax() public {
        uint256 supplyBefore = unb.totalSupply() + 300_000 ether;
        (address coin,) = _launch(lister, ENTRY, 300_000 ether);
        assertEq(unb.totalSupply(), supplyBefore); // nothing burned
        assertEq(rc.snipeTaxBps(coin), SNIPE_START_BPS); // while a later buy now would pay the whole start
    }

    function test_launch_by_the_bounty_contract() public {
        _fund(bounties, 1000 ether);
        vm.prank(bounties);
        (address coin, uint256 out) = rc.launch(ENTRY, 1000 ether, 0, _now(), bounties);
        assertEq(IERC20(coin).balanceOf(bounties), out);
        assertGt(out, 0);
    }

    function test_launch_refuses_anyone_else() public {
        _fund(stranger, 1000 ether);
        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), stranger);
        vm.prank(lister2); // a contributor, but of another entry
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister2);
    }

    function test_launch_refuses_an_entry_that_is_not_live() public {
        settlement.setEntry(ENTRY, lister, false);
        _fund(lister, 1000 ether);
        vm.prank(lister);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotLive.selector, ENTRY));
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        bytes32 unknown = keccak256("never listed");
        vm.prank(bounties);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotLive.selector, unknown));
        rc.launch(unknown, 1000 ether, 0, _now(), bounties);
    }

    function test_an_entry_launches_once() public {
        _launch(lister, ENTRY, 1000 ether);
        _fund(lister, 1000 ether);
        vm.prank(lister);
        vm.expectRevert(RouteCoins.AlreadyLaunched.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        _fund(bounties, 1000 ether);
        vm.prank(bounties);
        vm.expectRevert(RouteCoins.AlreadyLaunched.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), bounties);
    }

    function test_launch_refuses_bad_terms() public {
        _fund(lister, 1000 ether);
        vm.startPrank(lister);
        vm.expectRevert(RouteCoins.PastDeadline.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now() - 1, lister);
        vm.expectRevert(RouteCoins.ZeroAmount.selector);
        rc.launch(ENTRY, 0, 0, _now(), lister);
        vm.expectRevert(RouteCoins.ZeroAddress.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), address(0));
        vm.expectRevert(RouteCoins.NothingBought.selector); // one wei nets nothing after the fee: no coin without a buy
        rc.launch(ENTRY, 1, 0, _now(), lister);
        uint256 out = 1000 ether * 9900 / 10_000 * SUPPLY / (VIRTUAL_UNB + 990 ether);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.Slippage.selector, out, out + 1));
        rc.launch(ENTRY, 1000 ether, out + 1, _now(), lister);
        vm.stopPrank();
        assertEq(rc.coinOf(ENTRY), address(0)); // every refusal left nothing on chain
        assertEq(rc.predict(ENTRY).code.length, 0);
    }

    // ─────────────────────────────────────────────────────────────── the coin

    function test_the_coin_is_a_plain_erc20() public {
        (address coin, uint256 out) = _launch(lister, ENTRY, 1000 ether);
        RouteCoin c = RouteCoin(coin);
        assertEq(c.decimals(), 18);
        assertEq(c.name(), string.concat("Unbrowse route ", _hex8(ENTRY)));
        assertEq(c.symbol(), string.concat("UR", _hex8(ENTRY)));
        vm.prank(lister);
        assertTrue(c.transfer(alice, out));
        assertEq(c.balanceOf(alice), out); // no fee on transfer
        assertEq(c.totalSupply(), SUPPLY);
        // No owner, mint, burn or pause: none of those selectors answers.
        bytes[5] memory calls = [
            abi.encodeWithSignature("owner()"),
            abi.encodeWithSignature("mint(address,uint256)", alice, 1),
            abi.encodeWithSignature("burn(uint256)", 1),
            abi.encodeWithSignature("pause()"),
            abi.encodeWithSignature("burnFrom(address,uint256)", alice, 1)
        ];
        for (uint256 i; i < calls.length; ++i) {
            (bool ok,) = coin.call(calls[i]);
            assertFalse(ok);
        }
    }

    function test_only_the_factory_mints_and_only_once() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(coin).initialize(1);
        vm.prank(address(rc));
        vm.expectRevert(RouteCoin.AlreadyMinted.selector);
        RouteCoin(coin).initialize(1);
        address impl = rc.IMPLEMENTATION();
        vm.prank(stranger);
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(impl).initialize(1);
    }

    // ─────────────────────────────────────────────────────────────── buy

    function test_buy_after_the_snipe_window_pays_only_the_fee() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(SNIPE_WINDOW);
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 10_000 ether);
        assertEq(used, 10_000 ether);
        assertEq(fee, 100 ether);
        assertEq(tax, 0);
        (uint256 u0, uint256 c0) = _reserves(coin);
        uint256 fees0 = rc.feesOf(platform);
        _fund(alice, 10_000 ether);
        vm.expectEmit(true, true, true, true, address(rc));
        emit IRouteCoins.Bought(coin, alice, bob, used, q, fee, 0, u0 + used - fee, c0 - q);
        vm.prank(alice);
        uint256 out = rc.buy(coin, 10_000 ether, q, _now(), bob);
        assertEq(out, q);
        assertEq(IERC20(coin).balanceOf(bob), q);
        assertEq(rc.feesOf(platform), fees0 + fee);
        assertEq(unb.balanceOf(alice), 0);
    }

    /// Brief Part 3 item 3: 50%, 25% and 0% of the gross at t+0, t+150 s and t+300 s, burned.
    function test_snipe_tax_falls_from_half_to_nothing_over_five_minutes_and_is_burned() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 t0 = _now();
        uint256[3] memory at = [uint256(0), 150, 300];
        uint256[3] memory bps = [uint256(5000), 2500, 0];
        for (uint256 i; i < 3; ++i) {
            vm.warp(t0 + at[i]);
            assertEq(rc.snipeTaxBps(coin), bps[i]);
            (,, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 1000 ether);
            assertEq(tax, 1000 ether * bps[i] / 10_000);
            assertEq(fee, 10 ether);
            uint256 supply0 = unb.totalSupply() + 1000 ether;
            uint256 fees0 = rc.feesOf(platform);
            _buy(alice, coin, 1000 ether);
            assertEq(supply0 - unb.totalSupply(), tax); // the tax left UNB's supply
            assertEq(rc.feesOf(platform) - fees0, fee); // the fee did not
        }
    }

    function test_every_buy_in_the_window_pays_the_tax_even_bundled() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 supply0 = unb.totalSupply();
        for (uint256 i; i < 5; ++i) {
            _buy(alice, coin, 100 ether); // five buys in the launch's own block
        }
        assertEq(supply0 + 500 ether - unb.totalSupply(), 250 ether);
    }

    function test_buy_refuses_bad_terms() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _fund(alice, 1000 ether);
        vm.startPrank(alice);
        vm.expectRevert(RouteCoins.PastDeadline.selector);
        rc.buy(coin, 1000 ether, 0, _now() - 1, alice);
        vm.expectRevert(RouteCoins.ZeroAmount.selector);
        rc.buy(coin, 0, 0, _now(), alice);
        vm.expectRevert(RouteCoins.ZeroAddress.selector);
        rc.buy(coin, 1000 ether, 0, _now(), address(0));
        vm.expectRevert(RouteCoins.NothingBought.selector);
        rc.buy(coin, 1, 0, _now(), alice);
        (uint256 q,,,) = rc.quoteBuy(coin, 1000 ether);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.Slippage.selector, q, q + 1));
        rc.buy(coin, 1000 ether, q + 1, _now(), alice);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.None));
        rc.buy(address(unb), 1000 ether, 0, _now(), alice); // not a coin
        vm.stopPrank();
    }

    /// A deployment that names no Permit2 (a chain with none) takes payments only by allowance: a payment by signature
    /// is refused, whatever it carries, and the plain entry points work as before.
    function test_with_no_permit2_a_payment_by_signature_is_refused() public {
        assertEq(rc.PERMIT2(), address(0));
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        vm.expectRevert(Permit2Pull.NoPermit2.selector);
        rc.buyWithPermit(alice, coin, 1000 ether, 0, _now(), 0, hex"01");
        vm.expectRevert(Permit2Pull.NoPermit2.selector);
        rc.launchWithPermit(lister2, ENTRY2, 1000 ether, 0, _now(), 0, hex"01");
    }

    function test_a_buy_takes_only_what_the_buyer_approved_and_holds() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        vm.prank(stranger); // approved in setUp, holds nothing
        vm.expectRevert(abi.encodeWithSelector(IERC20Errors.ERC20InsufficientBalance.selector, stranger, 0, 1000 ether));
        rc.buy(coin, 1000 ether, 0, _now(), stranger);
    }

    function test_sell_pays_the_quote_less_the_fee() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 100_000 ether);
        _warpBy(1 hours);
        (uint256 q, uint256 fee) = rc.quoteSell(coin, coins / 2);
        assertGt(q, 0);
        (uint256 u0, uint256 c0) = _reserves(coin);
        uint256 fees0 = rc.feesOf(platform);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), coins / 2);
        vm.expectEmit(true, true, true, true, address(rc));
        emit IRouteCoins.Sold(coin, lister, bob, coins / 2, q, fee, u0 - q - fee, c0 + coins / 2);
        uint256 out = rc.sell(coin, coins / 2, q, _now(), bob);
        vm.stopPrank();
        assertEq(out, q);
        assertEq(unb.balanceOf(bob), q);
        assertEq(rc.feesOf(platform), fees0 + fee);
        assertEq(fee, (q + fee + 99) / 100);
    }

    function test_sell_refuses_bad_terms() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 100_000 ether);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), type(uint256).max);
        vm.expectRevert(RouteCoins.PastDeadline.selector);
        rc.sell(coin, coins, 0, _now() - 1, lister);
        vm.expectRevert(RouteCoins.ZeroAddress.selector);
        rc.sell(coin, coins, 0, _now(), address(0));
        vm.expectRevert(RouteCoins.ZeroAmount.selector);
        rc.sell(coin, 0, 0, _now(), lister);
        (uint256 q,) = rc.quoteSell(coin, coins);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.Slippage.selector, q, q + 1));
        rc.sell(coin, coins, q + 1, _now(), lister);
        vm.expectRevert(RouteCoins.NothingSold.selector); // dust pays nothing
        rc.sell(coin, 1, 0, _now(), lister);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.None));
        rc.sell(address(unb), coins, 0, _now(), lister);
        vm.stopPrank();
        vm.prank(alice); // holds none
        vm.expectRevert();
        rc.sell(coin, coins, 0, _now(), alice);
    }

    // ─────────────────────────────────────────────────────────────── fees

    function test_trade_fees_accrue_to_the_one_recipient_who_withdraws_them() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 100_000 ether);
        _sell(lister, coin, coins);
        uint256 owed = rc.feesOf(platform);
        assertGt(owed, 0);
        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NothingToWithdraw.selector);
        rc.withdrawFees();
        vm.expectEmit(true, false, false, true, address(rc));
        emit IRouteCoins.FeesWithdrawn(platform, owed);
        vm.prank(platform);
        assertEq(rc.withdrawFees(), owed);
        assertEq(unb.balanceOf(platform), owed);
        assertEq(rc.feesOf(platform), 0);
        vm.prank(platform);
        vm.expectRevert(RouteCoins.NothingToWithdraw.selector);
        rc.withdrawFees();
    }

    // ─────────────────────────────────────────────────────────────── views

    function test_views_before_launch() public view {
        address coin = rc.predict(ENTRY);
        assertEq(rc.coinOf(ENTRY), address(0));
        assertEq(rc.entryOf(coin), bytes32(0));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.None));
        assertEq(rc.priceOf(coin), 0);
        assertEq(rc.observe(coin), 0);
        assertEq(rc.snipeTaxBps(coin), 0);
        assertEq(rc.quoteUnbForCoins(coin, 1), type(uint256).max);
        (uint256 q,,,) = rc.quoteBuy(coin, 1 ether);
        assertEq(q, 0);
        (CoinState s, uint64 at, uint256 u, uint256 c) = rc.curveOf(coin);
        assertEq(uint8(s), 0);
        assertEq(at + u + c, 0);
    }

    function test_quote_unb_for_coins_refuses_what_the_curve_cannot_sell() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        (, uint256 c) = _reserves(coin);
        assertEq(rc.quoteUnbForCoins(coin, 0), type(uint256).max);
        assertEq(rc.quoteUnbForCoins(coin, c), type(uint256).max); // the last coin is never for sale
        assertLt(rc.quoteUnbForCoins(coin, c - 1), type(uint256).max);
    }

    function test_the_price_rises_with_buys_and_falls_with_sales() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 p0 = rc.priceOf(coin);
        uint256 got = _buy(alice, coin, 50_000 ether);
        uint256 p1 = rc.priceOf(coin);
        assertGt(p1, p0);
        _sell(alice, coin, got);
        assertLt(rc.priceOf(coin), p1);
        (uint256 ur, uint256 cr) = _effective(coin);
        assertEq(rc.priceOf(coin), ur * 1e18 / cr);
    }

    function test_observe_weighs_each_price_by_the_seconds_it_held() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 p0 = rc.priceOf(coin);
        assertEq(rc.observe(coin), 0);
        _warpBy(100);
        assertEq(rc.observe(coin), p0 * 100);
        _buy(alice, coin, 50_000 ether);
        uint256 p1 = rc.priceOf(coin);
        assertEq(rc.observe(coin), p0 * 100); // the new price has held for no time yet
        _warpBy(50);
        assertEq(rc.observe(coin), p0 * 100 + p1 * 50);
    }

    /// A price pushed and undone within one timestamp never enters the time-weighted price.
    function test_observe_ignores_a_push_undone_at_the_same_timestamp() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(600);
        uint256 before = rc.observe(coin);
        uint256 got = _buy(alice, coin, 5_000_000 ether);
        _sell(alice, coin, got);
        uint256 p = rc.priceOf(coin); // a hair above the start: the round trip's fees stayed in the curve
        _warpBy(600);
        assertEq(rc.observe(coin), before + p * 600);
    }

    // ─────────────────────────────────────────────────────────────── helpers

    function _expectBadDeploy(RouteCoins.Config memory c, bytes4 err) private {
        vm.expectRevert(err);
        new RouteCoins(c);
    }

    function _hex8(bytes32 id) private pure returns (string memory) {
        bytes memory out = new bytes(8);
        bytes memory digits = "0123456789ABCDEF";
        for (uint256 i; i < 4; ++i) {
            out[2 * i] = digits[uint8(id[i]) >> 4];
            out[2 * i + 1] = digits[uint8(id[i]) & 0x0f];
        }
        return string(out);
    }
}
