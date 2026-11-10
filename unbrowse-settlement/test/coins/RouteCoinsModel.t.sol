// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {MockGraduation} from "./utils/CoinsMocks.sol";

/// @notice The curve against the Quint model (`spec/coins/coins.qnt`, module `coins_current`), number for number.
///
///         Units. The model counts one coin unit as 1,000 coins and one UNB unit as 10,000 UNB, time in minutes. Here
///         `RouteCoins` is deployed at the model's own numbers in base units: supply 1,000,000, curve share 78%,
///         virtual UNB 3,000, so one base unit is one model unit and every rounding matches; a model minute is 60
///         seconds. `test_the_spec_scale_matches_the_model_scaled` repeats the opening at the spec's numbers (1e9
///         coins of 18 decimals, 30M UNB), where a model coin unit is 1e21 base units and a UNB unit 1e22.
///
///         Every expected number was read from the model on 11 Nov 2026 with Quint 0.33.1, from
///         `unbrowse-settlement/spec/coins`, as `echo '<expr>' | quint -r coins.qnt::coins_current`, with
///         `w1 = scLaunch(world0, "b1", "L", 300)` and `c1 = w1.coins.get("b1")`. The expression is next to each.
contract RouteCoinsModelTest is CoinsBase {
    uint256 private constant M_SUPPLY = 1_000_000;
    uint256 private constant M_VIRTUAL_UNB = 3000;
    uint256 private constant MINUTE = 60;

    address private coin;
    uint256 private t0;

    function setUp() public override {
        vm.warp(1_800_000_000);
        _deploy(M_SUPPLY, CURVE_SHARE_BPS, M_VIRTUAL_UNB);
        t0 = _now();
        (coin,) = _launch(lister, ENTRY, 300); // w1
    }

    /// `(HELD, VC)` → (220000, 86428).
    function test_model_held_and_virtual_coins() public view {
        assertEq(rc.HELD(), 220_000);
        assertEq(rc.VIRTUAL_COINS(), 86_428);
    }

    /// `(c1.curveUnb, c1.curveCoins, w1.bal.get("b1").get("L"), w1.unb.get("L"), w1.unb.get("platform"),
    /// w1.unb.get("burned"))` → (297, 902133, 97867, 0, 3, 0).
    function test_model_launch_of_300() public view {
        _assertCurve(297, 902_133);
        assertEq(IERC20(coin).balanceOf(lister), 97_867);
        assertEq(unb.balanceOf(lister), 0);
        assertEq(rc.feesOf(platform), 3);
        assertEq(_burned(), 0);
    }

    /// `spot(c1)` → 3335150, UNB per coin scaled by 1e9 (the contract scales by 1e18).
    function test_model_spot_price() public view {
        assertEq(rc.priceOf(coin) / 1e9, 3_335_150);
    }

    /// `scLaunch(world0, "b1", "L", 30)` → curve (29, 989599), L's coins 10401, fee 1; and
    /// `scLaunch(world0, "b1", "A1", 3000)` → curve (2970, 459516), coins 540484, fee 30.
    function test_model_launches_of_30_and_3000() public {
        settlement.setEntry(ENTRY2, lister2, true);
        (address c30, uint256 out30) = _launch(lister2, ENTRY2, 30);
        assertEq(out30, 10_401);
        (, uint256 u, uint256 c) = _curve(c30);
        assertEq(u, 29);
        assertEq(c, 989_599);
        bytes32 entry3 = keccak256("third");
        settlement.setEntry(entry3, alice, true);
        (address c3000, uint256 out3000) = _launch(alice, entry3, 3000);
        assertEq(out3000, 540_484);
        (, u, c) = _curve(c3000);
        assertEq(u, 2970);
        assertEq(c, 459_516);
        assertEq(rc.feesOf(platform), 3 + 1 + 30);
    }

    /// `scBuy(scTick(w1, 10), "U", "b1", 3000)` → curve (3267, 433644), U's coins 468489, U's UNB 6000 of 9000,
    /// platform 33, burned 0; `quoteBuy(c1, 3000, 0)` → { fee: 30, net: 2970, out: 468489, tax: 0, used: 3000 }.
    function test_model_buy_of_3000_ten_minutes_after_launch() public {
        vm.warp(t0 + 10 * MINUTE);
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 3000);
        assertEq(q, 468_489);
        assertEq(used, 3000);
        assertEq(fee, 30);
        assertEq(tax, 0);
        _fund(alice, 9000);
        vm.prank(alice);
        rc.buy(coin, 3000, 0, _now(), alice);
        _assertCurve(3267, 433_644);
        assertEq(IERC20(coin).balanceOf(alice), 468_489);
        assertEq(unb.balanceOf(alice), 6000);
        assertEq(rc.feesOf(platform), 33);
        assertEq(_burned(), 0);
    }

    /// `scSellAll(<the state above>, "U", "b1")` → curve (298, 902133), U's UNB 8939, platform 63: gross 2969, fee 30,
    /// paid 2939. The round trip of 3000 returns 2939.
    function test_model_sell_back_all() public {
        vm.warp(t0 + 10 * MINUTE);
        _fund(alice, 9000);
        vm.prank(alice);
        uint256 got = rc.buy(coin, 3000, 0, _now(), alice);
        uint256 out = _sell(alice, coin, got);
        assertEq(out, 2939);
        _assertCurve(298, 902_133);
        assertEq(unb.balanceOf(alice), 8939);
        assertEq(rc.feesOf(platform), 63);
    }

    /// `quoteSell(c1, 97867)` → { fee: 3, gross: 296, out: 293 }.
    function test_model_quote_sell_of_the_launch_coins() public view {
        (uint256 out, uint256 fee) = rc.quoteSell(coin, 97_867);
        assertEq(out, 293);
        assertEq(fee, 3);
    }

    /// The snipe tax by minute: `snipeTax(c1, 0)`, `(c1, 1)`, `(c1, 4)`, `(c1, 5)` → 5000, 4000, 1000, 0.
    /// `quoteBuy(c1, 300, 5000)` → { fee: 3, net: 147, out: 42194, tax: 150, used: 300 };
    /// `quoteBuy(c1, 300, 4000)` → { fee: 3, net: 177, out: 50367, tax: 120, used: 300 };
    /// `quoteBuy(c1, 300, 2500)` → { fee: 3, net: 222, out: 62364, tax: 75, used: 300 } (at 150 s, between minutes).
    function test_model_snipe_tax_by_minute() public {
        uint256[4] memory minute = [uint256(0), 1, 4, 5];
        uint256[4] memory bps = [uint256(5000), 4000, 1000, 0];
        for (uint256 i; i < 4; ++i) {
            vm.warp(t0 + minute[i] * MINUTE);
            assertEq(rc.snipeTaxBps(coin), bps[i]);
        }
        uint256[3] memory at = [uint256(0), 60, 150];
        uint256[3] memory out = [uint256(42_194), 50_367, 62_364];
        uint256[3] memory tax = [uint256(150), 120, 75];
        for (uint256 i; i < 3; ++i) {
            vm.warp(t0 + at[i]);
            (uint256 q, uint256 used, uint256 fee, uint256 t) = rc.quoteBuy(coin, 300);
            assertEq(q, out[i]);
            assertEq(used, 300);
            assertEq(fee, 3);
            assertEq(t, tax[i]);
        }
    }

    /// `scBuy(w1, "A1", "b1", 10000)` (in the launch's minute) → curve (5197, 311192), A1's coins 590941, A1's UNB
    /// 2000 of 12000, platform 103, burned 5000.
    function test_model_snipe_buy_burns_half() public {
        _fund(alice, 12_000);
        vm.prank(alice);
        rc.buy(coin, 10_000, 0, _now(), alice);
        _assertCurve(5197, 311_192);
        assertEq(IERC20(coin).balanceOf(alice), 590_941);
        assertEq(unb.balanceOf(alice), 2000);
        assertEq(rc.feesOf(platform), 103);
        assertEq(_burned(), 5000);
    }

    /// `scBuy(scTick(w1, 1), "U", "b1", 300)` → curve (474, 851766), coins 50367, platform 6, burned 120; and the dust
    /// buy `scBuy(scTick(w1, 4), "U", "b1", 2)` → curve (298, 901834), coins 299, platform 4, burned 0: a fee rounded
    /// up to one unit leaves no tax.
    function test_model_buys_inside_the_window() public {
        vm.warp(t0 + MINUTE);
        _buy(alice, coin, 300);
        _assertCurve(474, 851_766);
        assertEq(IERC20(coin).balanceOf(alice), 50_367);
        assertEq(rc.feesOf(platform), 6);
        assertEq(_burned(), 120);
    }

    function test_model_dust_buy_inside_the_window() public {
        vm.warp(t0 + 4 * MINUTE);
        _buy(alice, coin, 2);
        _assertCurve(298, 901_834);
        assertEq(IERC20(coin).balanceOf(alice), 299);
        assertEq(rc.feesOf(platform), 4);
        assertEq(_burned(), 0);
    }

    /// The filling buy: `quoteBuy(c1, 100000, 0)` → { fee: 75, net: 7340, out: 682133, tax: 0, used: 7415 } and
    /// `quoteBuy(c1, 100000, 5000)` → { fee: 150, net: 7340, out: 682133, tax: 7490, used: 14980 };
    /// `scBuy(scTick(w1, 10), "A1", "b1", 12000)` → curve (7637, 220000), A1's coins 682133, A1's UNB 4585, platform
    /// 78, ready to graduate; and `every_curve_can_pay_its_holders` there: `quoteSell(cf, 780000)` → gross 7636 ≤ 7637.
    function test_model_the_filling_buy() public {
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 100_000);
        assertEq(q, 682_133);
        assertEq(used, 14_980);
        assertEq(fee, 150);
        assertEq(tax, 7490);
        vm.warp(t0 + 10 * MINUTE);
        (q, used, fee, tax) = rc.quoteBuy(coin, 100_000);
        assertEq(q, 682_133);
        assertEq(used, 7415);
        assertEq(fee, 75);
        assertEq(tax, 0);

        graduation.setMode(MockGraduation.Mode.Revert); // hold it at the model's "ready" state to read the curve
        _fund(alice, 12_000);
        vm.prank(alice);
        rc.buy(coin, 12_000, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        _assertCurve(7637, 220_000);
        assertEq(IERC20(coin).balanceOf(alice), 682_133);
        assertEq(unb.balanceOf(alice), 4585);
        assertEq(rc.feesOf(platform), 78);
        // Selling every circulating coin at once, uncapped: ⌊(7637 + 3000) · 780000 / (220000 + 86428 + 780000)⌋.
        uint256 gross = (7637 + M_VIRTUAL_UNB) * 780_000 / (220_000 + 86_428 + 780_000);
        assertEq(gross, 7636);

        graduation.setMode(MockGraduation.Mode.Ok);
        rc.graduate(coin);
        assertEq(graduation.seededUnb(coin), 7637);
        assertEq(graduation.seededCoins(coin), 220_000);
    }

    /// The same opening at the spec's numbers: each result divided by its unit is the model's to within 0.001%. They
    /// differ by the model's coarser rounding: it floors to 1,000 coins and truncates its virtual coin reserve by 0.57
    /// of a unit, so after two trades its curve keeps two coin units more than the spec-scale one.
    function test_the_spec_scale_matches_the_model_scaled() public {
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        uint256 coinUnit = 1000 ether;
        uint256 unbUnit = 10_000 ether;
        (address c,) = _launch(lister, ENTRY, 300 * unbUnit);
        assertApproxEqRel(IERC20(c).balanceOf(lister) / coinUnit, 97_867, 1e13);
        (, uint256 u, uint256 cns) = _curve(c);
        assertApproxEqRel(u / unbUnit, 297, 1e13);
        assertApproxEqRel(cns / coinUnit, 902_133, 1e13);
        _buy(alice, c, 10_000 * unbUnit); // the snipe at launch
        assertApproxEqRel(IERC20(c).balanceOf(alice) / coinUnit, 590_941, 1e13);
        assertEq(_burned(), 5000 * unbUnit);
        (, u, cns) = _curve(c);
        assertApproxEqRel(u / unbUnit, 5197, 1e13);
        assertApproxEqRel(cns / coinUnit, 311_192, 1e13);
    }

    function _curve(address c) private view returns (CoinState s, uint256 u, uint256 cns) {
        (s,, u, cns) = rc.curveOf(c);
    }

    function _assertCurve(uint256 u, uint256 c) private view {
        (uint256 ru, uint256 rc_) = _reserves(coin);
        assertEq(ru, u, "curve UNB");
        assertEq(rc_, c, "curve coins");
    }

    /// UNB burned so far: every UNB the test minted, less what is still held anywhere.
    function _burned() private view returns (uint256) {
        return _minted - unb.totalSupply();
    }
}
