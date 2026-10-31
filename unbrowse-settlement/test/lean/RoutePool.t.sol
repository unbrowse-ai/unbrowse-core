// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";

/// The stake books on their own, with the epoch handed in, so a test can drive any order of writes.
contract BookHarness {
    using RoutePool for RoutePool.Book;

    RoutePool.Book internal _bk;

    function pool(bytes32 r, uint256 p, uint64 e) external returns (uint256) {
        return _bk.pool(r, p, e);
    }

    function qualify(bytes32 r, address w, uint64 e) external {
        _bk.qualify(r, w, e);
    }

    function disqualify(bytes32 r, address w, uint64 e) external {
        _bk.disqualify(r, w, e);
    }

    function stake(bytes32 r, address w, uint256 a, uint256 filled, uint64 e) external {
        _bk.stake(r, w, a, filled, e);
    }

    function unstake(bytes32 r, address w, uint256 a, uint64 e) external {
        _bk.unstake(r, w, a, e);
    }

    function collect(bytes32 r, address w, uint64 e) external returns (uint256) {
        return _bk.collect(r, w, e);
    }

    function forfeit(address w) external returns (uint256) {
        return _bk.forfeit(w);
    }

    function clear(bytes32 r, address w, uint64 e) external returns (uint256) {
        return _bk.clear(r, w, e);
    }

    function stakeOf(bytes32 r, address w, uint64 e) external view returns (uint256, bool, uint256) {
        return _bk.stakeOf(r, w, e);
    }

    function routeOf(bytes32 r, uint64 e) external view returns (uint256, uint256, uint256, uint256) {
        return _bk.routeOf(r, e);
    }

    function assigned(address w) external view returns (uint256) {
        return _bk.assigned[w];
    }
}

/// R6.24 to R6.27 on the books: checkpointing against a model that pays every claim to every counted stake by a loop,
/// the warm-up, the gate, the pool never paying out more than it took, and the forfeit (`formal/UnbPool.lean`).
contract RoutePoolTest is Test {
    BookHarness b;
    bytes32 constant R = keccak256("route");
    bytes32 constant R2 = keccak256("another route");
    uint256 constant K = 1e36;
    uint256 constant N = 4;
    uint256 constant BIG = type(uint128).max;

    address[N] w;

    // The model: per staker, stake past the warm-up, stake warming and its epoch, entries past the gate, and what it
    // is owed exactly (scaled by K).
    uint256[N] mAmount;
    uint256[N] mWarm;
    uint64[N] mWarmEpoch;
    uint256[N] mGates;
    uint256[N] mOwedK;
    uint256[N] mCheckpoints;
    uint256[N] collected;
    uint256 pooledIn;
    uint256 collectedOut;

    function setUp() public {
        b = new BookHarness();
        for (uint256 i; i < N; ++i) {
            w[i] = address(uint160(0x1000 + i));
        }
    }

    // ─────────────────────────────────────────── the model

    function _mFold(uint64 e) internal {
        for (uint256 i; i < N; ++i) {
            if (mWarm[i] != 0 && mWarmEpoch[i] < e) {
                mAmount[i] += mWarm[i];
                mWarm[i] = 0;
            }
        }
    }

    function _mPool(uint256 p, uint64 e) internal returns (uint256 took) {
        _mFold(e);
        uint256 total;
        for (uint256 i; i < N; ++i) {
            if (mGates[i] != 0) total += mAmount[i];
        }
        if (total == 0 || p == 0) return 0;
        for (uint256 i; i < N; ++i) {
            // The exact share, independent of the books' running sum: p·σ/Σ, kept scaled by K.
            if (mGates[i] != 0) mOwedK[i] += Math.mulDiv(p * mAmount[i], K, total);
        }
        return p;
    }

    /// Runs one random write on the books and the model, in epoch `e`.
    function _step(uint256 r, uint64 e) internal {
        uint256 i = (r >> 8) % N;
        uint256 op = r % 7;
        uint256 x = r >> 64;
        if (op == 0 || op == 1) {
            // A claim pools part of its contributor share.
            uint256 p = bound(x, 0, 1e24);
            uint256 took = b.pool(R, p, e);
            assertEq(took, _mPool(p, e), "the pool takes p exactly when stake counts");
            pooledIn += took;
        } else if (op == 2) {
            uint256 a = bound(x, 1, 1e27);
            b.stake(R, w[i], a, BIG, e);
            _mFold(e);
            mWarm[i] += a;
            mWarmEpoch[i] = e;
            mCheckpoints[i] += 1;
        } else if (op == 3) {
            (uint256 staked,,) = b.stakeOf(R, w[i], e);
            if (staked == 0) return;
            uint256 a = bound(x, 1, staked);
            b.unstake(R, w[i], a, e);
            _mFold(e);
            uint256 fromWarm = a < mWarm[i] ? a : mWarm[i];
            mWarm[i] -= fromWarm;
            mAmount[i] -= a - fromWarm;
            mCheckpoints[i] += 1;
        } else if (op == 4) {
            b.qualify(R, w[i], e);
            _mFold(e);
            mGates[i] += 1;
            mCheckpoints[i] += 1;
        } else if (op == 5) {
            if (mGates[i] == 0) return;
            b.disqualify(R, w[i], e);
            _mFold(e);
            mGates[i] -= 1;
            mCheckpoints[i] += 1;
        } else {
            uint256 got = b.collect(R, w[i], e);
            collected[i] += got;
            collectedOut += got;
            mCheckpoints[i] += 1;
        }
    }

    function _checkAgainstModel(uint64 e) internal view {
        uint256 owed;
        for (uint256 i; i < N; ++i) {
            (uint256 staked,, uint256 earned) = b.stakeOf(R, w[i], e);
            assertEq(staked, mAmount[i] + mWarm[i], "staked");
            uint256 total = collected[i] + earned;
            uint256 exact = mOwedK[i] / K;
            // The books round down, once per pool step in the running sum (under a unit's s/K) and once per checkpoint.
            assertLe(total, exact + 1, "never more than the exact pro-rata share");
            assertGe(total + mCheckpoints[i] + 2, exact, "and short of it only by rounding");
            owed += earned;
            assertEq(b.assigned(w[i]), mAmount[i] + mWarm[i], "assigned is the sum of the stakes");
        }
        (,,, uint256 held) = b.routeOf(R, e);
        assertEq(held, pooledIn - collectedOut, "the pool holds what it took less what was collected");
        assertLe(owed, held, "the stakers are never owed more than the pool holds");
        assertLe(collectedOut + owed, pooledIn, "payouts never exceed the pool");
    }

    /// Checkpointing across stake changes: for any order of stakes, unstakes, gates, claims, collections and epoch
    /// closes, each staker's earnings are its exact pro-rata share of every claim made while its stake counted, short
    /// only by rounding, and the stakers together never take more than the pool did.
    function testFuzz_checkpointingMatchesTheModel(uint256 seed) public {
        uint64 e = 100;
        for (uint256 k; k < 80; ++k) {
            uint256 r = uint256(keccak256(abi.encode(seed, k)));
            if (r % 11 == 0) e += uint64(1 + (r >> 200) % 3); // an epoch closes, or a few do
            else _step(r, e);
        }
        _checkAgainstModel(e);
        _checkAgainstModel(e + 1); // the views fold warm stake read-only, like a touch would
    }

    // ─────────────────────────────────────────── the warm-up (R6.27)

    /// Stake added in epoch t earns nothing from claims made in t, however many, and earns from the first claim after
    /// t closes. Stake that was already counting takes all of t's claims.
    function testFuzz_stakeAddedInAnEpochEarnsNothingThatEpoch(
        uint96 early,
        uint96 late,
        uint64[4] memory ps,
        uint8 gap
    ) public {
        vm.assume(early > 0 && late > 0);
        uint64 t = 50;
        b.qualify(R, w[0], t - 1);
        b.qualify(R, w[1], t - 1);
        b.stake(R, w[0], early, BIG, t - 1);
        // w[1] stakes in t, just before a batch of claims in t.
        b.stake(R, w[1], late, BIG, t);
        uint256 total;
        for (uint256 k; k < ps.length; ++k) {
            total += b.pool(R, ps[k], t);
        }
        (,, uint256 lateEarned) = b.stakeOf(R, w[1], t);
        assertEq(lateEarned, 0, "just-in-time stake earns nothing in its own epoch");
        (,, uint256 earlyEarned) = b.stakeOf(R, w[0], t);
        assertLe(earlyEarned, total);
        assertGe(earlyEarned + ps.length + 1, total, "the counted stake took the whole epoch's pool");
        // Unstaking within t takes it back with nothing earned.
        uint256 snap = vm.snapshotState();
        b.unstake(R, w[1], late, t);
        assertEq(b.collect(R, w[1], t), 0);
        vm.revertToState(snap);
        // After t closes, both share the next claim pro rata.
        uint64 later = t + 1 + gap % 5;
        uint256 p = 1e18;
        b.pool(R, p, later);
        (,, uint256 lateAfter) = b.stakeOf(R, w[1], later);
        uint256 exact = p * late / (uint256(early) + late);
        assertLe(lateAfter, exact);
        assertGe(lateAfter + 1, exact);
    }

    function test_stakeTakenOffStopsCountingAtOnce() public {
        b.qualify(R, w[0], 1);
        b.qualify(R, w[1], 1);
        b.stake(R, w[0], 1 ether, BIG, 1);
        b.stake(R, w[1], 1 ether, BIG, 1);
        b.pool(R, 100, 2); // both warm: 50 each
        b.unstake(R, w[1], 1 ether, 2);
        b.pool(R, 100, 2); // only w[0] counts
        (,, uint256 e0) = b.stakeOf(R, w[0], 2);
        (,, uint256 e1) = b.stakeOf(R, w[1], 2);
        assertEq(e0, 150);
        assertEq(e1, 50);
        (uint256 counted,,,) = b.routeOf(R, 2);
        assertEq(counted, 1 ether);
    }

    // ─────────────────────────────────────────── the gate (R6.27)

    /// Stake on a route where the wallet has no entry past the gate is recorded and earns nothing; and with no counted
    /// stake the pool takes nothing, so the entry is paid all of c (`UnbPool.ungated_earns_nothing`,
    /// `no_stake_all_to_entry`).
    function testFuzz_ungatedStakeEarnsNothing(uint96 a, uint64 p) public {
        vm.assume(a > 0);
        b.stake(R, w[0], a, BIG, 1);
        assertEq(b.pool(R, p, 3), 0, "nothing counts, so the pool takes nothing");
        (uint256 staked, bool counted, uint256 earned) = b.stakeOf(R, w[0], 3);
        assertEq(staked, a, "recorded");
        assertFalse(counted);
        assertEq(earned, 0);
        // Passing the gate makes it count from then on, not before.
        b.qualify(R, w[0], 3);
        assertEq(b.pool(R, p, 3), p);
        (,, earned) = b.stakeOf(R, w[0], 3);
        assertLe(earned, p);
        assertGe(earned + 1, p);
    }

    function test_theLastEntryLeavingTheGateStopsTheStake() public {
        b.stake(R, w[0], 1 ether, BIG, 1);
        b.qualify(R, w[0], 1);
        b.qualify(R, w[0], 1); // two entries past the gate
        b.disqualify(R, w[0], 2);
        assertEq(b.pool(R, 100, 2), 100, "one entry is enough");
        b.disqualify(R, w[0], 2);
        assertEq(b.pool(R, 100, 2), 0, "none left: the entry takes it all");
        (,, uint256 earned) = b.stakeOf(R, w[0], 2);
        assertEq(earned, 100, "what it earned before stays owed");
    }

    // ─────────────────────────────────────────── within the bond (R6.24)

    function test_assignedStaysWithinTheBondAcrossRoutes() public {
        b.stake(R, w[0], 6 ether, 10 ether, 1);
        vm.expectRevert(RoutePool.OverBond.selector);
        b.stake(R2, w[0], 4 ether + 1, 10 ether, 1);
        b.stake(R2, w[0], 4 ether, 10 ether, 1);
        assertEq(b.assigned(w[0]), 10 ether);
        vm.expectRevert(RoutePool.OverStake.selector);
        b.unstake(R, w[0], 6 ether + 1, 1);
        b.unstake(R, w[0], 6 ether, 5);
        assertEq(b.assigned(w[0]), 4 ether);
    }

    // ─────────────────────────────────────────── the forfeit (R6.16, `UnbPool.forfeit_takes_route_stake`)

    /// A fraud forfeit takes every route's stake with the bond: nothing stays assigned, no record can be staked on,
    /// unstaked or collected, and clearing takes each out of its route's total and burns what it earned there, after
    /// which the honest stakers take the whole pool.
    function testFuzz_forfeitTakesRouteStakes(uint96 a, uint96 c, uint96 d) public {
        vm.assume(a > 0 && c > 0 && d > 0);
        b.qualify(R, w[0], 1);
        b.qualify(R2, w[0], 1);
        b.qualify(R, w[1], 1);
        b.stake(R, w[0], a, BIG, 1);
        b.stake(R2, w[0], c, BIG, 1);
        b.stake(R, w[1], d, BIG, 1);
        b.pool(R, 1e18, 2);
        b.pool(R2, 1e18, 2);
        (,, uint256 earnedR) = b.stakeOf(R, w[0], 2);

        assertEq(b.forfeit(w[0]), uint256(a) + c, "the forfeit takes all it had assigned");
        assertEq(b.assigned(w[0]), 0);
        (uint256 staked,,) = b.stakeOf(R, w[0], 2);
        assertEq(staked, 0, "every route stake reads zero at once");
        (staked,,) = b.stakeOf(R2, w[0], 2);
        assertEq(staked, 0);
        vm.expectRevert(RoutePool.Forfeited.selector);
        b.collect(R, w[0], 2);
        vm.expectRevert(RoutePool.Forfeited.selector);
        b.unstake(R, w[0], 1, 2);
        vm.expectRevert(RoutePool.Forfeited.selector);
        b.stake(R, w[0], 1, BIG, 2);
        vm.expectRevert(RoutePool.NotForfeited.selector);
        b.clear(R, w[1], 2);

        (uint256 totalBefore,,, uint256 heldBefore) = b.routeOf(R, 2);
        uint256 burned = b.clear(R, w[0], 2);
        assertEq(burned, earnedR, "what it earned there is burned with the bond");
        (uint256 totalAfter,,, uint256 heldAfter) = b.routeOf(R, 2);
        assertEq(totalBefore - totalAfter, a, "and its stake leaves the route's total");
        assertEq(heldBefore - heldAfter, burned);
        assertEq(totalAfter, d);
        // The honest staker now takes the whole of the next claim.
        (,, uint256 before) = b.stakeOf(R, w[1], 2);
        b.pool(R, 1e18, 2);
        (,, uint256 after_) = b.stakeOf(R, w[1], 2);
        assertGe(after_ - before + 1, 1e18);
        // The wallet starts again from nothing on the cleared route.
        b.stake(R, w[0], 1, BIG, 3);
        assertEq(b.assigned(w[0]), 1);
    }
}
