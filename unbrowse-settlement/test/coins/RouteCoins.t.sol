// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Errors} from "@openzeppelin/contracts/interfaces/IERC6093.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {RouteCoin} from "../../src/coins/RouteCoin.sol";
import {CoinState, ICoinGraduation, ICoinSettlement, IRouteCoins} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {MockGraduation} from "./utils/CoinsMocks.sol";

/// @notice Every function of `RouteCoins` and `RouteCoin`, and every revert.
contract RouteCoinsTest is CoinsBase {
    // ─────────────────────────────────────────────────────────────── constructor

    function test_constructor_fixes_the_spec_numbers() public view {
        assertEq(rc.SUPPLY(), SUPPLY);
        assertEq(rc.HELD(), 220_000_000 ether);
        // HELD² / (SUPPLY − 2·HELD) = 2.2e26² / 5.6e26, floored.
        assertEq(rc.VIRTUAL_COINS(), 86_428_571_428_571_428_571_428_571);
        assertEq(rc.VIRTUAL_UNB(), VIRTUAL_UNB);
        assertEq(rc.TRADE_FEE_BPS(), 100);
        assertEq(rc.SNIPE_START_BPS(), 5000);
        assertEq(rc.SNIPE_WINDOW(), 300);
        assertEq(rc.UNB(), address(unb));
        assertEq(address(rc.SETTLEMENT()), address(settlement));
        assertEq(rc.BOUNTIES(), bounties);
        assertEq(rc.FEE_RECIPIENT(), platform);
        assertEq(address(rc.GRADUATION()), address(graduation));
        assertEq(rc.GRADUATION_GAS(), GRADUATION_GAS);
        assertEq(RouteCoin(rc.IMPLEMENTATION()).FACTORY(), address(rc));
    }

    function test_constructor_refuses_zero_addresses() public {
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.unb = IERC20(address(0));
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.settlement = ICoinSettlement(address(0));
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.bounties = address(0);
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.feeRecipient = address(0);
        _expectBadDeploy(c, RouteCoins.ZeroAddress.selector);
    }

    function test_constructor_refuses_bad_numbers() public {
        _expectBadDeploy(_config(SUPPLY, 5000, VIRTUAL_UNB), RouteCoins.BadConfig.selector); // holds back half
        _expectBadDeploy(_config(SUPPLY, 10_001, VIRTUAL_UNB), RouteCoins.BadConfig.selector);
        _expectBadDeploy(_config(0, CURVE_SHARE_BPS, VIRTUAL_UNB), RouteCoins.BadConfig.selector);
        _expectBadDeploy(
            _config(uint256(type(uint128).max) + 1, CURVE_SHARE_BPS, VIRTUAL_UNB), RouteCoins.BadConfig.selector
        );
        _expectBadDeploy(_config(SUPPLY, CURVE_SHARE_BPS, 0), RouteCoins.BadConfig.selector);
        _expectBadDeploy(
            _config(SUPPLY, CURVE_SHARE_BPS, uint256(type(uint128).max) + 1), RouteCoins.BadConfig.selector
        );
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.snipeStartBps = 9900; // fee + tax would take every unit of a buy
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduation = ICoinGraduation(address(0)); // coins held back with nowhere to graduate
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
        c = _config(SUPPLY, 10_000, VIRTUAL_UNB); // nothing held back, yet a graduation named
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
        c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.graduationGas = 0;
        _expectBadDeploy(c, RouteCoins.BadConfig.selector);
    }

    function test_a_curve_that_holds_nothing_back_needs_no_graduation_and_never_sells_out() public {
        RouteCoins.Config memory c = _config(SUPPLY, 10_000, VIRTUAL_UNB);
        c.graduation = ICoinGraduation(address(0));
        c.graduationGas = 0;
        rc = new RouteCoins(c);
        vm.prank(lister);
        unb.approve(address(rc), type(uint256).max);
        assertEq(rc.HELD(), 0);
        assertEq(rc.VIRTUAL_COINS(), 0);
        (address coin,) = _launch(lister, ENTRY, 1_000_000_000 ether); // as much UNB as exists
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        (, uint256 coins) = _reserves(coin);
        assertGt(coins, 0);
    }

    // ─────────────────────────────────────────────────────────────── launch

    function test_launch_by_the_credited_contributor() public {
        address predicted = rc.predict(ENTRY);
        assertEq(predicted.code.length, 0);
        // 1% fee rounded up, the net floored into the opening reserves, no tax.
        uint256 fee = 3000 ether;
        uint256 net = 297_000 ether;
        uint256 expected = net * (SUPPLY + rc.VIRTUAL_COINS()) / (VIRTUAL_UNB + net);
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
        uint256 out = 1000 ether * 9900 / 10_000 * (SUPPLY + rc.VIRTUAL_COINS()) / (VIRTUAL_UNB + 990 ether);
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

    function test_a_buy_takes_only_what_the_buyer_approved_and_holds() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        vm.prank(stranger); // approved in setUp, holds nothing
        vm.expectRevert(abi.encodeWithSelector(IERC20Errors.ERC20InsufficientBalance.selector, stranger, 0, 1000 ether));
        rc.buy(coin, 1000 ether, 0, _now(), stranger);
    }

    // ─────────────────────────────────────────────────────────────── selling out and graduation

    function test_the_filling_buy_takes_only_the_unb_it_needs_and_graduates() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(SNIPE_WINDOW);
        (, uint256 c0) = _reserves(coin);
        uint256 sellable = c0 - rc.HELD();
        uint256 offer = 1_000_000_000 ether;
        (uint256 q, uint256 used, uint256 fee,) = rc.quoteBuy(coin, offer);
        assertEq(q, sellable);
        assertLt(used, offer);
        assertEq(used, rc.quoteUnbForCoins(coin, sellable));
        _fund(alice, offer);
        vm.expectEmit(true, false, false, false, address(rc));
        emit IRouteCoins.SoldOut(coin);
        vm.prank(alice);
        // The least is a price: scaled to the UNB used, so a full-size floor still fills.
        uint256 out = rc.buy(coin, offer, sellable * offer / used, _now(), alice);
        assertEq(out, sellable);
        assertEq(unb.balanceOf(alice), offer - used); // the rest never left
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        (uint256 u, uint256 c) = _reserves(coin);
        assertEq(u, 0);
        assertEq(c, 0);
        assertEq(graduation.seededCoins(coin), rc.HELD());
        assertEq(graduation.seededUnb(coin), 1000 ether - 10 ether + used - fee);
        assertEq(unb.balanceOf(address(graduation)), graduation.seededUnb(coin));
        assertEq(IERC20(coin).balanceOf(address(graduation)), rc.HELD());
        assertEq(IERC20(coin).balanceOf(address(rc)), 0);
        assertEq(unb.balanceOf(address(rc)), rc.feesOf(platform)); // only the fees stay behind
    }

    function test_the_curve_terminal_price_is_the_pools_opening_price() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _buy(alice, coin, _fillAmount(coin));
        (uint256 ur, uint256 cr) = (graduation.seededUnb(coin) + VIRTUAL_UNB, rc.HELD() + rc.VIRTUAL_COINS());
        uint256 curveLast = ur * 1e18 / cr;
        uint256 poolFirst = graduation.priceOf(coin);
        assertApproxEqRel(curveLast, poolFirst, 1e6); // within a millionth of a percent: rounding only
        assertEq(rc.priceOf(coin), poolFirst); // a graduated coin's price is its pool's
    }

    function test_a_graduation_that_fails_leaves_the_buy_standing_and_anyone_retries() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        graduation.setMode(MockGraduation.Mode.Revert);
        uint256 fill = _fillAmount(coin);
        _fund(alice, fill);
        vm.expectEmit(true, false, false, false, address(rc));
        emit IRouteCoins.GraduationFailed(coin);
        vm.prank(alice);
        uint256 out = rc.buy(coin, fill, 0, _now(), alice);
        assertEq(IERC20(coin).balanceOf(alice), out);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        (uint256 u, uint256 c) = _reserves(coin);
        assertEq(c, rc.HELD());
        assertEq(IERC20(coin).balanceOf(address(rc)), rc.HELD()); // the failed try unwound its transfers
        assertEq(unb.balanceOf(address(graduation)), 0);

        // Sold out: a buy retries graduation, which still fails, and has nothing on the curve to buy.
        _fund(bob, 1 ether);
        vm.prank(bob);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.SoldOut));
        rc.buy(coin, 1 ether, 0, _now(), bob);
        assertEq(rc.quoteUnbForCoins(coin, 1), type(uint256).max);
        // A sale retries graduation too; a sale of dust pays nothing either way, and is refused before it reopens.
        vm.prank(alice);
        vm.expectRevert(RouteCoins.NothingSold.selector);
        rc.sell(coin, 1, 0, _now(), alice);

        vm.expectRevert(MockGraduation.Refused.selector);
        rc.graduate(coin);
        graduation.setMode(MockGraduation.Mode.Ok);
        uint256 strangerUnb = unb.balanceOf(stranger);
        vm.prank(stranger);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(graduation.seededUnb(coin), u);
        assertEq(unb.balanceOf(stranger), strangerUnb); // graduation pays its caller nothing
        assertEq(IERC20(coin).balanceOf(stranger), 0);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.Graduated));
        rc.graduate(coin);
    }

    function test_a_graduation_that_burns_its_gas_leaves_the_buy_standing() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        graduation.setMode(MockGraduation.Mode.Spin);
        _buy(alice, coin, _fillAmount(coin));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
    }

    /// Brief Part 3 items 8 and 24: a filling buy without gas for graduation is refused whole, never half-applied.
    function test_a_filling_buy_without_gas_for_graduation_reverts_low_gas() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        uint256 fill = _fillAmount(coin);
        _fund(alice, fill);
        vm.prank(alice);
        vm.expectRevert(RouteCoins.LowGas.selector);
        rc.buy{gas: GRADUATION_GAS}(coin, fill, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        assertEq(unb.balanceOf(alice), fill);
    }

    function test_graduate_refuses_a_trading_coin_and_graduate_from_buy_refuses_callers() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.Trading));
        rc.graduate(coin);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, CoinState.None));
        rc.graduate(address(0xBEEF));
        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NotSelf.selector);
        rc.graduateFromTrade(coin);
    }

    /// Audit Medium 2: a graduated coin's buy and sale go to its pool through the same calls, with the minimum and the
    /// deadline forwarded, no curve fee or tax, and no allowance left behind.
    function test_a_graduated_coin_trades_in_its_pool_through_buy_and_sell() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _buy(alice, coin, _fillAmount(coin));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        uint256 fees0 = rc.feesOf(platform);
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 1000 ether);
        assertEq(q, graduation.quoteBuy(coin, 1000 ether));
        assertEq(used, 1000 ether);
        assertEq(fee + tax, 0);
        _fund(bob, 1000 ether);
        vm.prank(bob);
        vm.expectRevert(MockGraduation.Slippage.selector);
        rc.buy(coin, 1000 ether, q + 1, _now(), bob); // the minimum goes through
        vm.prank(bob);
        vm.expectRevert(RouteCoins.PastDeadline.selector);
        rc.buy(coin, 1000 ether, q, _now() - 1, bob);
        vm.expectEmit(true, true, true, true, address(rc));
        emit IRouteCoins.Bought(coin, bob, bob, 1000 ether, q, 0, 0, 0, 0);
        vm.prank(bob);
        assertEq(rc.buy(coin, 1000 ether, q, _now(), bob), q);
        assertEq(IERC20(coin).balanceOf(bob), q);
        assertEq(rc.feesOf(platform), fees0); // no curve fee on a pool trade
        assertEq(unb.allowance(address(rc), address(graduation)), 0);
        assertEq(unb.balanceOf(address(rc)), fees0); // nothing stays behind

        (uint256 s,) = rc.quoteSell(coin, q);
        assertEq(s, graduation.quoteSell(coin, q));
        vm.startPrank(bob);
        IERC20(coin).approve(address(rc), q);
        assertEq(rc.sell(coin, q, s, _now(), bob), s);
        vm.stopPrank();
        assertEq(unb.balanceOf(bob), s);
        assertEq(IERC20(coin).allowance(address(rc), address(graduation)), 0);
        assertEq(rc.snipeTaxBps(coin), 0);
        assertEq(rc.lastTradeAt(coin), _now());
    }

    function test_a_launch_buy_that_sells_the_curve_out_graduates_at_launch() public {
        _fund(lister, 1_000_000_000 ether);
        vm.prank(lister);
        (address coin, uint256 out) = rc.launch(ENTRY, 1_000_000_000 ether, 0, _now(), lister);
        assertEq(out, SUPPLY - rc.HELD());
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    // ─────────────────────────────────────────────────────────────── sell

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
        assertEq(rc.quoteUnbForCoins(coin, c - rc.HELD() + 1), type(uint256).max);
        assertLt(rc.quoteUnbForCoins(coin, c - rc.HELD()), type(uint256).max);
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

    function test_a_graduated_coin_observes_through_its_pool() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(10);
        _buy(alice, coin, _fillAmount(coin));
        uint256 atGraduation = rc.observe(coin);
        _warpBy(10);
        assertEq(rc.observe(coin), atGraduation + graduation.priceOf(coin) * 10);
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
