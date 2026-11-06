// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// The stake books with weights (R6.38): earned stake staked with `earnedWeight`, top-ups with their UNB.
contract WeightHarness {
    using RoutePool for RoutePool.Book;

    RoutePool.Book internal _bk;

    function line(bytes32 r, uint256 p, address c, address payer, bytes32 via, uint256 used, uint64 e)
        external
        returns (uint256 t)
    {
        t = _bk.line(r, p, c, payer, via, used, e);
        if (payer != c) _bk.check(r, payer, via, e);
    }

    function check(bytes32 r, address w, bytes32 via, uint64 e) external {
        _bk.check(r, w, via, e);
    }

    /// Earned stake: the withheld part of a claim, or the builder's part of a bounty (R6.8 (a), (b)).
    function stakeEarned(bytes32 r, address w, uint256 a, uint256 M, uint256 H, uint64 e) external returns (uint256 wt) {
        (, uint256 paid) = _bk.weightOf(r, w);
        wt = RoutePool.earnedWeight(a, paid, M, H);
        _bk.stake(r, w, a, wt, type(uint256).max, e);
    }

    /// A top-up (R6.23): the old six-argument `stake`, which weighs the stake's UNB.
    function stakeTopUp(bytes32 r, address w, uint256 a, uint64 e) external {
        _bk.stake(r, w, a, type(uint256).max, e);
    }

    function unstake(bytes32 r, address w, uint256 a, uint64 e) external {
        _bk.unstake(r, w, a, e, e + 30);
    }

    function forfeitWallet(address w) external {
        _bk.forfeitWallet(w);
    }

    function clearVoid(bytes32 r, address w, uint64 e) external returns (uint256) {
        return _bk.clearVoid(r, w, e);
    }

    function stakeOf(bytes32 r, address w, uint64 e) external view returns (uint256, bool, uint256) {
        return _bk.stakeOf(r, w, e);
    }

    function weightOf(bytes32 r, address w) external view returns (uint256, uint256) {
        return _bk.weightOf(r, w);
    }

    function routeOf(bytes32 r, uint64 e) external view returns (uint256, uint256, uint256, uint256) {
        return _bk.routeOf(r, e);
    }
}

/// R6.38, spec §93: the early multiplier (exactly `UnbPool.earlyMult` in formal/UnbPool.lean), earned stake weighing
/// more than a top-up made at the same time, the pool paying weight within what it pooled, unstaking keeping a stake's
/// weight per UNB, and a forfeit taking the weight with the stake.
contract EarlyWeightTest is Test {
    WeightHarness b;
    bytes32 constant R = keccak256("route");
    bytes32 constant VIA = keccak256("an entry on the route");
    address constant BUILDER = address(0xB01D);
    address constant PAYER = address(0xBA4E);
    address constant SNIPER = address(0x5419);
    uint256 constant B = 10_000;
    uint256 constant M = 120_000;
    uint256 constant H = 693e6;

    function setUp() public {
        b = new WeightHarness();
    }

    function test_earnedStakeOnAnUnpaidRouteWeighsTwelveTimes() public pure {
        assertEq(RoutePool.earlyMult(0, M, H), M);
        assertEq(RoutePool.earnedWeight(1 ether, 0, M, H), 12 ether);
    }

    function test_oneHalfLifeOfPaidUseHalvesTheExtra() public pure {
        assertEq(RoutePool.earlyMult(H, M, H), 65_000, "1 + 11/2");
        assertEq(RoutePool.earlyMult(H / 2, M, H), 92_500, "halfway through the first half-life: 1 + 11 x 3/4");
        assertEq(RoutePool.earlyMult(2 * H, M, H), 37_500, "1 + 11/4");
    }

    function test_theExtraIsGoneAfterSixtyFourHalfLives() public pure {
        assertEq(RoutePool.earlyMult(64 * H, M, H), B);
        assertEq(RoutePool.earlyMult(type(uint128).max, M, H), B);
    }

    function test_aFlatMultiplierOrNoHalfLifeIsProRata() public pure {
        assertEq(RoutePool.earnedWeight(7 ether, 0, B, H), 7 ether, "M = B: weight is stake (R6.26 as it was)");
        assertEq(RoutePool.earnedWeight(7 ether, 0, M, 0), 7 ether, "H = 0: no early weight");
    }

    function testFuzz_theMultiplierStaysWithinBounds(uint128 U) public pure {
        uint256 m = RoutePool.earlyMult(U, M, H);
        assertGe(m, B);
        assertLe(m, M);
    }

    function testFuzz_morePaidUseNeverWeighsMore(uint128 u1, uint128 u2) public pure {
        (uint256 lo, uint256 hi) = u1 <= u2 ? (uint256(u1), uint256(u2)) : (uint256(u2), uint256(u1));
        assertLe(RoutePool.earlyMult(hi, M, H), RoutePool.earlyMult(lo, M, H));
    }

    /// The builder's earned stake and a sniper's top-up, staked the same epoch on an unpaid route: the builder's weighs
    /// twelve times as much, so it takes 12/13 of the pool.
    function test_earnedStakeOutweighsATopUpStakedBesideIt() public {
        b.stakeEarned(R, BUILDER, 1 ether, M, H, 10);
        b.stakeTopUp(R, SNIPER, 1 ether, 10);
        (uint256 wb,) = b.weightOf(R, BUILDER);
        (uint256 ws,) = b.weightOf(R, SNIPER);
        assertEq(wb, 12 ether);
        assertEq(ws, 1 ether, "a top-up weighs its UNB");
        b.check(R, BUILDER, VIA, 10);
        b.check(R, SNIPER, VIA, 10);
        b.line(R, 13 ether, PAYER, address(0xCA11), VIA, 0, 11);
        (,, uint256 eb) = b.stakeOf(R, BUILDER, 12);
        (,, uint256 es) = b.stakeOf(R, SNIPER, 12);
        assertApproxEqAbs(eb, 12 ether, 1);
        assertApproxEqAbs(es, 1 ether, 1);
    }

    /// Paid use counts only the lines that say they count, and earned stake staked later weighs less.
    function test_paidUseFadesTheWeightOfLaterEarnedStake() public {
        b.line(R, 0, PAYER, address(0xCA11), VIA, H, 1);
        (, uint256 paid) = b.weightOf(R, BUILDER);
        assertEq(paid, H);
        b.line(R, 0, PAYER, address(0xCA11), VIA, 0, 1);
        (, paid) = b.weightOf(R, BUILDER);
        assertEq(paid, H, "a line that doesn't count adds nothing");
        assertEq(b.stakeEarned(R, BUILDER, 1 ether, M, H, 2), 6.5 ether);
    }

    /// Taking stake off keeps what stays at its weight per UNB; taking all of it off leaves no weight.
    function testFuzz_unstakingKeepsTheWeightPerUnb(uint96 a, uint96 off) public {
        uint256 amt = bound(uint256(a), 1, type(uint96).max);
        uint256 x = bound(uint256(off), 0, amt);
        b.stakeEarned(R, BUILDER, amt, M, H, 5);
        if (x != 0) b.unstake(R, BUILDER, x, 6);
        (uint256 w,) = b.weightOf(R, BUILDER);
        uint256 left = amt - x;
        assertGe(w, left * 12, "never below 12 per UNB that stays");
        assertLe(w, left * 12 + 12, "and only rounding above it");
        if (left == 0) assertEq(w, 0);
    }

    /// The pool pays weight pro rata, and never more than it pooled, whatever the mix of earned and topped-up stake.
    function testFuzz_weightsNeverPayMoreThanPooled(uint64 a1, uint64 a2, uint64 p1, uint64 p2, uint64 used) public {
        uint256 x1 = bound(uint256(a1), 1, type(uint64).max);
        uint256 x2 = bound(uint256(a2), 1, type(uint64).max);
        b.line(R, 0, PAYER, address(0xCA11), VIA, bound(uint256(used), 0, 10 * H), 1);
        b.stakeEarned(R, BUILDER, x1, M, H, 1);
        b.stakeTopUp(R, SNIPER, x2, 1);
        b.check(R, BUILDER, VIA, 1);
        b.check(R, SNIPER, VIA, 1);
        uint256 pooled;
        pooled += b.line(R, p1, PAYER, address(0xCA11), VIA, 0, 2);
        pooled += b.line(R, p2, PAYER, address(0xCA11), VIA, 0, 3);
        (,, uint256 e1) = b.stakeOf(R, BUILDER, 4);
        (,, uint256 e2) = b.stakeOf(R, SNIPER, 4);
        assertLe(e1 + e2, pooled);
    }

    /// A fraud proof voids the wallet's records; clearing one takes its weight out of the route with its stake.
    function test_aForfeitTakesTheWeightWithTheStake() public {
        b.stakeEarned(R, BUILDER, 1 ether, M, H, 1);
        b.check(R, BUILDER, VIA, 1);
        (uint256 total0,,,) = b.routeOf(R, 2);
        assertEq(total0, 12 ether, "the route counts weight");
        b.forfeitWallet(BUILDER);
        b.clearVoid(R, BUILDER, 3);
        (uint256 w,) = b.weightOf(R, BUILDER);
        (uint256 total,,,) = b.routeOf(R, 3);
        assertEq(w, 0);
        assertEq(total, 0);
    }
}
