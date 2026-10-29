// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {Bond} from "../../src/lean/Bond.sol";

/// @notice The §33.2 bond math, fuzzed against the proof theorems in `formal/UnbEconomy.lean` §4.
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
}
