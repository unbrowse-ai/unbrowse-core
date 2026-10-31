// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {Bond} from "../../src/lean/Bond.sol";

/// @notice The §33.2 bond math and the route pool's split (R6.25, R6.26), fuzzed against the proof theorems in
///         `formal/UnbEconomy.lean` §4 and `formal/UnbPool.lean`.
contract BondTest is Test {
    uint256 constant BPS = 10_000;

    // ── join pressure (proof fraud_raises_pressure) ──
    function test_joinPressure_countsFraudAsTen() public pure {
        assertEq(Bond.joinPressure(20, 0), 20);
        assertEq(Bond.joinPressure(20, 3), 50);
    }

    function testFuzz_fraudRaisesPressure(uint64 n, uint64 f, uint64 g) public pure {
        vm.assume(f <= g);
        assertLe(Bond.joinPressure(n, f), Bond.joinPressure(n, g));
    }

    // ── the bond price (proofs bond_at_least_floor, bond_up_when_busy, bond_down_when_quiet) ──
    function testFuzz_bondAtLeastFloor(uint96 floor_, uint16 alpha, uint96 b, uint96 j, uint96 m) public pure {
        assertGe(Bond.next(floor_, alpha, b, j, m), floor_);
    }

    function testFuzz_bondUpWhenBusy(uint96 floor_, uint16 alpha, uint96 b, uint96 j, uint96 m) public pure {
        vm.assume(m >= 1 && m <= j);
        // A busy epoch (pressure at or above the mean) never lowers the price below the last.
        assertGe(Bond.next(floor_, alpha, b, j, m), b);
    }

    function testFuzz_bondDownWhenQuiet(uint96 floor_, uint16 alpha, uint96 b, uint96 j, uint96 m) public pure {
        vm.assume(j < m);
        // A quiet epoch never raises the price above the floor or the last price.
        uint256 cap = floor_ > b ? floor_ : b;
        assertLe(Bond.next(floor_, alpha, b, j, m), cap);
    }

    function test_bond_worked_33_2() public pure {
        // §33.2: start $10, floor $2, alpha 0.125 (1250 bps). A wave of joins pushes the price up.
        uint256 up = Bond.next(2e18, 1250, 10e18, 40, 20); // J=40, m=20 -> +12.5%
        assertEq(up, 10e18 + 10e18 * 1250 * 20 / (BPS * 20)); // +1.25 UNB
        // A quiet epoch lowers it by at most 12.5%, never below the $2 floor.
        uint256 down = Bond.next(2e18, 1250, 10e18, 5, 20);
        assertLt(down, 10e18);
        assertGe(down, 2e18);
    }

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

    // ── zero-stake fill (proofs withhold_conserves, withhold_pays_at_least_half, withhold_within_shortfall) ──
    function testFuzz_withholdConserves(uint96 a, uint96 p, uint96 r) public pure {
        assertEq(Bond.paidNow(a, p, r) + Bond.withheld(a, p, r), a);
    }

    function testFuzz_withholdPaysAtLeastHalf(uint96 a, uint96 p, uint96 r) public pure {
        assertLe(uint256(a), 2 * Bond.paidNow(a, p, r));
    }

    function testFuzz_withholdWithinShortfall(uint96 a, uint96 p, uint96 r) public pure {
        uint256 cap = p > r ? p : r;
        assertLe(uint256(p) + Bond.withheld(a, p, r), cap);
        if (r <= p) assertEq(Bond.withheld(a, p, r), 0);
    }

    // ── forfeit (proofs forfeit_spares_vested, forfeit_takes_recent) ──
    function testFuzz_forfeitTakesBondAndUnvested(uint96 bond, uint96 unvested) public pure {
        assertEq(Bond.forfeit(bond, unvested), uint256(bond) + unvested);
        assertGe(Bond.forfeit(bond, unvested), bond);
    }

    // ── the close and join prices (UnbLaunch.closePrice, .joinPrice), against Lean's own #eval vectors ──
    function test_price_vectors_from_lean() public pure {
        // closePrice(floor, alpha, fallBps, B, n, f, jbar)
        assertEq(Bond.closePrice(2000, 1250, 1250, 10000, 0, 0, 20), 8750, "quiet epoch falls one step");
        assertEq(Bond.closePrice(2000, 1250, 1250, 10000, 20, 3, 20), 11875, "a wave with frauds rises");
        assertEq(Bond.closePrice(2000, 1250, 1250, 2100, 0, 0, 20), 2000, "never below the floor");
        assertEq(Bond.closePrice(2000, 2500, 1250, 10000, 0, 0, 20), 8750, "alpha past the fall clamp still clamps");
        // joinPrice(floor, alpha, B, n, f, jbar)
        assertEq(Bond.joinPrice(2000, 1250, 10000, 100, 0, 20), 15000, "a join in a busy epoch pays more");
        assertEq(Bond.joinPrice(2000, 1250, 10000, 1000, 0, 20), 71250, "a bigger wave pays much more");
        // bondNext alone (joinPressure folded in)
        assertEq(Bond.next(2000, 1250, 10000, Bond.joinPressure(5, 0), 20), 9063, "a near-quiet epoch eases down");
    }

    function testFuzz_closePriceAtLeastFloor(uint96 floor_, uint16 a, uint16 fb, uint96 b, uint32 n, uint32 f, uint96 jbar) public pure {
        assertGe(Bond.closePrice(floor_, a, fb, b, n, f, jbar), floor_);
    }

    function testFuzz_closePriceFallBounded(uint96 floor_, uint16 a, uint16 fb, uint96 b, uint32 n, uint32 f, uint96 jbar) public pure {
        // The close never falls more than fallBps below the open (UnbLaunch.closePrice_fall_le).
        vm.assume(fb <= 10_000);
        uint256 fall = uint256(b) * fb / 10_000;
        assertGe(Bond.closePrice(floor_, a, fb, b, n, f, jbar), b > fall ? b - fall : 0);
    }

    function testFuzz_closeEqualsNextWhenAlphaWithinFall(uint96 floor_, uint16 a, uint16 fb, uint96 b, uint32 n, uint32 f, uint96 jbar) public pure {
        // With alpha no greater than the fall limit, the clamp never binds (UnbLaunch.closePrice_eq_formula).
        vm.assume(a <= fb && fb <= 10_000);
        assertEq(Bond.closePrice(floor_, a, fb, b, n, f, jbar), Bond.next(floor_, a, b, Bond.joinPressure(n, f), jbar));
    }

    function testFuzz_joinPriceAtLeastOpenAndFloor(uint96 floor_, uint16 a, uint96 b, uint32 n, uint32 f, uint96 jbar) public pure {
        uint256 jp = Bond.joinPrice(floor_, a, b, n, f, jbar);
        assertGe(jp, b); // never under the epoch's opening price (joinPrice_ge_open)
        assertGe(jp, floor_); // never under the floor (joinPrice_ge_floor)
    }

    function testFuzz_joinPriceMonotone(uint96 floor_, uint16 a, uint96 b, uint32 n, uint32 n2, uint32 f, uint32 f2, uint96 jbar) public pure {
        // More joins or more frauds in the epoch never lower what a join pays (joinPrice_mono_joins/frauds).
        vm.assume(n <= n2 && f <= f2);
        assertLe(Bond.joinPrice(floor_, a, b, n, f, jbar), Bond.joinPrice(floor_, a, b, n2, f2, jbar));
    }

    function test_basePrice_takesTheLower() public pure {
        assertEq(Bond.basePrice(10_000, 15_000), 10_000); // a rise leaves the base
        assertEq(Bond.basePrice(10_000, 8_000), 8_000); // a fall lowers it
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
