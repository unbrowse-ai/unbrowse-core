// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";

/// @notice Graduation and the pool against the Quint model (`spec/coins/coins.qnt`, module `coins_current`).
///
///         Every expected number was read on 11 Nov 2026 with Quint 0.33.1 from `unbrowse-settlement/spec/coins` as
///         `echo '<expr>' | quint -r coins.qnt::coins_current`, with `w1 = scLaunch(world0, "b1", "L", 300)`,
///         `wf = scBuy(scTick(w1, 10), "A1", "b1", 12000)` (the filling buy) and `cf = wf.coins.get("b1")`; the
///         expression is next to each. The model's `graduate` sets `poolUnb = cf.curveUnb`, `poolCoins = cf.curveCoins`
///         and `k0 = poolUnb · poolCoins`; its pool is constant product on those reserves with a 1% fee on the input
///         (`poolOut`), and `the_lp_lock_is_never_withdrawn` says the product never falls below `k0`.
///
///         Units. At the model's own numbers in base units (supply 1,000,000, curve share 78%, virtual UNB 3,000) one
///         base unit is one model unit, as in `RouteCoinsModel.t.sol`; at the spec's numbers a model coin unit is 1,000
///         coins (1e21 base units) and a UNB unit 10,000 UNB (1e22).
///
///         Where they differ, and why. The curve's numbers and graduation's amounts match the model exactly. The pool
///         is v4's: a full-range position of liquidity `L` (floored) at a square-root price, so its trades round
///         differently from the model's integer constant product, by a unit or two at the model's tiny scale. And the
///         pool opens at the curve's last price `(U + VU)/(H + VC)` (Clank's migration price, so the pool's first price
///         is the curve's last), where the model's pool opens at `U/H`. The two are equal in exact arithmetic; at the
///         model's scale its rounded `VC` (86,428 for 86,428.57) and `U` (7,637 for 7,636.36) put them 0.002% apart
///         (`spot(cf)` 34,712,885 against `spot` of the graduated coin 34,713,636), and at the spec's scale 1e-20 apart.
contract GraduationModelTest is GraduationBase {
    uint256 private constant M_SUPPLY = 1_000_000;
    uint256 private constant M_VIRTUAL_UNB = 3000;
    uint256 private constant MINUTE = 60;

    address private coin;

    function setUp() public override {
        vm.warp(1_800_000_000);
        _deploy(M_SUPPLY, CURVE_SHARE_BPS, M_VIRTUAL_UNB, false);
        (coin,) = _launch(lister, ENTRY, 300); // w1
        vm.warp(_now() + 10 * MINUTE);
        _fund(alice, 12_000);
        vm.prank(alice);
        rc.buy(coin, 12_000, 0, _now(), alice); // wf, and graduation in the same buy
    }

    /// `(cf.curveUnb, cf.curveCoins)` → (7637, 220000); `(wf.bal.get("b1").get("A1"), wf.bal.get("b1").get("L"),
    /// wf.unb.get("A1"), wf.unb.get("platform"))` → (682133, 97867, 4585, 78). Graduation took exactly the curve's
    /// UNB and the held-back coins, and the position holds all of both but at most one unit of each.
    function test_model_graduation_seeds_the_curves_reserves() public view {
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(IERC20(coin).balanceOf(alice), 682_133);
        assertEq(IERC20(coin).balanceOf(lister), 97_867);
        assertEq(unb.balanceOf(alice), 4585);
        assertEq(rc.feesOf(platform), 78);
        uint256 unbIn = unb.balanceOf(address(manager));
        uint256 coinsIn = IERC20(coin).balanceOf(address(manager));
        assertEq(unbIn + unb.balanceOf(address(grad)), 7637, "poolUnb = cf.curveUnb");
        assertEq(coinsIn + IERC20(coin).balanceOf(address(grad)), 220_000, "poolCoins = cf.curveCoins");
        assertGe(unbIn, 7636);
        assertGe(coinsIn, 219_999);
    }

    /// `spot(cf)` → 34712885, the curve's last price scaled by 1e9 (the contract scales by 1e18). The pool opens there.
    function test_model_the_pool_opens_at_the_curves_last_price() public view {
        assertEq(grad.priceOf(coin) / 1e9, 34_712_885);
    }

    /// `the_lp_lock_is_never_withdrawn`: `k0 = 7637 · 220000` → 1680140000. The position's liquidity squared is its
    /// reserve product, `L²`, at every price; it is what graduation seeded and never changes, whatever trades.
    function test_model_the_lock_keeps_the_seeded_product() public {
        (uint128 l,) = grad.seededOf(coin);
        uint256 k = uint256(l) * l;
        assertApproxEqRel(k, 1_680_140_000, 1e14, "L^2 is k0, to v4's flooring of L");
        _poolBuy(bob, coin, 3000);
        _poolSell(alice, coin, 100_000);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertEq(grad.liquidityOf(coin), l);
    }

    /// `poolOut(7637, 220000, 300)` → { fee: 3, out: 8235 }; then `poolOut(7637 + 297, 220000 - 8235, 3000)` →
    /// { fee: 30, out: 57679 }.
    function test_model_pool_buys() public {
        uint256 a = _poolBuy(bob, coin, 300);
        assertApproxEqAbs(a, 8235, 3, "v4 rounding at the model's scale");
        uint256 b = _poolBuy(bob, coin, 3000);
        assertApproxEqRel(b, 57_679, 1e15);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertApproxEqAbs(stakes.gotUnb(coin), 3 + 30, 2, "1% of each buy's UNB to the stakers");
    }

    /// `poolOut(220000, 7637, 100000)` → { fee: 1000, out: 2370 }: a sale of 100,000 coin units into the fresh pool.
    function test_model_pool_sale() public {
        uint256 out = _poolSell(alice, coin, 100_000);
        assertApproxEqAbs(out, 2370, 2);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertApproxEqAbs(stakes.gotCoins(coin), 1000, 2, "1% of the sale's coins to the stakers");
    }

    /// At the model's tiny scale a sale big enough to run the pool to v4's lowest price is possible (at the spec's it
    /// would take more than int128 coins): the pool can't take it all, so the sale reverts whole and quotes zero.
    function test_a_trade_the_pool_cannot_take_whole_reverts_whole() public {
        uint256 huge = 1e30;
        assertEq(grad.quoteSell(coin, huge), 0);
        assertEq(grad.quoteBuy(coin, huge), 0);
        vm.prank(alice);
        vm.expectPartialRevert(CoinGraduation.PartialFill.selector);
        grad.sell(coin, huge, 0, _now(), alice);
        _fund(bob, huge);
        vm.prank(bob);
        vm.expectPartialRevert(CoinGraduation.PartialFill.selector);
        grad.buy(coin, huge, 0, _now(), bob);
        assertEq(unb.balanceOf(bob), huge, "nothing taken");
    }

    /// The same opening, fill, graduation and pool trades at the spec's numbers: each result divided by its unit is the
    /// model's to within 0.01%, and its pool trades to within 0.02% (the model rounds the curve's UNB to 7,637 units
    /// for 7,636.36, and its trades to whole units).
    function test_the_spec_scale_matches_the_model_scaled() public {
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, false);
        uint256 coinUnit = 1000 ether;
        uint256 unbUnit = 10_000 ether;
        (address c,) = _launch(lister, ENTRY, 300 * unbUnit);
        vm.warp(_now() + 10 * MINUTE);
        _fund(alice, 12_000 * unbUnit);
        vm.prank(alice);
        rc.buy(c, 12_000 * unbUnit, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(c)), uint8(CoinState.Graduated));
        assertApproxEqRel(IERC20(c).balanceOf(alice), 682_133 * coinUnit, 1e14);
        assertApproxEqRel(unb.balanceOf(address(manager)), 7637 * unbUnit, 1e14);
        assertApproxEqRel(IERC20(c).balanceOf(address(manager)), 220_000 * coinUnit, 1e14);
        // A model price is UNB units per coin unit, so UNB per coin is it times 10,000 / 1,000.
        assertApproxEqRel(grad.priceOf(c), 34_712_885 * 1e9 * 10, 1e14);
        // The model's pool trades from its rounded reserves (7,637 UNB units for 7,636.36, and whole units out): at
        // exact reserves `220000 · 297 / (7636.36 + 297)` is 8,236.05 units, which the spec scale gives, 0.013% above
        // the model's 8,235.
        assertApproxEqRel(_poolBuy(bob, c, 300 * unbUnit), 8235 * coinUnit, 2e14);
        assertApproxEqRel(_poolBuy(bob, c, 3000 * unbUnit), 57_679 * coinUnit, 2e14);
    }
}
