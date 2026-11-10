// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";

/// @notice Fuzzed trades through the graduated pool, the quote walk across other LPs' ticks, and brief Part 3 item 2:
///         forcing graduation and selling into the pool gains nothing.
contract GraduationFuzzTest is GraduationBase {
    using StateLibrary for IPoolManager;

    address private coin;

    function setUp() public override {
        super.setUp();
        coin = _graduatedCoin();
    }

    // ─────────────────────────────────────────────────────────────── buy and sell with a minimum and a deadline

    function testFuzz_a_pool_buy_pays_its_quote_and_honours_the_minimum_and_deadline(
        uint256 unbIn,
        uint256 minCoins,
        uint256 lateBy
    ) public {
        unbIn = bound(unbIn, 1, 500_000_000 ether);
        lateBy = bound(lateBy, 0, 2);
        uint256 q = grad.quoteBuy(coin, unbIn);
        minCoins = bound(minCoins, 0, q + 2);
        _fund(bob, unbIn);
        uint256 deadline = _now() + 1 - lateBy; // lateBy 2: one second past
        bytes memory refused;
        if (lateBy == 2) refused = abi.encodeWithSelector(CoinGraduation.PastDeadline.selector);
        else if (q == 0) refused = abi.encodeWithSelector(CoinGraduation.NothingOut.selector);
        else if (minCoins > q) refused = abi.encodeWithSelector(CoinGraduation.Slippage.selector, q, minCoins);
        vm.prank(bob);
        if (refused.length != 0) {
            vm.expectRevert(refused);
            grad.buy(coin, unbIn, minCoins, deadline, bob);
        } else {
            uint256 out = grad.buy(coin, unbIn, minCoins, deadline, bob);
            assertEq(out, q, "a buy pays its quote, to the unit");
            assertEq(IERC20(coin).balanceOf(bob), out);
            assertEq(unb.balanceOf(bob), 0, "all of unbIn taken");
        }
        assertEq(grad.liquidityOf(coin), _seededL());
    }

    function testFuzz_a_pool_sale_pays_its_quote_and_honours_the_minimum_and_deadline(
        uint256 coinsIn,
        uint256 minOut,
        uint256 lateBy
    ) public {
        uint256 held = IERC20(coin).balanceOf(alice);
        coinsIn = bound(coinsIn, 1, held);
        lateBy = bound(lateBy, 0, 2);
        uint256 q = grad.quoteSell(coin, coinsIn);
        minOut = bound(minOut, 0, q + 2);
        uint256 unbBefore = unb.balanceOf(alice);
        bytes memory refused;
        if (lateBy == 2) refused = abi.encodeWithSelector(CoinGraduation.PastDeadline.selector);
        else if (q == 0) refused = abi.encodeWithSelector(CoinGraduation.NothingOut.selector);
        else if (minOut > q) refused = abi.encodeWithSelector(CoinGraduation.Slippage.selector, q, minOut);
        vm.startPrank(alice);
        IERC20(coin).approve(address(grad), coinsIn);
        if (refused.length != 0) {
            vm.expectRevert(refused);
            grad.sell(coin, coinsIn, minOut, _now() + 1 - lateBy, alice);
        } else {
            uint256 out = grad.sell(coin, coinsIn, minOut, _now() + 1 - lateBy, alice);
            assertEq(out, q, "a sale pays its quote, to the unit");
            assertEq(unb.balanceOf(alice), unbBefore + out);
            assertEq(IERC20(coin).balanceOf(alice), held - coinsIn);
        }
        vm.stopPrank();
        assertEq(grad.liquidityOf(coin), _seededL());
    }

    /// @notice The quote walks v4's ticks: with another LP's concentrated liquidity around the price, every buy and
    ///         sale still pays exactly its quote.
    function testFuzz_quotes_match_across_another_lps_ticks(
        uint256 amount,
        bool buying,
        int24 lowerSteps,
        int24 widthSteps,
        uint128 liq
    ) public {
        int24 spacing = grad.TICK_SPACING();
        (, int24 tick,,) = _slot0(coin);
        int24 base = (tick / spacing) * spacing;
        lowerSteps = int24(bound(lowerSteps, -40, 10));
        widthSteps = int24(bound(widthSteps, 1, 40));
        int24 lower = base + lowerSteps * spacing;
        int24 upper = lower + widthSteps * spacing;
        liq = uint128(bound(liq, 1e18, 1e26));
        _fund(address(actor), 2_000_000_000 ether);
        vm.prank(alice);
        IERC20(coin).transfer(address(actor), 300_000_000 ether);
        actor.modify(_key(coin), lower, upper, int256(uint256(liq)), bytes32(0));

        if (buying) {
            amount = bound(amount, 1 ether, 200_000_000 ether);
            uint256 q = grad.quoteBuy(coin, amount);
            assertEq(_poolBuy(bob, coin, amount), q);
        } else {
            amount = bound(amount, 1 ether, IERC20(coin).balanceOf(alice));
            uint256 q = grad.quoteSell(coin, amount);
            assertEq(_poolSell(alice, coin, amount), q);
        }
    }

    // ─────────────────────────────────────────────────────────────── brief Part 3 item 2

    /// @notice Whatever the curve's history, buying it out (graduation runs in that buy) and selling every coin bought
    ///         straight into the pool, in one transaction, returns less UNB than it cost: the pool opens at the curve's
    ///         last price and is shallower than the curve was, and both sides pay their 1% fee.
    function testFuzz_a_forced_graduation_then_a_sale_into_the_pool_nets_nothing(uint256 pre, uint256 lateMinutes)
        public
    {
        (address c,) = _freshCoin(pre, lateMinutes); // an earlier buyer's coins are not the attacker's
        uint256 cost = _fillAmount(c) + 1 ether;
        _fund(bob, cost);
        vm.startPrank(bob);
        uint256 coins = rc.buy(c, cost, 0, _now(), bob);
        assertEq(uint8(rc.stateOf(c)), uint8(CoinState.Graduated));
        IERC20(c).approve(address(grad), coins);
        uint256 back = grad.sell(c, coins, 0, _now(), bob);
        vm.stopPrank();
        uint256 spent = cost - unb.balanceOf(bob) + back; // UNB the buy took
        assertLt(back, spent, "fill, graduate and sell nets less than nothing");
    }

    /// @notice A holder who forces graduation to sell its coins in the pool does worse than selling them on the curve.
    function testFuzz_forcing_graduation_gains_a_holder_nothing_over_selling_on_the_curve(
        uint256 pre,
        uint256 lateMinutes,
        uint256 share
    ) public {
        (address c, uint256 held) = _freshCoin(pre, lateMinutes);
        uint256 x = bound(share, 1, 10_000) * held / 10_000;
        vm.assume(x > 0);
        uint256 snap = vm.snapshotState();
        uint256 onCurve = _sellCurve(alice, c, x); // A: sell on the curve now

        vm.revertToState(snap);
        uint256 cost = _fillAmount(c) + 1 ether; // B: fill, graduate, sell everything in the pool
        _fund(alice, cost);
        uint256 unbBefore = unb.balanceOf(alice);
        vm.startPrank(alice);
        uint256 more = rc.buy(c, cost, 0, _now(), alice);
        IERC20(c).approve(address(grad), x + more);
        grad.sell(c, x + more, 0, _now(), alice);
        vm.stopPrank();
        int256 netB = int256(unb.balanceOf(alice)) - int256(unbBefore);
        assertLt(netB, int256(onCurve), "forcing graduation never beats the curve");
    }

    // ─────────────────────────────────────────────────────────────── brief Part 3 item 8

    /// @notice Any history of buys and sales on the curve keeps the coin seedable at every step, and the filling buy
    ///         graduates it at the deployment's terminal reserves, to the unit per trade.
    function testFuzz_any_curve_history_graduates_at_the_terminal_reserves(uint256 seed) public {
        (address c,) = _launch(lister2, ENTRY2, bound(seed, 1 ether, 5_000_000 ether));
        (uint256 tu, uint256 th) = grad.terminalReserves();
        uint256 n = bound(seed >> 128, 1, 8);
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            _warpBy(r % 120);
            address who = r % 2 == 0 ? alice : bob;
            (,,, uint256 cr) = rc.curveOf(c);
            uint256 most = rc.quoteUnbForCoins(c, cr - rc.HELD()); // UNB that would fill it
            uint256 bal = IERC20(c).balanceOf(who);
            if (r % 3 != 0 || bal < 1 ether) {
                if (most <= 1 ether + 1) continue;
                _buyCurve(who, c, bound(r >> 8, 1 ether, most - 1));
            } else {
                _sellCurve(who, c, bound(r >> 8, 1 ether, bal));
            }
            assertTrue(grad.seedable(c, tu, th), "seedable at every step");
            if (rc.stateOf(c) != CoinState.Trading) break;
        }
        if (rc.stateOf(c) == CoinState.Trading) _fill(alice, c);
        assertEq(uint8(rc.stateOf(c)), uint8(CoinState.Graduated));
        (uint128 l,) = grad.seededOf(c);
        assertGt(l, 0);
        // Each trade's rounding stays with the curve, a unit at most each, so it sells out at `tu` or a few units
        // above. Two coins graduated here (this one and setUp's); what the PoolManager doesn't hold is seeding dust
        // left with graduation (full range stops at v4's lowest usable tick, so it needs about `L·√P_min` less UNB).
        uint256 sent = unb.balanceOf(address(manager)) + unb.balanceOf(address(grad));
        assertGe(sent, 2 * tu, "two pools seeded at the terminal UNB, or a few units above");
        assertLe(sent, 2 * tu + 20);
        assertLe(unb.balanceOf(address(grad)), 2e7, "dust");
    }

    // ─────────────────────────────────────────────────────────────── helpers

    /// @dev A second coin, launched by lister2, with alice's earlier buy of `pre` (bounded below a fill) and time
    ///      passed past the snipe window. Returns alice's coins.
    function _freshCoin(uint256 pre, uint256 lateMinutes) internal returns (address c, uint256 held) {
        (c,) = _launch(lister2, ENTRY2, 1000 ether);
        _warpBy(bound(lateMinutes, 5, 600) * 60);
        pre = bound(pre, 1 ether, _fillAmount(c) * 95 / 100);
        held = _buyCurve(alice, c, pre);
        _warpBy(60);
    }

    function _seededL() internal view returns (uint128 l) {
        (l,) = grad.seededOf(coin);
    }

    function _slot0(address c) internal view returns (uint160, int24, uint24, uint24) {
        return manager.getSlot0(grad.poolIdOf(c));
    }
}
