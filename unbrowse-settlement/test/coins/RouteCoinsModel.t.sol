// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";

/// @notice The curve against the Quint model (`spec/coins/coins.qnt`, module `coins_current`), number for number.
///
///         Units. The model counts one coin unit as 1,000 coins and one UNB unit as 10,000 UNB, time in minutes. Here
///         `RouteCoins` is deployed at the model's own numbers in base units: supply 1,000,000, all of it on the curve,
///         virtual UNB 3,000, so one base unit is one model unit and every rounding matches; a model minute is 60
///         seconds. `test_the_spec_scale_matches_the_model_scaled` repeats the opening at the spec's numbers (1e9
///         coins of 18 decimals, 30M UNB), where a model coin unit is 1e21 base units and a UNB unit 1e22.
///
///         Every expected number was read from the model on 11 Nov 2026 with Quint 0.33.1, from
///         `unbrowse-settlement/spec/coins`, as `echo '<expr>' | quint -r coins.qnt::coins_current` (no holdback, no
///         virtual coins), with
///         `w1 = scLaunch(world0, "b1", "L", 300)` and `c1 = w1.coins.get("b1")`. The expression is next to each.
contract RouteCoinsModelTest is CoinsBase {
    uint256 private constant M_SUPPLY = 1_000_000;
    uint256 private constant M_VIRTUAL_UNB = 3000;
    uint256 private constant MINUTE = 60;

    address private coin;
    uint256 private t0;

    function setUp() public override {
        vm.warp(1_800_000_000);
        _deploy(M_SUPPLY, M_VIRTUAL_UNB);
        t0 = _now();
        (coin,) = _launch(lister, ENTRY, 300); // w1
    }

    /// `(c1.curveUnb, c1.curveCoins, w1.bal.get("b1").get("L"), w1.unb.get("L"), w1.unb.get("platform"),
    /// w1.unb.get("burned"))` → (297, 909919, 90081, 0, 3, 0).
    function test_model_launch_of_300() public view {
        _assertCurve(297, 909_919);
        assertEq(IERC20(coin).balanceOf(lister), 90_081);
        assertEq(unb.balanceOf(lister), 0);
        assertEq(rc.feesOf(platform), 3);
        assertEq(_burned(), 0);
    }

    /// `spot(c1)` → 3623399, UNB per coin scaled by 1e9 (the contract scales by 1e18).
    function test_model_spot_price() public view {
        assertEq(rc.priceOf(coin) / 1e9, 3_623_399);
    }

    /// `scLaunch(world0, "b1", "L", 30)` → curve (29, 990426), L's coins 9574, fee 1; and
    /// `scLaunch(world0, "b1", "A1", 3000)` → curve (2970, 502513), coins 497487, fee 30.
    function test_model_launches_of_30_and_3000() public {
        settlement.setEntry(ENTRY2, lister2, true);
        (address c30, uint256 out30) = _launch(lister2, ENTRY2, 30);
        assertEq(out30, 9574);
        (, uint256 u, uint256 c) = _curve(c30);
        assertEq(u, 29);
        assertEq(c, 990_426);
        bytes32 entry3 = keccak256("third");
        settlement.setEntry(entry3, alice, true);
        (address c3000, uint256 out3000) = _launch(alice, entry3, 3000);
        assertEq(out3000, 497_487);
        (, u, c) = _curve(c3000);
        assertEq(u, 2970);
        assertEq(c, 502_513);
        assertEq(rc.feesOf(platform), 3 + 1 + 30);
    }

    /// `scBuy(scTick(w1, 10), "U", "b1", 3000)` → curve (3267, 478699), U's coins 431220, U's UNB 6000 of 9000,
    /// platform 33, burned 0; `quoteBuy(c1, 3000, 0)` → { fee: 30, net: 2970, out: 431220, tax: 0, used: 3000 }.
    function test_model_buy_of_3000_ten_minutes_after_launch() public {
        vm.warp(t0 + 10 * MINUTE);
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 3000);
        assertEq(q, 431_220);
        assertEq(used, 3000);
        assertEq(fee, 30);
        assertEq(tax, 0);
        _fund(alice, 9000);
        vm.prank(alice);
        rc.buy(coin, 3000, 0, _now(), alice);
        _assertCurve(3267, 478_699);
        assertEq(IERC20(coin).balanceOf(alice), 431_220);
        assertEq(unb.balanceOf(alice), 6000);
        assertEq(rc.feesOf(platform), 33);
        assertEq(_burned(), 0);
    }

    /// `scSellAll(<the state above>, "U", "b1")` → curve (298, 909919), U's UNB 8939, platform 63: gross 2969, fee 30,
    /// paid 2939. The round trip of 3000 returns 2939.
    function test_model_sell_back_all() public {
        vm.warp(t0 + 10 * MINUTE);
        _fund(alice, 9000);
        vm.prank(alice);
        uint256 got = rc.buy(coin, 3000, 0, _now(), alice);
        uint256 out = _sell(alice, coin, got);
        assertEq(out, 2939);
        _assertCurve(298, 909_919);
        assertEq(unb.balanceOf(alice), 8939);
        assertEq(rc.feesOf(platform), 63);
    }

    /// `quoteSell(c1, 90081)` → { fee: 3, gross: 296, out: 293 }.
    function test_model_quote_sell_of_the_launch_coins() public view {
        (uint256 out, uint256 fee) = rc.quoteSell(coin, 90_081);
        assertEq(out, 293);
        assertEq(fee, 3);
    }

    /// The snipe tax by minute: `snipeTax(c1, 0)`, `(c1, 1)`, `(c1, 4)`, `(c1, 5)` → 5000, 4000, 1000, 0.
    /// `quoteBuy(c1, 300, 5000)` → { fee: 3, net: 147, out: 38838, tax: 150, used: 300 };
    /// `quoteBuy(c1, 300, 4000)` → { fee: 3, net: 177, out: 46360, tax: 120, used: 300 };
    /// `quoteBuy(c1, 300, 2500)` → { fee: 3, net: 222, out: 57403, tax: 75, used: 300 } (at 150 s, between minutes).
    function test_model_snipe_tax_by_minute() public {
        uint256[4] memory minute = [uint256(0), 1, 4, 5];
        uint256[4] memory bps = [uint256(5000), 4000, 1000, 0];
        for (uint256 i; i < 4; ++i) {
            vm.warp(t0 + minute[i] * MINUTE);
            assertEq(rc.snipeTaxBps(coin), bps[i]);
        }
        uint256[3] memory at = [uint256(0), 60, 150];
        uint256[3] memory out = [uint256(38_838), 46_360, 57_403];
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

    /// `scBuy(w1, "A1", "b1", 10000)` (in the launch's minute) → curve (5197, 365988), A1's coins 543931, A1's UNB
    /// 2000 of 12000, platform 103, burned 5000.
    function test_model_snipe_buy_burns_half() public {
        _fund(alice, 12_000);
        vm.prank(alice);
        rc.buy(coin, 10_000, 0, _now(), alice);
        _assertCurve(5197, 365_988);
        assertEq(IERC20(coin).balanceOf(alice), 543_931);
        assertEq(unb.balanceOf(alice), 2000);
        assertEq(rc.feesOf(platform), 103);
        assertEq(_burned(), 5000);
    }

    /// `scBuy(scTick(w1, 1), "U", "b1", 300)` → curve (474, 863559), coins 46360, platform 6, burned 120; and the dust
    /// buy `scBuy(scTick(w1, 4), "U", "b1", 2)` → curve (298, 909644), coins 275, platform 4, burned 0: a fee rounded
    /// up to one unit leaves no tax.
    function test_model_buys_inside_the_window() public {
        vm.warp(t0 + MINUTE);
        _buy(alice, coin, 300);
        _assertCurve(474, 863_559);
        assertEq(IERC20(coin).balanceOf(alice), 46_360);
        assertEq(rc.feesOf(platform), 6);
        assertEq(_burned(), 120);
    }

    function test_model_dust_buy_inside_the_window() public {
        vm.warp(t0 + 4 * MINUTE);
        _buy(alice, coin, 2);
        _assertCurve(298, 909_644);
        assertEq(IERC20(coin).balanceOf(alice), 275);
        assertEq(rc.feesOf(platform), 4);
        assertEq(_burned(), 0);
    }

    /// The top of the curve: no buy takes the last coin, so there is no filling buy and nothing to refund.
    /// `quoteBuy(c1, 100000, 5000)` → { fee: 1000, out: 852554, tax: 50000, used: 100000 } and
    /// `quoteBuy(c1, 100000, 0)` → { fee: 1000, out: 880592, tax: 0, used: 100000 };
    /// `scBuy(scTick(w1, 10), "A1", "b1", 12000)` → curve (12177, 197668), A1's coins 712251, A1's UNB 0 (all of it
    /// taken), platform 123, still trading; and `every_curve_can_pay_its_holders` there: selling every circulating coin
    /// at once, uncapped, `⌊(12177 + 3000) · 802332 / (197668 + 802332)⌋` = 12176 ≤ 12177.
    function test_model_the_top_of_the_curve() public {
        (uint256 q, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, 100_000);
        assertEq(q, 852_554);
        assertEq(used, 100_000);
        assertEq(fee, 1000);
        assertEq(tax, 50_000);
        vm.warp(t0 + 10 * MINUTE);
        (q, used, fee, tax) = rc.quoteBuy(coin, 100_000);
        assertEq(q, 880_592);
        assertEq(used, 100_000);
        assertEq(fee, 1000);
        assertEq(tax, 0);

        _fund(alice, 12_000);
        vm.prank(alice);
        rc.buy(coin, 12_000, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading));
        _assertCurve(12_177, 197_668);
        assertEq(IERC20(coin).balanceOf(alice), 712_251);
        assertEq(unb.balanceOf(alice), 0);
        assertEq(rc.feesOf(platform), 123);
        uint256 gross = (12_177 + M_VIRTUAL_UNB) * 802_332 / (197_668 + 802_332);
        assertEq(gross, 12_176);
    }

    /// The same opening at the spec's numbers: each result divided by its unit is the model's to within 0.001%. They
    /// differ only by the model's coarser rounding (it floors to 1,000 coins).
    function test_the_spec_scale_matches_the_model_scaled() public {
        _deploy(SUPPLY, VIRTUAL_UNB);
        uint256 coinUnit = 1000 ether;
        uint256 unbUnit = 10_000 ether;
        (address c,) = _launch(lister, ENTRY, 300 * unbUnit);
        assertApproxEqRel(IERC20(c).balanceOf(lister) / coinUnit, 90_081, 1e13);
        (, uint256 u, uint256 cns) = _curve(c);
        assertApproxEqRel(u / unbUnit, 297, 1e13);
        assertApproxEqRel(cns / coinUnit, 909_919, 1e13);
        _buy(alice, c, 10_000 * unbUnit); // the snipe at launch
        assertApproxEqRel(IERC20(c).balanceOf(alice) / coinUnit, 543_931, 1e13);
        assertEq(_burned(), 5000 * unbUnit);
        (, u, cns) = _curve(c);
        assertApproxEqRel(u / unbUnit, 5197, 1e13);
        assertApproxEqRel(cns / coinUnit, 365_988, 1e13);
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
