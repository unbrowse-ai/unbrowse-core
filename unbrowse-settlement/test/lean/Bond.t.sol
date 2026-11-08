// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {Bond} from "../../src/lean/Bond.sol";

/// @notice The route pool's running sum (R6.26), fuzzed against the proof theorems in `formal/UnbPool.lean`. There is
///         no bond, withholding, vesting or forfeit (Lewis, 8 November 2026), and their math is gone with them.
contract BondTest is Test {
    // ── the route pool's accumulator (formal/UnbPool.lean) ──
    // The whole contributor share goes to the route's pool (docs/STAKE-ROUTES.md rule 1), so there is no entry split
    // left to conserve here: `LeanSettlement`'s split test does (`testFuzz_pool_theSplitConservesTheFee`).

    function testFuzz_accStepIsZeroWithNoStake(uint128 p) public pure {
        // Nothing counts, nothing accrues: the route holds the pool part as `idle` for its bounty (rule 6).
        assertEq(Bond.accStep(p, 0), 0);
    }

    /// For any stakes summing to the route's total, the accumulator pays the stakers together at most the pool
    /// (acc_payouts_within_pool), over several claims in a row.
    function testFuzz_accPayoutsWithinPool(uint96[6] memory stakes, uint64[4] memory pools) public pure {
        uint256 total;
        for (uint256 i; i < stakes.length; ++i) {
            total += stakes[i];
        }
        vm.assume(total > 0);
        uint256 acc;
        uint256 pooled;
        for (uint256 k; k < pools.length; ++k) {
            acc += Bond.accStep(pools[k], total);
            pooled += pools[k];
        }
        uint256 paid;
        for (uint256 i; i < stakes.length; ++i) {
            paid += Bond.accPay(stakes[i], acc);
        }
        assertLe(paid, pooled);
    }

    /// Pro rata: a staker's earnings are its share of the pool, rounded down by less than one unit plus the
    /// accumulator's rounding (`pool_payouts_within_pool` is the exact form).
    function testFuzz_accPayIsProRata(uint96 s, uint96 rest, uint64 p) public pure {
        vm.assume(s > 0);
        uint256 total = uint256(s) + rest;
        uint256 got = Bond.accPay(s, Bond.accStep(p, total));
        uint256 exact = uint256(p) * s / total;
        assertLe(got, exact);
        // The accumulator's floor loses under s/K of a unit before the final floor: at most one unit.
        assertGe(got + 1, exact);
    }
}
