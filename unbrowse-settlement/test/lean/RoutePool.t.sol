// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// The stake books on their own, with the epoch handed in, so a test can drive any order of writes.
contract BookHarness {
    using RoutePool for RoutePool.Book;

    RoutePool.Book internal _bk;
    /// The last epoch a write was made at, for `unfreeze`, which folds the route.
    uint64 internal _now;

    /// A line whose payer is another identity paying at the listed price, claimed with the entry's listing: a check
    /// for both (the payer's through `via`).
    function line(bytes32 r, uint256 p, address c, address payer, bytes32 via, uint64 e) external returns (uint256 t) {
        _now = e;
        t = _bk.line(r, p, c, payer, e);
        if (payer != c) _bk.check(r, payer, via, e);
    }

    /// A line claimed without the entry's listing, or under its listed price: a check only for the serving contributor.
    function lineUnpriced(bytes32 r, uint256 p, address c, address payer, bytes32, uint64 e) external returns (uint256) {
        _now = e;
        return _bk.line(r, p, c, payer, e);
    }

    function check(bytes32 r, address w, bytes32 via, uint64 e) external {
        _now = e;
        _bk.check(r, w, via, e);
    }

    function stake(bytes32 r, address w, uint256 a, uint256 bond, uint64 e) external returns (uint256 over) {
        return _bk.stake(r, w, a, bond, e);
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

    function forfeitWallet(address w) external {
        _bk.forfeitWallet(w);
    }

    function openProof(bytes32 r, bytes32 entry, uint64 fraudAt, uint64 until, uint256 cap, uint64 e)
        external
        returns (uint32)
    {
        return _bk.openProof(r, entry, fraudAt, until, cap, e);
    }

    /// Judges `w` against every proof on `r`, as a reporter's node would for each.
    function register(bytes32 r, address w, uint64 e) external {
        _now = e;
        for (uint32 k = 1; k <= _bk.routes[r].proofs; ++k) {
            _bk.register(r, w, k, e);
        }
    }

    function registerK(bytes32 r, address w, uint32 k, uint64 e) external {
        _now = e;
        _bk.register(r, w, k, e);
    }

    function reach(bytes32 r, address w, uint32 k, uint64 e) external view returns (uint256) {
        return _bk.reach(r, w, k, e);
    }

    function seen(bytes32 r, address w, bytes32 entry) external view returns (uint64, uint64, uint64, uint64) {
        RoutePool.Seen storage c = _bk.checks[r][w][entry];
        return (c.last, c.first, c.prevFirst, c.prevLast);
    }

    function burnUsdc() external view returns (uint256) {
        return _bk.burnUsdc;
    }

    function frozenUsdc(bytes32 r, uint32 k, address w) external view returns (uint256) {
        return _bk.frozen[r][k][w].usdc;
    }

    function decide(bytes32 r, uint32 k, bool spared) external {
        _bk.decide(r, k, spared);
    }

    function unfreeze(bytes32 r, uint32 k, address w) external returns (uint256, uint64) {
        return _bk.unfreeze(r, k, w, _now);
    }

    function frozen(bytes32 r, uint32 k, address w) external view returns (uint256) {
        return _bk.frozen[r][k][w].stake;
    }

    function clearVoid(bytes32 r, address w, uint64 e) external returns (uint256) {
        return _bk.clearVoid(r, w, e);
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

    function cooling(address w) external view returns (uint256) {
        return _bk.cooling[w];
    }

    function lapseOf(bytes32 r, address w) external view returns (uint64) {
        return _bk.stakes[r][w].lapse;
    }
}

/// R6.24 to R6.27 and R6.31 on the books: checkpointing against a model that pays every claim to every counted stake by
/// a loop, checks and lapses, the warm-up, cooling, the pool never paying out more than it took, and the forfeits
/// (`formal/UnbPool.lean`, `formal/UnbVerify.lean`).
contract RoutePoolTest is Test {
    BookHarness b;
    bytes32 constant R = keccak256("route");
    bytes32 constant R2 = keccak256("another route");
    bytes32 constant VIA = keccak256("an entry on the route");
    uint256 constant K = 1e36;
    uint256 constant N = 4;
    uint256 constant BIG = type(uint128).max;
    uint64 constant W = 4; // route_pool.check_every
    uint64 constant UNBOND = 30;

    address[N] w;
    address constant BUILDER = address(0xB1D);
    address constant PAYER = address(0xFA7);

    // The model: per staker, its stake, the part added or warmed in `mWarmEpoch`, the epoch its stake lapses at, and
    // what it is owed exactly (scaled by K).
    uint256[N] mAmt;
    uint256[N] mWarm;
    uint64[N] mWarmEpoch;
    uint64[N] mLapse;
    uint256[N] mOwedK;
    uint256[N] mTouches;
    uint256[N] taken;
    uint256 pooledIn;
    uint256 claims;

    function setUp() public {
        b = new BookHarness();
        for (uint256 i; i < N; ++i) {
            w[i] = address(uint160(0x1000 + i));
        }
    }

    // ─────────────────────────────────────────── the model

    function _counted(uint256 i, uint64 e) internal view returns (uint256) {
        if (mLapse[i] <= e) return 0;
        return mAmt[i] - (mWarmEpoch[i] == e ? mWarm[i] : 0);
    }

    function _mStake(uint256 i, uint256 x, uint64 e) internal {
        if (mWarmEpoch[i] != e) mWarm[i] = 0;
        mAmt[i] += x;
        if (mLapse[i] > e) {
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
        if (mAmt[i] == 0) return;
        if (mLapse[i] > e) {
            if (mLapse[i] != e + W) mTouches[i]++;
            mLapse[i] = e + W;
        } else {
            mWarm[i] = mAmt[i];
            mWarmEpoch[i] = e;
            mLapse[i] = e + W;
            mTouches[i]++;
        }
    }

    function _mPool(uint256 p, uint64 e) internal returns (bool) {
        uint256 total;
        for (uint256 i; i < N; ++i) {
            total += _counted(i, e);
        }
        if (total == 0 || p == 0) return false;
        for (uint256 i; i < N; ++i) {
            mOwedK[i] += _counted(i, e) * p * K / total;
        }
        pooledIn += p;
        claims++;
        return true;
    }

    /// A claim on R paid by `payer` through an entry of `contributor`'s: the pool, then a check for both.
    function _claim(uint256 p, uint256 contributor, uint256 payer, uint64 e) internal {
        bool m = _mPool(p, e);
        uint256 took = b.line(R, p, w[contributor], w[payer], VIA, e);
        assertEq(took, m ? p : 0, "pooled iff stake counts");
        // A line paid by its own contributor checks nothing (§73.5 item 2).
        if (payer != contributor) {
            _mCheck(contributor, e);
            _mCheck(payer, e);
        }
    }

    function _assertMatches(uint64 e) internal view {
        uint256 total;
        uint256 paid;
        for (uint256 i; i < N; ++i) {
            total += _counted(i, e);
            (uint256 staked, bool counts, uint256 earned) = b.stakeOf(R, w[i], e);
            assertEq(staked, mAmt[i], "staked");
            assertEq(counts, _counted(i, e) != 0, "counts");
            uint256 exact = mOwedK[i] / K;
            assertLe(earned + taken[i], exact, "never more than exact");
            // Rounding loses at most a unit per claim and per checkpoint.
            assertGe(earned + taken[i] + claims + mTouches[i] + 1, exact, "within rounding");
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

    /// Stake counts from the close of the epoch of its first check, and through the epoch before `check + 4`; lapsed, it
    /// earns nothing more however late it is next touched.
    function test_aCheckKeepsStakeCountingForFourEpochs() public {
        b.stake(R, w[0], 10 ether, BIG, 100);
        b.line(R, 1 ether, BUILDER, PAYER, VIA, 100); // no check for w[0]: it neither served nor paid
        (,, uint256 acc0,) = b.routeOf(R, 100);
        (uint256 counted,,,) = b.routeOf(R, 101);
        assertEq(counted, 0, "never checked: recorded, earning nothing");
        assertEq(acc0, 0);

        b.line(R, 0, BUILDER, w[0], VIA, 101); // w[0] pays for a passed line on the route: its check
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 101), 0, "warming: it counts from this epoch's close");
        for (uint64 e = 102; e <= 104; ++e) {
            assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, e), 1 ether, "counted through the epoch before 101 + 4");
        }
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 105), 0, "lapsed at 105's start");
        (, bool counts, uint256 earned) = b.stakeOf(R, w[0], 2000);
        assertFalse(counts);
        assertEq(earned, 3 ether, "the three claims while it counted, nothing after");
        (uint64 last,,,) = b.seen(R, w[0], VIA);
        assertEq(last, 105, "the check through the entry, kept per entry (as epoch + 4)");
        assertEq(b.lapseOf(R, w[0]), 105);
    }

    /// A check while stake counts extends it; a check after it lapsed warms it again, counting from that epoch's close.
    function test_aCheckExtendsCountingStakeAndRewarmsLapsedStake() public {
        b.stake(R, w[0], 1 ether, BIG, 10);
        b.line(R, 0, w[0], PAYER, VIA, 10); // its own entry served another's line: a check
        b.line(R, 0, w[0], PAYER, VIA, 13); // within the window: extended to 17
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 16), 1 ether, "still counting at 16");
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 17), 0, "lapsed at 17");
        b.line(R, 0, BUILDER, w[0], VIA, 20); // a check after the lapse warms it
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 20), 0, "warm in the check's epoch");
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 21), 1 ether, "counted from its close");
    }

    /// A route nobody touched for a thousand epochs folds at most four buckets at its next claim: a claim never loops
    /// over the epochs it missed (§73 review). What lapsed earns nothing over the gap, and the claim pays the entry.
    function test_aRouteIdleForAThousandEpochsClaimsInBoundedGas() public {
        uint256 g1000 = _idleClaimGas(R, 1000);
        uint256 gMillion = _idleClaimGas(R2, 1_000_000);
        emit log_named_uint("a claim on a route idle 1,000 epochs, gas", g1000);
        emit log_named_uint("a claim on a route idle 1,000,000 epochs, gas", gMillion);
        assertLt(g1000, 200_000, "four buckets at most");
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
        assertEq(took, 0, "all of it lapsed: the entry is paid the pool's part");
        (uint256 counted,,,) = b.routeOf(r, 54 + gap);
        assertEq(counted, 0);
        for (uint256 i; i < N; ++i) {
            (, bool counts, uint256 earned) = b.stakeOf(r, w[i], 54 + gap);
            assertFalse(counts);
            // The claim at 54 paid the three still counting (the first lapsed at 54); nothing after.
            assertLe(earned, uint256(1 ether) / 3 + 1, "nothing earned over the gap");
        }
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
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 6), 0, "neither counts");
        b.lineUnpriced(R, 0, w[0], w[1], VIA, 6); // w[0] serves w[1]'s line: w[0]'s check, not w[1]'s
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 7), 1 ether);
        (, bool c0,) = b.stakeOf(R, w[0], 7);
        (, bool c1,) = b.stakeOf(R, w[1], 7);
        assertTrue(c0);
        assertFalse(c1);
    }

    bytes32 constant BAD = keccak256("the fraudulent entry");

    /// A proof about entry BAD on R reaches only wallets whose last check on R in the window up to the fraud went
    /// through BAD, and takes their stake at the fraud, cooling included. Fuzzed: no backer loses more than its stake on
    /// R plus what it took off and was still cooling; a backer that never checked through BAD loses nothing; and nothing
    /// on other routes is touched (`UnbVerify.backing_forfeit_bounded`, §73.5 item 1).
    function testFuzz_aBackerLosesOnlyWhatItReviewedThroughTheEntry(uint96 a, uint96 off, uint96 other, uint8 since)
        public
    {
        vm.assume(a > 0 && other > 0);
        off = uint96(bound(off, 0, a));
        uint64 e = 100;
        b.stake(R, w[0], a, BIG, e);
        b.stake(R2, w[0], other, BIG, e);
        b.check(R, w[0], BAD, e); // checked through the fraudulent entry
        b.stake(R, w[1], 7 ether, BIG, e);
        b.check(R, w[1], VIA, e); // checked through another entry
        b.stake(R, w[2], 2 ether, BIG, e); // never checked
        uint64 offAt = e + 1;
        if (off != 0) b.unstake(R, w[0], off, offAt, offAt + UNBOND);
        uint64 fraudAt = offAt + uint64(bound(since, 0, 6));
        uint32 k = b.openProof(R, BAD, fraudAt, fraudAt + 7, BIG, fraudAt);
        b.register(R, w[0], fraudAt);
        b.register(R, w[1], fraudAt);
        b.register(R, w[2], fraudAt);
        bool inWindow = fraudAt < e + W;
        uint256 f0 = b.frozen(R, k, w[0]);
        assertEq(f0, inWindow ? a : 0, "its stake at the fraud, cooling included, when its check was in the window");
        assertEq(b.frozen(R, k, w[1]), 0, "a check through another entry is not reached");
        assertEq(b.frozen(R, k, w[2]), 0, "a backer that never checked loses nothing");
        (uint256 onOther,,) = b.stakeOf(R2, w[0], fraudAt);
        assertEq(onOther, other, "stake on other routes untouched");
        (uint256 kept1,,) = b.stakeOf(R, w[1], fraudAt);
        assertEq(kept1, 7 ether);
        if (f0 != 0) {
            vm.expectRevert(RoutePool.NotDecided.selector);
            b.unfreeze(R, k, w[0]);
            b.decide(R, k, false);
            (uint256 burn,) = b.unfreeze(R, k, w[0]);
            assertEq(burn, f0, "under the cap: all of it");
            assertLe(burn, uint256(a), "never more than its stake plus recent removals");
            assertEq(b.assigned(w[0]), other, "only R's stake and cooling leave its assignment");
        }
    }

    /// The backers' total is capped at the proof's cap, pro rata (§73.5 item 1); a zero cap burns nobody; spared
    /// backers get all of it back.
    function test_theCapIsSharedProRataAndSparingReleases() public {
        b.stake(R, w[0], 30 ether, BIG, 1);
        b.stake(R, w[1], 10 ether, BIG, 1);
        b.stake(R, w[2], 5 ether, BIG, 1);
        b.check(R, w[0], BAD, 1);
        b.check(R, w[1], BAD, 1);
        b.check(R, w[2], BAD, 1);
        uint32 k1 = b.openProof(R, BAD, 2, 9, 20 ether, 2);
        b.register(R, w[0], 3);
        b.line(R, 0, w[1], PAYER, VIA, 3); // serving another's line judges nothing
        assertEq(b.frozen(R, k1, w[1]), 0);
        b.take(R, w[1], 3); // a write of its own is judged against the route's latest proof first
        b.register(R, w[2], 9); // too late: the vote is over
        assertEq(b.frozen(R, k1, w[1]), 10 ether);
        assertEq(b.frozen(R, k1, w[2]), 0);
        b.decide(R, k1, false);
        (uint256 b0,) = b.unfreeze(R, k1, w[0]);
        (uint256 b1,) = b.unfreeze(R, k1, w[1]);
        assertEq(b0, 15 ether, "30 of 40 frozen, of a 20 cap");
        assertEq(b1, 5 ether);
        assertLe(b0 + b1, 20 ether);

        // A fraudster with nothing filled: a cap of zero.
        b.stake(R2, w[3], 4 ether, BIG, 20);
        b.check(R2, w[3], BAD, 20);
        uint32 k2 = b.openProof(R2, BAD, 21, 28, 0, 21);
        b.register(R2, w[3], 21);
        b.decide(R2, k2, false);
        (uint256 b3,) = b.unfreeze(R2, k2, w[3]);
        assertEq(b3, 0, "a zero-bond fraudster burns nobody");
        assertEq(b.assigned(w[3]), 0, "and the stake is free again");

        // Spared: released whole.
        b.stake(R2, w[3], 4 ether, BIG, 40);
        b.check(R2, w[3], BAD, 40);
        uint32 k3 = b.openProof(R2, BAD, 41, 48, BIG, 41);
        b.register(R2, w[3], 41);
        b.decide(R2, k3, true);
        (b3,) = b.unfreeze(R2, k3, w[3]);
        assertEq(b3, 0);
    }

    /// A frozen backer's stake leaves the route's count at once, and the view shows what registering it would freeze.
    function test_aFrozenBackerLeavesTheRoutesCount() public {
        b.stake(R, w[0], 3 ether, BIG, 1);
        b.check(R, w[0], BAD, 1);
        b.stake(R, w[1], 1 ether, BIG, 1);
        b.check(R, w[1], VIA, 1);
        uint32 k = b.openProof(R, BAD, 2, 9, BIG, 2);
        assertEq(b.reach(R, w[0], k, 2), 3 ether, "pending");
        assertEq(b.reach(R, w[1], k, 2), 0);
        b.register(R, w[0], 2);
        assertEq(b.reach(R, w[0], k, 2), 0, "judged once");
        (uint256 s0, bool c0,) = b.stakeOf(R, w[0], 2);
        assertEq(s0, 0);
        assertFalse(c0);
        (uint256 counted,,,) = b.routeOf(R, 2);
        assertEq(counted, 1 ether);
        assertEq(b.line(R, 1 ether, BUILDER, PAYER, VIA, 2), 1 ether, "the pool goes to the stake still counting");
    }

    /// A void record refuses the wallet's writes until it is cleared; clearing a live one is refused.
    function test_aVoidRecordMustBeClearedFirst() public {
        b.stake(R, w[0], 1 ether, BIG, 1);
        vm.expectRevert(RoutePool.NotForfeited.selector);
        b.clearVoid(R, w[0], 1);
        b.forfeitWallet(w[0]);
        vm.expectRevert(RoutePool.Forfeited.selector);
        b.stake(R, w[0], 1, BIG, 2);
        vm.expectRevert(RoutePool.Forfeited.selector);
        b.take(R, w[0], 2);
        b.clearVoid(R, w[0], 2);
        b.stake(R, w[0], 1, BIG, 2);
    }

    /// The fraudster's own records are void on every route at once; each leaves its route's books when cleared, and what
    /// it earned there is burned. Its bond went whole, so nothing more is forfeited from it.
    function testFuzz_theFraudstersRouteStakesAreVoid(uint96 a, uint96 c, uint96 p) public {
        vm.assume(a > 0 && c > 0 && p > 0);
        b.stake(R, w[0], a, BIG, 1);
        b.stake(R, w[1], c, BIG, 1);
        b.line(R, 0, w[0], w[1], VIA, 1);
        b.line(R, p, BUILDER, PAYER, VIA, 2);
        b.forfeitWallet(w[0]);
        assertEq(b.assigned(w[0]), 0);
        (uint256 s0,,) = b.stakeOf(R, w[0], 2);
        assertEq(s0, 0);
        uint256 burned = b.clearVoid(R, w[0], 2);
        assertLe(burned, p);
        (uint256 counted,,,) = b.routeOf(R, 2);
        assertEq(counted, c, "only the other staker counts");
    }

    // ─────────────────────────────────────────── per-entry check records (R6.31) and held earnings (R6.34)

    /// The evasion case: a backer checks BAD, BAD's contributor commits fraud, and the backer's later checks go through
    /// another entry. The proof still reaches it: its check through BAD was in the window up to the fraud.
    function test_aBackerThatChecksAnotherEntryAfterTheFraudIsStillReached() public {
        b.stake(R, w[0], 5 ether, BIG, 10);
        b.check(R, w[0], BAD, 10); // its check through the entry that will equivocate
        b.check(R, w[0], VIA, 11); // and then only through another
        b.check(R, w[0], VIA, 12);
        uint64 fraudAt = 12;
        b.check(R, w[0], VIA, 13); // after the fraud, before the proof
        uint32 k = b.openProof(R, BAD, fraudAt, 20, BIG, 14);
        b.check(R, w[0], VIA, 14);
        assertEq(b.frozen(R, k, w[0]), 0, "a check through another entry judges nothing of BAD's proof");
        assertEq(b.reach(R, w[0], k, 14), 5 ether, "but the proof reaches it");
        b.registerK(R, w[0], k, 14);
        assertEq(b.frozen(R, k, w[0]), 5 ether, "frozen: the check through BAD fell in the window before the fraud");
    }

    /// A check through BAD older than the window up to the fraud is not reached, whatever came after.
    function test_aCheckThroughTheEntryBeforeTheWindowIsNotReached() public {
        b.stake(R, w[0], 5 ether, BIG, 10);
        b.check(R, w[0], BAD, 10);
        b.check(R, w[0], VIA, 13);
        uint32 k = b.openProof(R, BAD, 14, 21, BIG, 15); // checks in 11..14 are in the window; 10 is not
        b.registerK(R, w[0], k, 15);
        assertEq(b.frozen(R, k, w[0]), 0);
    }

    /// Checking BAD again after the fraud doesn't wash out the check before it: the run of checks through BAD that the
    /// last one ends began by the fraud, or the run before ended in the window. A check through BAD after the proof
    /// opened is judged by it first.
    function test_rechecksThroughTheEntryAfterTheFraudKeepTheCheckBefore() public {
        uint64 F = 20;
        // Rechecked every epoch after the fraud: one run.
        b.stake(R, w[0], 1 ether, BIG, 18);
        b.check(R, w[0], BAD, 19);
        for (uint64 e = 20; e <= 27; ++e) b.check(R, w[0], BAD, e);
        // Rechecked after the fraud, then again after a gap longer than the window: the run before holds the check.
        b.stake(R, w[1], 2 ether, BIG, 18);
        b.check(R, w[1], BAD, 18);
        b.check(R, w[1], BAD, 21);
        b.check(R, w[1], BAD, 27);
        b.check(R, w[1], VIA, 26);
        uint32 k = b.openProof(R, BAD, F, 40, BIG, 28);
        b.registerK(R, w[0], k, 28);
        b.registerK(R, w[1], k, 28);
        assertEq(b.frozen(R, k, w[0]), 1 ether);
        assertEq(b.frozen(R, k, w[1]), 2 ether);
        // A check through BAD while the proof's vote runs is judged before it is recorded.
        b.stake(R, w[2], 3 ether, BIG, 18);
        b.check(R, w[2], BAD, 19);
        b.check(R, w[2], BAD, 29);
        assertEq(b.frozen(R, k, w[2]), 3 ether);
    }

    /// Fuzzed against a model that keeps every check: a proof never reaches a wallet none of whose checks through the
    /// entry fell in the window up to the fraud; and it reaches every wallet that had one, while its checks through the
    /// entry after that one broke off for more than the window at most once (`_reached`'s two runs).
    function testFuzz_perEntryRecordsMatchTheModel(uint256 seed) public {
        uint64[] memory at = new uint64[](6);
        uint256 n = bound(seed, 1, 6);
        uint64 e = 1;
        for (uint256 i; i < n; ++i) {
            e += uint64(bound(uint256(keccak256(abi.encode(seed, i))), 0, 9));
            at[i] = e;
        }
        uint64 F = uint64(bound(uint256(keccak256(abi.encode(seed, "F"))), 1, e + 3));
        b.stake(R, w[0], 1 ether, BIG, 1);
        bool hit;
        uint256 lastIn;
        for (uint256 i; i < n; ++i) {
            if (at[i] <= F && at[i] + W > F) (hit, lastIn) = (true, i);
            b.check(R, w[0], BAD, at[i]);
            if (i % 2 == 1) b.check(R, w[0], VIA, at[i]); // other entries in between change nothing
        }
        uint64 now_ = e > F ? e : F;
        uint32 k = b.openProof(R, BAD, F, now_ + 7, BIG, now_);
        b.registerK(R, w[0], k, now_);
        bool reached = b.frozen(R, k, w[0]) != 0;
        if (!hit) assertFalse(reached, "never past the window");
        uint256 breaks;
        for (uint256 i = lastIn + 1; hit && i < n; ++i) {
            if (at[i] - at[i - 1] > W) ++breaks;
        }
        if (hit && breaks <= 1) assertTrue(reached, "every check in the window, with at most one break after it");
    }

    /// What a frozen backer had earned on the route is held with its stake (§73.5 item 6): paid back when the vote
    /// spares it, burned when the burn stands.
    function test_aFrozenBackersEarningsAreHeldThenPaidOrBurned() public {
        // w[0] and w[1] both back BAD and earn from the route's pool.
        for (uint256 i; i < 2; ++i) {
            b.stake(R, w[i], 1 ether, BIG, 1);
            b.check(R, w[i], BAD, 1);
        }
        assertEq(b.line(R, 2 ether, BUILDER, PAYER, VIA, 2), 2 ether);
        (,, uint256 e0) = b.stakeOf(R, w[0], 2);
        (,, uint256 e1) = b.stakeOf(R, w[1], 2);
        assertApproxEqAbs(e0, 1 ether, 1);
        uint32 k = b.openProof(R, BAD, 2, 9, BIG, 3);
        b.registerK(R, w[0], k, 3);
        b.registerK(R, w[1], k, 3);
        assertEq(b.frozenUsdc(R, k, w[0]), e0, "held, not burned");
        assertEq(b.burnUsdc(), 0);
        (,, uint256 owedNow) = b.stakeOf(R, w[0], 3);
        assertEq(owedNow, 0, "and not takeable while the vote runs");
        // Spared: the earnings come back to the record, to take as any earnings are.
        b.decide(R, k, true);
        b.unfreeze(R, k, w[0]);
        assertEq(b.take(R, w[0], 9), e0, "the spared backer is paid what it had earned");
        // Another proof whose burn stands: the held earnings are burned.
        bytes32 bad2 = keccak256("another fraudulent entry");
        b.stake(R2, w[1], 1 ether, BIG, 10);
        b.check(R2, w[1], bad2, 10);
        b.line(R2, 1 ether, BUILDER, PAYER, VIA, 11);
        (,, uint256 e2) = b.stakeOf(R2, w[1], 11);
        uint32 k2 = b.openProof(R2, bad2, 11, 18, BIG, 12);
        b.registerK(R2, w[1], k2, 12);
        b.decide(R2, k2, false);
        b.unfreeze(R2, k2, w[1]);
        assertEq(b.burnUsdc(), e2, "the burn stands: its held earnings burn with its stake");
        b.decide(R, k, true); // the first proof: w[1] spared too
        b.unfreeze(R, k, w[1]);
        assertEq(b.take(R, w[1], 12), e1);
    }
}
