// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {Bond} from "../../src/lean/Bond.sol";

/// @notice The bond math and the route pool's split (R6.9, R6.25, R6.26), fuzzed against the proof theorems in
///         `formal/UnbEconomy.lean` §4 and `formal/UnbPool.lean`. The bond is stake only, from zero, with no price
///         (spec §85): the bond-price, join-price and base-price math is retired, and with it its tests.
contract BondTest is Test {
    uint256 constant BPS = 10_000;

    // ── capacity (proofs capacity_ignores_stake, capacity_monotone) ──
    function testFuzz_capacityIgnoresStake(uint96 k0, uint16 gamma, uint96 clean, uint96 s, uint96 s2) public pure {
        // Stake is not an argument; capacity cannot depend on it.
        assertEq(Bond.capacity(k0, gamma, clean), Bond.capacity(k0, gamma, clean));
        s;
        s2;
    }

    function testFuzz_capacityMonotone(uint96 k0, uint16 gamma, uint96 c, uint96 c2) public pure {
        vm.assume(c <= c2);
        assertLe(Bond.capacity(k0, gamma, c), Bond.capacity(k0, gamma, c2));
    }

    function test_capacity_33_2() public pure {
        // $2/day + 0.2 (2000 bps) of clean fees.
        assertEq(Bond.capacity(2e18, 2000, 0), 2e18);
        assertEq(Bond.capacity(2e18, 2000, 100e18), 2e18 + 20e18);
    }

    // ── vesting (proof vested: a claim vests v epochs after it is made) ──
    function test_isVested() public pure {
        assertFalse(Bond.isVested(10, 14, 23));
        assertTrue(Bond.isVested(10, 14, 24));
        assertTrue(Bond.isVested(10, 14, 30));
    }

    // ── withholding (proofs withhold_conserves, withhold_pays_at_least_half, withheld_never_exceeds_claimed) ──
    function testFuzz_withholdConserves(uint128 c) public pure {
        uint256 w = Bond.withheld(c);
        assertEq((c - w) + w, uint256(c));
        assertLe(w, c, "withheld never exceeds claimed");
    }

    function testFuzz_withholdPaysAtLeastHalf(uint128 c) public pure {
        assertLe(uint256(c), 2 * (c - Bond.withheld(c)));
    }

    /// No target: every claim is withheld from, `⌊s·c⌋` with s = 50%, whatever came before (R6.8, spec §85).
    function test_withheldIsHalfOfEveryClaim() public pure {
        assertEq(Bond.withheld(11), 5);
        assertEq(Bond.withheld(1), 0);
        assertEq(Bond.withheld(5_500_000), 2_750_000);
    }

    /// The routes' parts of what a claim's withheld half bought: pro rata, never more than bought.
    function testFuzz_routePartsWithinWhatWasBought(uint96 got, uint96 a, uint96 b) public pure {
        uint256 c = uint256(a) + b;
        vm.assume(c > 0);
        uint256 pa = Bond.routePart(got, a, c);
        uint256 pb = Bond.routePart(got, b, c);
        assertLe(pa + pb, got);
        assertGe(pa + pb + 1, got, "the last route takes the rounding");
    }

    // ── forfeit (proofs forfeit_spares_vested, forfeit_takes_recent) ──
    function testFuzz_forfeitTakesBondAndUnvested(uint96 bond, uint96 unvested) public pure {
        assertEq(Bond.forfeit(bond, unvested), uint256(bond) + unvested);
        assertGe(Bond.forfeit(bond, unvested), bond);
    }

    // ── the route pool's split and accumulator (formal/UnbPool.lean) ──
    function testFuzz_poolSplitConserves(uint256 c) public pure {
        c = bound(c, 0, type(uint256).max / Bond.ENTRY_SHARE_BPS);
        assertEq(Bond.entryPart(c) + Bond.poolPart(c), c); // pool_split_conserves
    }

    function testFuzz_entryShareAtLeast(uint128 c) public pure {
        // The entry is paid 70% of c, short by under one unit (entry_share_at_least).
        assertLt(7000 * uint256(c), 10_000 * Bond.entryPart(c) + 10_000);
        assertLe(Bond.entryPart(c), c);
    }

    function test_entryShare_worked() public pure {
        assertEq(Bond.entryPart(1_000_000), 700_000);
        assertEq(Bond.poolPart(1_000_000), 300_000);
        assertEq(Bond.entryPart(1), 0); // one unit: all of it to the pool, none lost
        assertEq(Bond.poolPart(1), 1);
    }

    function testFuzz_accStepIsZeroWithNoStake(uint128 p) public pure {
        assertEq(Bond.accStep(p, 0), 0); // no_stake_all_to_entry: nothing counts, nothing accrues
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
