// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {GraduationBase} from "../utils/GraduationBase.sol";

/// @notice h5-graduation bounded checks: (1) `_quote` against the real v4 swap with a protocol fee set on the coin's
///         pool and another LP's ticks around the price; (2) the price record under push-sample-unwind done with
///         direct PoolManager swaps (no holding across blocks), and the cost of each 1% step.
contract H5GraduationChecks is GraduationBase {
    using StateLibrary for IPoolManager;

    uint256 internal constant PUSH = 3_000_000 ether;

    function _held(address coin) internal view returns (uint256 h) {
        (, h,,) = grad.recordOf(coin);
    }

    // ───────────────────────────────── (1) quote vs fill with a protocol fee and third-party ticks

    function test_quote_equals_fill_with_protocol_fee_and_other_lp_ticks() public {
        address coin = _graduatedCoin();
        PoolKey memory key = _key(coin);
        // The PoolManager's owner (this test) names a protocol-fee controller, which sets v4's maximum (0.1%) one way
        // and 0.05% the other on the coin's pool.
        manager.setProtocolFeeController(address(this));
        uint24 pf = uint24(1000) | (uint24(500) << 12);
        manager.setProtocolFee(key, pf);
        (,, uint24 protocolFee,) = manager.getSlot0(grad.poolIdOf(coin));
        assertEq(protocolFee, pf, "protocol fee live on the coin's pool");

        // Another LP's concentrated liquidity around the price (ticks the quote must walk).
        (, int24 tick,,) = manager.getSlot0(grad.poolIdOf(coin));
        int24 spacing = grad.TICK_SPACING();
        int24 base = (tick / spacing) * spacing;
        _fund(address(actor), 500_000_000 ether);
        vm.prank(alice);
        IERC20(coin).transfer(address(actor), 200_000_000 ether);
        actor.modify(key, base - 10 * spacing, base + 3 * spacing, int256(uint256(5e25)), bytes32(0));
        actor.modify(key, base - 2 * spacing, base + 12 * spacing, int256(uint256(2e25)), bytes32(0));

        uint256[5] memory amounts = [uint256(1 ether), 777 ether, 1_000_000 ether, 25_000_000 ether, 150_000_000 ether];
        for (uint256 i; i < amounts.length; ++i) {
            uint256 q = grad.quoteBuy(coin, amounts[i]);
            uint256 got = _poolBuy(bob, coin, amounts[i]);
            emit log_named_uint("buy  in ", amounts[i]);
            emit log_named_uint("  quote ", q);
            emit log_named_uint("  filled", got);
            assertEq(got, q, "buy fills exactly its quote under a protocol fee");
        }
        for (uint256 i; i < 4; ++i) {
            uint256 q = grad.quoteSell(coin, amounts[i]);
            uint256 got = _poolSell(alice, coin, amounts[i]);
            emit log_named_uint("sell in ", amounts[i]);
            emit log_named_uint("  quote ", q);
            emit log_named_uint("  filled", got);
            assertEq(got, q, "sale fills exactly its quote under a protocol fee");
        }
        // Through RouteCoins too (the door CoinFetch and CoinBounties use, with the quote as their minimum).
        (uint256 rq,,,) = rc.quoteBuy(coin, 12_345 ether);
        _fund(bob, 12_345 ether);
        vm.prank(bob);
        uint256 rgot = rc.buy(coin, 12_345 ether, rq, _now(), bob);
        assertEq(rgot, rq, "RouteCoins buy at its own quote as the minimum");
    }

    // ───────────────────────────────── (2) the price record under push-sample-unwind

    /// @dev One push-sample-unwind in one transaction: buy coins with `PUSH` UNB through another router, poke, sell the
    ///      coins back through another router. Nothing is held across a block.
    function _pushSampleUnwind(address coin, PoolKey memory key, bool buyZeroForOne) internal {
        uint256 c0 = IERC20(coin).balanceOf(address(actor));
        actor.swap(key, buyZeroForOne, -int256(PUSH));
        grad.poke(coin);
        uint256 bought = IERC20(coin).balanceOf(address(actor)) - c0;
        actor.swap(key, !buyZeroForOne, -int256(bought));
    }

    function test_record_steps_one_percent_a_second_without_holding_a_push() public {
        address coin = _graduatedCoin();
        PoolKey memory key = _key(coin);
        bool buyZeroForOne = address(unb) < coin;
        uint256 fair = grad.priceOf(coin);
        uint256 held0 = _held(coin);
        assertEq(held0, fair);
        _fund(address(actor), 100_000_000 ether);
        uint256 unbStart = unb.balanceOf(address(actor));
        uint256 coinStart = IERC20(coin).balanceOf(address(actor));
        (uint256 parkedU,) = grad.parkedOf(coin);
        parkedU;

        uint256 n = 6;
        for (uint256 i; i < n; ++i) {
            _warpBy(1);
            _pushSampleUnwind(coin, key, buyZeroForOne);
            emit log_named_uint("held / fair (1e18) after second", _held(coin) * 1e18 / fair);
        }
        uint256 expect = held0;
        for (uint256 i = 1; i < n; ++i) {
            expect += expect * OBSERVE_STEP_BPS / 10_000;
        }
        uint256 held = _held(coin);
        uint256 cost = unbStart - unb.balanceOf(address(actor));
        assertEq(IERC20(coin).balanceOf(address(actor)), coinStart, "attacker ends holding no coins");
        assertEq(held, expect, "five 1% steps in six seconds, no push held across a block");
        emit log_named_uint("fair price (UNB/coin, 1e18)", fair);
        emit log_named_uint("held after (1e18)", held);
        emit log_named_uint("spot after (1e18)", grad.priceOf(coin));
        emit log_named_uint("attacker UNB cost, total", cost);
        emit log_named_uint("attacker UNB cost per 1% step", cost / (n - 1));
        assertLt(grad.priceOf(coin), fair * 1005 / 1000, "spot is back within 0.5% of where it opened");

        // The 'nearer' rule: with the record leading the pool by more than 1%, an honest first sample of a new second
        // follows the pushed last sample of the second before (one more +1%), and only the next honest second steps
        // it back down 1%.
        uint256 before = _held(coin);
        _warpBy(1);
        grad.poke(coin); // honest, spot near fair
        uint256 afterHonest1 = _held(coin);
        assertEq(afterHonest1, before + before * OBSERVE_STEP_BPS / 10_000, "honest sample steps the record up");
        _warpBy(1);
        grad.poke(coin); // honest again
        uint256 afterHonest2 = _held(coin);
        assertEq(afterHonest2, afterHonest1 - afterHonest1 * OBSERVE_STEP_BPS / 10_000, "then back down 1%");
        emit log_named_uint("held after honest sample 1 (1e18 of fair)", afterHonest1 * 1e18 / fair);
        emit log_named_uint("held after honest sample 2 (1e18 of fair)", afterHonest2 * 1e18 / fair);
    }
}
