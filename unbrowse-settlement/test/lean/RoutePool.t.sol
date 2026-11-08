// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// The stake books on their own, with the epoch handed in, so a test can drive any order of writes.
contract BookHarness {
    using RoutePool for RoutePool.Book;

    /// A flat multiplier (M = B): weight is stake, so the model reads stake (the early weight has its own tests,
    /// EarlyWeight.t.sol).
    uint256 constant M = 10_000;
    uint256 constant H = 1;

    RoutePool.Book internal _bk;

    /// A line whose payer is another identity paying at the listed price, claimed with the entry's listing: a check
    /// for both (the payer's through `via`).
    function line(bytes32 r, uint256 p, address c, address payer, bytes32 via, uint64 e) external returns (uint256 t) {
        t = _bk.line(r, p, c, payer, via, 0, M, H, e);
        if (payer != c) _bk.check(r, payer, via, M, H, e);
    }

    /// A line claimed without the entry's listing, or under its listed price: a check only for the serving contributor.
    function lineUnpriced(bytes32 r, uint256 p, address c, address payer, bytes32 via, uint64 e) external returns (uint256) {
        return _bk.line(r, p, c, payer, via, 0, M, H, e);
    }

    function check(bytes32 r, address w, bytes32 via, uint64 e) external {
        _bk.check(r, w, via, M, H, e);
    }

    function stake(bytes32 r, address w, uint256 a, uint256 bond, uint64 e) external returns (uint256 over) {
        return _bk.stake(r, w, a, a, false, bond, e);
    }

    function unstake(bytes32 r, address w, uint256 a, uint64 e, uint64 coolUntil) external {
        _bk.unstake(r, w, a, e, coolUntil);
    }

    function release(bytes32 r, address w, uint64 e) external {
        _bk.release(r, w, e);
    }

    function take(bytes32 r, address w, uint64 e) external returns (uint256) {
        return _bk.take(r, w, e);
    }

    /// The epoch of `w`'s latest check on `r` and of its first check through `entry` (what a break report reads).
    function seen(bytes32 r, address w, bytes32 entry) external view returns (uint64 last, uint64 first) {
        uint64 at = _bk.checkedAt[r][w][entry];
        uint64 latest = _bk.stakes[r][w].lastCheck;
        return (latest == 0 ? 0 : latest - 1, at == 0 ? 0 : at - 1);
    }

    function stakeOf(bytes32 r, address w, uint64 e) external view returns (uint256, bool, uint256) {
        return _bk.stakeOf(r, w, e);
    }

    function idleOf(bytes32 r, uint64) external view returns (uint256) {
        return _bk.idleOf(r);
    }

    function routeOf(bytes32 r, uint64 e) external view returns (uint256, uint256, uint256, uint256) {
        return _bk.routeOf(r, e);
    }

    function assigned(address w) external view returns (uint256) {
        return _bk.assigned[w];
    }

    function cooling(address w) external view returns (uint256) {
        return _bk.cooling[w];
    }
}

contract RoutePoolTest is Test {
    BookHarness b;
    bytes32 constant R = keccak256("route");
    bytes32 constant R2 = keccak256("another route");
    bytes32 constant VIA = keccak256("an entry on the route");
    uint256 constant K = 1e36;
    uint256 constant N = 4;
    uint256 constant BIG = type(uint128).max;
    uint64 constant UNBOND = 30;

    address[N] w;
    address constant BUILDER = address(0xB1D);
    address constant PAYER = address(0xFA7);

    // The model: per staker, its stake, the part added or warmed in `mWarmEpoch`, whether it has checked the route
    // (spec §91: checked stake counts until it is taken off), and what it is owed exactly (scaled by K).
    uint256[N] mAmt;
    uint256[N] mWarm;
    uint64[N] mWarmEpoch;
    bool[N] mChecked;
    uint256[N] mOwedK;
    uint256[N] mTouches;
    uint256[N] taken;
    uint256 pooledIn;
    uint256 claims;
    /// What the pool holds because no stake counted when it was paid, for the route's bounty (rule 6): no staker's.
    uint256 mIdle;

    function setUp() public {
        b = new BookHarness();
        for (uint256 i; i < N; ++i) {
            w[i] = address(uint160(0x1000 + i));
        }
    }

    // ─────────────────────────────────────────── the model

    function _counted(uint256 i, uint64 e) internal view returns (uint256) {
        if (!mChecked[i]) return 0;
        return mAmt[i] - (mWarmEpoch[i] == e ? mWarm[i] : 0);
    }

    function _mTotal(uint64 e) internal view returns (uint256 total) {
        for (uint256 i; i < N; ++i) {
            total += _counted(i, e);
        }
    }

    function _mStake(uint256 i, uint256 x, uint64 e) internal {
        if (mWarmEpoch[i] != e) mWarm[i] = 0;
        mAmt[i] += x;
        if (mChecked[i]) {
            mWarm[i] += x;
            mWarmEpoch[i] = e;
        }
        mTouches[i]++;
    }

    function _mUnstake(uint256 i, uint256 x, uint64 e) internal {
        if (mWarmEpoch[i] == e) {
            uint256 fw = x < mWarm[i] ? x : mWarm[i];
            mWarm[i] -= fw;
        }
        mAmt[i] -= x;
        mTouches[i]++;
    }

    function _mCheck(uint256 i, uint64 e) internal {
        if (mAmt[i] == 0 || mChecked[i]) return;
        // Its first check: the stake it holds counts from this epoch's close, and keeps counting (spec §91).
        mWarm[i] = mAmt[i];
        mWarmEpoch[i] = e;
        mChecked[i] = true;
        mTouches[i]++;
    }

    /// The pool takes all of `p`: paid to the stake counted now, or held for the route's bounty (rule 6).
    function _mPool(uint256 p, uint64 e) internal {
        if (p == 0) return;
        pooledIn += p;
        uint256 total = _mTotal(e);
        if (total == 0) {
            mIdle += p;
            return;
        }
        for (uint256 i; i < N; ++i) {
            mOwedK[i] += _counted(i, e) * p * K / total;
        }
        claims++;
    }

    /// A claim on R paid by `payer` through an entry of `contributor`'s: the pool, then a check for both.
    function _claim(uint256 p, uint256 contributor, uint256 payer, uint64 e) internal {
        _mPool(p, e);
        uint256 took = b.line(R, p, w[contributor], w[payer], VIA, e);
        assertEq(took, p, "the pool takes the whole share, counted or held");
        // A line paid by its own contributor checks nothing (§73.5 item 2).
        if (payer != contributor) {
            _mCheck(contributor, e);
            _mCheck(payer, e);
        }
    }

    function _assertMatches(uint64 e) internal view {
        uint256 total = _mTotal(e);
        uint256 paid;
        assertEq(b.idleOf(R, e), mIdle, "held for the bounty, never a staker's");
        for (uint256 i; i < N; ++i) {
            (uint256 staked, bool counts, uint256 earned) = b.stakeOf(R, w[i], e);
            assertEq(staked, mAmt[i], "staked");
            assertEq(counts, _counted(i, e) != 0, "counts");
            uint256 exact = mOwedK[i] / K;
            assertLe(earned + taken[i], exact, "never more than exact");
            // Rounding loses at most a unit per claim and per checkpoint.
            assertGe(earned + taken[i] + claims + mTouches[i] + 2, exact, "within rounding");
            paid += earned + taken[i];
        }
        (uint256 counted,,, uint256 held) = b.routeOf(R, e);
        assertEq(counted, total, "the route's counted stake is the sum of the stakers' counted stake");
        assertLe(paid, pooledIn, "never more than was pooled");
        uint256 out;
        for (uint256 i; i < N; ++i) {
            out += taken[i];
        }
        assertEq(held + out, pooledIn, "held plus taken is what was pooled");
    }

    /// Any order of stakes, unstakes, checks by serving and by paying, claims, takes and epoch closes, including long
    /// idle stretches, pays each staker what a loop over every claim pays it, and the route's counted stake is exactly
    /// the stake whose checks still hold (R6.26, R6.27, `UnbVerify.lapsed_earns_nothing`).
    function testFuzz_checksAndLapsesMatchTheModel(uint256 seed) public {
        uint64 e = 10;
        for (uint256 step; step < 60; ++step) {
            seed = uint256(keccak256(abi.encode(seed, step)));
            uint256 op = seed % 9;
            uint256 i = (seed >> 8) % N;
            uint256 j = (seed >> 16) % N;
            uint256 x = ((seed >> 24) % 1000 + 1) * 1e15;
            if (op == 0) {
                b.stake(R, w[i], x, BIG, e);
                _mStake(i, x, e);
            } else if (op == 1 && mAmt[i] != 0) {
                uint256 y = x % mAmt[i] + 1;
                b.unstake(R, w[i], y, e, e + UNBOND);
                _mUnstake(i, y, e);
            } else if (op == 2 || op == 3 || op == 4) {
                _claim(((seed >> 40) % 1e6 + 1) * 1e12, i, j, e);
            } else if (op == 5) {
                        uint256 got = b.take(R, w[i], e);
                taken[i] += got;
                mTouches[i]++;
            } else if (op == 6) {
                e += 1;
            } else if (op == 7) {
                e += uint64((seed >> 48) % 6 + 1);
            } else if (seed % 97 == 8) {
                e += 1000;
            }
            _assertMatches(e);
        }
    }

    // ─────────────────────────────────────────── checks and lapses (R6.27)

    /// Stake counts from the close of the epoch of its first check and keeps counting until it is taken off (R6.27,
    /// spec §91): there is no timer and no refresh to pay for.
    function test_aCheckMakesStakeCountUntilItIsTakenOff() public {
        b.stake(R, w[0], 10 ether, BIG, 100);
        b.line(R, 1 ether, BUILDER, PAYER, VIA, 100); // no check for w[0]: it neither served nor paid
        (,, uint256 acc0,) = b.routeOf(R, 100);
        (uint256 counted0,,,) = b.routeOf(R, 101);
        assertEq(counted0, 0, "never checked: recorded, earning nothing");
        assertEq(acc0, 0);
        assertEq(b.idleOf(R, 100), 1 ether, "the pool holds the line for the route's bounty");

        b.line(R, 0, BUILDER, w[0], VIA, 101); // w[0] pays for a passed line on the route: its check
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 101), 1 ether);
        assertEq(b.idleOf(R, 101), 2 ether, "warming: it counts from this epoch's close, so this line is held too");
        for (uint64 e = 102; e <= 104; ++e) {
            assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, e), 1 ether, "counted from 101's close");
        }
        assertEq(b.idleOf(R, 104), 2 ether, "and no stake that counts later is paid what was held");
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 1000), 1 ether, "and still counting 900 epochs later");
        (, bool counts, uint256 earned) = b.stakeOf(R, w[0], 2000);
        assertTrue(counts, "checked: it never lapses");
        assertEq(earned, 4 ether, "the four claims while it counted, nothing else");
        (uint64 last, uint64 first) = b.seen(R, w[0], VIA);
        assertEq(first, 101, "the epoch of its first check through the entry (R6.31)");
        assertEq(last, 101);

        b.unstake(R, w[0], 10 ether, 2000, 2000 + UNBOND);
        (, bool stillCounts,) = b.stakeOf(R, w[0], 2000);
        assertFalse(stillCounts, "taken off: it stops counting");
    }

    /// A recheck keeps counting stake counting; stake staked before the first check counts from that check's epoch
    /// close, and stake added while counting counts from its own epoch's close (R6.27, spec §91).
    function test_aRecheckKeepsCountingAndStakeStakedBeforeTheCheckCountsFromItsClose() public {
        b.stake(R, w[0], 1 ether, BIG, 10);
        b.line(R, 0, w[0], PAYER, VIA, 10); // its own entry served another's line: a check
        b.line(R, 1 ether, BUILDER, PAYER, VIA, 10);
        assertEq(b.idleOf(R, 10), 1 ether, "warm in the check's epoch: the pool holds it");
        b.line(R, 0, w[0], PAYER, VIA, 13); // a later check changes nothing: it is already counting
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 16), 1 ether, "still counting");
        b.stake(R, w[0], 1 ether, BIG, 20); // added while counting: counts from 20's close
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 20), 1 ether, "the older stake counts, the new one warms");
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 21), 1 ether, "and both count from its close");
        (uint256 staked,,) = b.stakeOf(R, w[0], 21);
        assertEq(staked, 2 ether);
    }

    /// A route nobody touched for a thousand epochs claims in bounded gas, and the stake checked there still counts:
    /// with no lapse there is no bucket to fold, so the gap's length costs nothing (spec §91).
    function test_aRouteIdleForAThousandEpochsClaimsInBoundedGas() public {
        uint256 g1000 = _idleClaimGas(R, 1000);
        uint256 gMillion = _idleClaimGas(R2, 1_000_000);
        emit log_named_uint("a claim on a route idle 1,000 epochs, gas", g1000);
        emit log_named_uint("a claim on a route idle 1,000,000 epochs, gas", gMillion);
        assertLt(g1000, 130_000, "a warm-up fold and a claim, no buckets");
        assertApproxEqAbs(g1000, gMillion, 2_000, "the gap's length costs nothing");
    }

    /// Four stakers, each checking in a different epoch, then `gap` epochs with no touch, then one claim: its gas.
    function _idleClaimGas(bytes32 r, uint64 gap) internal returns (uint256 used) {
        for (uint256 i; i < N; ++i) {
            b.stake(r, w[i], 1 ether, BIG, 50);
            b.check(r, w[i], VIA, 50 + uint64(i));
        }
        assertEq(b.line(r, 1 ether, BUILDER, PAYER, VIA, 54), 1 ether);
        uint256 g = gasleft();
        uint256 took = b.line(r, 1 ether, BUILDER, PAYER, VIA, 54 + gap);
        used = g - gasleft();
        assertEq(took, 1 ether, "checked stake still counts after the gap");
        (uint256 counted,,,) = b.routeOf(r, 54 + gap);
        assertEq(counted, 4 ether, "all four checked by 54, and none of it lapsed");
    }

    /// The payer's own line is a check, whoever submits it: a payee that never claims can't keep a verifier out, since
    /// the payer can claim it itself (R6.29). On the books a check is the line, not the submitter.
    function test_aPayersLineIsItsCheck() public {
        b.stake(R, PAYER, 5 ether, BIG, 7);
        b.line(R, 1 ether, BUILDER, PAYER, VIA, 7);
        assertEq(b.line(R, 1 ether, BUILDER, address(0xDEAD), VIA, 8), 1 ether, "the payer's stake counts");
    }

    // ─────────────────────────────────────────── cooling (R6.31)

    /// Stake taken off stops counting at once and stays assigned for `claims.unbond` epochs; then it is freed.
    function test_stakeTakenOffCoolsThenIsFreed() public {
        b.stake(R, w[0], 4 ether, 4 ether, 1);
        b.check(R, w[0], VIA, 1);
        b.unstake(R, w[0], 3 ether, 2, 2 + UNBOND);
        (uint256 counted,,,) = b.routeOf(R, 2);
        assertEq(counted, 1 ether, "stops counting at once");
        assertEq(b.assigned(w[0]), 4 ether, "still assigned while it cools");
        assertEq(b.cooling(w[0]), 3 ether);
        assertEq(b.stake(R2, w[0], 1, 4 ether, 3), 1, "cooling stake is still held against");
        b.release(R, w[0], 2 + UNBOND - 1);
        assertEq(b.assigned(w[0]), 4 ether + 1, "not before its wait is over");
        b.release(R, w[0], 2 + UNBOND);
        assertEq(b.assigned(w[0]), 1 ether + 1);
        assertEq(b.cooling(w[0]), 0);
        assertEq(b.stake(R2, w[0], 3 ether - 1, 4 ether, 2 + UNBOND), 0, "freed, it stakes again with no top-up");
    }

    /// Assigned stake, cooling included, never exceeds the bond across routes (R6.24).
    /// Stake past what the wallet holds, across routes, cooling included, is what its stakeOn takes in as a top-up
    /// (R6.23): the books say exactly how much.
    function test_stakePastWhatIsHeldIsTheTopUpAcrossRoutes() public {
        assertEq(b.stake(R, w[0], 3 ether, 5 ether, 1), 0);
        assertEq(b.stake(R2, w[0], 2 ether, 5 ether, 1), 0);
        assertEq(b.stake(R2, w[0], 1, 5 ether, 1), 1, "one unit past what it holds");
        b.unstake(R2, w[0], 2 ether, 1, 31);
        assertEq(b.stake(R, w[0], 1, 5 ether + 1, 2), 1, "cooling stake still counts against what it holds");
    }

    // ─────────────────────────────────────────── the forfeits (R6.16, R6.31)

    /// A line paid by its own contributor checks nothing, and an unpriced line checks only the serving contributor
    /// (§73.5 item 2).
    function test_aSelfPaidOrUnpricedLineChecksNobody() public {
        b.stake(R, w[0], 1 ether, BIG, 5);
        b.stake(R, w[1], 1 ether, BIG, 5);
        b.line(R, 0, w[0], w[0], VIA, 5); // w[0] pays its own entry
        b.lineUnpriced(R, 0, w[2], w[1], VIA, 5); // w[1] pays under the listed price
        b.line(R, 1 ether, BUILDER, PAYER, VIA, 6);
        assertEq(b.idleOf(R, 6), 1 ether, "neither counts: the pool holds it");
        b.lineUnpriced(R, 0, w[0], w[1], VIA, 6); // w[0] serves w[1]'s line: w[0]'s check, not w[1]'s
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 7), 1 ether);
        (, bool c0,) = b.stakeOf(R, w[0], 7);
        (, bool c1,) = b.stakeOf(R, w[1], 7);
        assertTrue(c0);
        assertFalse(c1);
    }

    /// Each wallet's first check through each entry is kept, whatever checks come after through it or others: what a
    /// break report reads (`Breaks.reportBreak`, R8.36).
    function test_theFirstCheckThroughEachEntryIsKept() public {
        bytes32 other = keccak256("another entry");
        b.stake(R, w[0], 1 ether, BIG, 3);
        b.check(R, w[0], VIA, 4);
        b.check(R, w[0], other, 6);
        b.check(R, w[0], VIA, 9);
        (uint64 last, uint64 first) = b.seen(R, w[0], VIA);
        assertEq(first, 4, "the first check through the entry");
        assertEq(last, 9, "the latest check on the route");
        (, first) = b.seen(R, w[0], other);
        assertEq(first, 6);
        (, first) = b.seen(R, w[1], VIA);
        assertEq(first, 0, "never checked");
    }
}
