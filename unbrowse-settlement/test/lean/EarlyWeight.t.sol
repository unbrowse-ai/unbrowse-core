// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// The stake books with weights (R6.38, docs/STAKE-ROUTES.md rule 4).
contract WeightHarness {
    using RoutePool for RoutePool.Book;

    uint256 constant M = 120_000;
    uint256 constant H = 693e6;

    RoutePool.Book internal _bk;

    function line(bytes32 r, uint256 p, address c, address payer, bytes32 via, uint256 used, uint64 e)
        external
        returns (uint256 t)
    {
        t = _bk.line(r, p, c, payer, via, used, M, H, e);
        if (payer != c) _bk.check(r, payer, via, M, H, e);
    }

    function check(bytes32 r, address w, bytes32 via, uint64 e) external {
        _bk.check(r, w, via, M, H, e);
    }

    /// Bounty stake: weighed at the route's weight now, checked or not.
    function stakeBounty(bytes32 r, address w, uint256 a, uint64 e) external returns (uint256 wt) {
        (, uint256 paid) = _bk.weightOf(r, w);
        wt = RoutePool.earnedWeight(a, paid, M, H);
        _bk.stake(r, w, a, wt, true, type(uint256).max, e);
    }

    /// Bought stake (`stakeOn`): weighed now once the wallet has checked the route, else at its first check.
    function stakeBought(bytes32 r, address w, uint256 a, uint64 e) external {
        (, uint256 paid) = _bk.weightOf(r, w);
        _bk.stake(r, w, a, RoutePool.earnedWeight(a, paid, M, H), false, type(uint256).max, e);
    }

    function unstake(bytes32 r, address w, uint256 a, uint64 e) external {
        _bk.unstake(r, w, a, e, e + 1);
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

/// R6.38, spec §93, docs/STAKE-ROUTES.md rule 4: the early multiplier (exactly `UnbPool.earlyMult` in
/// formal/UnbPool.lean), fixed at a stake's first check for stake staked before it, when added for stake added after
/// it, and when staked for bounty stake; the pool paying weight within what it pooled; and unstaking keeping a stake's
/// weight per UNB.
contract EarlyWeightTest is Test {
    WeightHarness b;
    bytes32 constant R = keccak256("route");
    bytes32 constant VIA = keccak256("an entry on the route");
    address constant BUILDER = address(0xB01D);
    address constant PAYER = address(0xBA4E);
    address constant BUYER = address(0xB0B);
    uint256 constant B = 10_000;
    uint256 constant M = 120_000;
    uint256 constant H = 693e6;

    function setUp() public {
        b = new WeightHarness();
    }

    function test_stakeOnAnUnpaidRouteWeighsTwelveTimes() public pure {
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

    /// Stake bought before any check weighs its UNB until its first check, which fixes its weight at the route's paid
    /// use then: staking early on a route nobody uses and checking it once it is used buys nothing early.
    function test_boughtStakeIsWeighedAtItsFirstCheck() public {
        b.stakeBought(R, BUYER, 1 ether, 1);
        (uint256 w,) = b.weightOf(R, BUYER);
        assertEq(w, 1 ether, "unweighed until checked");
        b.line(R, 0, BUILDER, address(0xCA11), VIA, H, 2); // a half-life of paid use
        b.check(R, BUYER, VIA, 3);
        (w,) = b.weightOf(R, BUYER);
        assertEq(w, 6.5 ether, "weighed at its check: 1 + 11/2");
    }

    /// Stake added after the wallet has checked the route weighs the route's moment when it is added.
    function test_stakeAddedAfterTheCheckWeighsItsMoment() public {
        b.stakeBought(R, BUYER, 1 ether, 1);
        b.check(R, BUYER, VIA, 1);
        (uint256 w,) = b.weightOf(R, BUYER);
        assertEq(w, 12 ether, "checked before any paid use");
        b.line(R, 0, BUILDER, address(0xCA11), VIA, H, 2);
        b.stakeBought(R, BUYER, 1 ether, 3);
        (uint256 w2,) = b.weightOf(R, BUYER);
        assertEq(w2 - w, 6.5 ether, "added after a half-life of paid use");
    }

    /// Bounty stake weighs the route's moment when it is staked, checked or not: its builder or poster may never pay
    /// for the route. A first check later leaves its weight alone and weighs only the bought stake beside it.
    function test_bountyStakeIsWeighedWhenStaked() public {
        b.stakeBounty(R, BUILDER, 1 ether, 1);
        b.stakeBought(R, BUILDER, 1 ether, 1);
        (uint256 w,) = b.weightOf(R, BUILDER);
        assertEq(w, 13 ether, "12 for the bounty stake, 1 for the bought stake not yet checked");
        b.line(R, 0, PAYER, address(0xCA11), VIA, H, 2);
        b.check(R, BUILDER, VIA, 3);
        (w,) = b.weightOf(R, BUILDER);
        assertEq(w, 12 ether + 6.5 ether, "the bounty stake kept its weight; the bought stake took the check's");
    }

    /// Paid use counts only the lines that say they count.
    function test_paidUseCountsOnlyCountingLines() public {
        b.line(R, 0, PAYER, address(0xCA11), VIA, H, 1);
        (, uint256 paid) = b.weightOf(R, BUILDER);
        assertEq(paid, H);
        b.line(R, 0, PAYER, address(0xCA11), VIA, 0, 1);
        (, paid) = b.weightOf(R, BUILDER);
        assertEq(paid, H, "a line that doesn't count adds nothing");
        assertEq(b.stakeBounty(R, BUILDER, 1 ether, 2), 6.5 ether);
    }

    /// Taking stake off keeps what stays at its weight per UNB; taking all of it off leaves no weight.
    function testFuzz_unstakingKeepsTheWeightPerUnb(uint96 a, uint96 off, bool checked) public {
        uint256 amt = bound(uint256(a), 1, type(uint96).max);
        uint256 x = bound(uint256(off), 0, amt);
        b.stakeBounty(R, BUILDER, amt, 5);
        if (checked) b.check(R, BUILDER, VIA, 5);
        if (x != 0) b.unstake(R, BUILDER, x, 6);
        (uint256 w,) = b.weightOf(R, BUILDER);
        uint256 left = amt - x;
        assertGe(w, left * 12, "never below 12 per UNB that stays");
        assertLe(w, left * 12 + 12, "and only rounding above it");
        if (left == 0) assertEq(w, 0);
    }

    /// Part of unchecked bought stake taken off takes its part of the weight still to be fixed: the rest is weighed
    /// at the check, as if only it had been staked.
    function testFuzz_unstakingBeforeTheCheckLeavesTheRestToBeWeighed(uint96 a, uint96 off) public {
        uint256 amt = bound(uint256(a), 2, type(uint96).max);
        uint256 x = bound(uint256(off), 1, amt - 1);
        b.stakeBought(R, BUYER, amt, 1);
        b.unstake(R, BUYER, x, 1);
        b.check(R, BUYER, VIA, 2);
        (uint256 w,) = b.weightOf(R, BUYER);
        assertApproxEqAbs(w, (amt - x) * 12, 12, "the stake that stayed, weighed at the check");
    }

    /// The pool pays weight pro rata, and never more than it pooled, whatever the mix of bounty and bought stake.
    function testFuzz_weightsNeverPayMoreThanPooled(uint64 a1, uint64 a2, uint64 p1, uint64 p2, uint64 used) public {
        uint256 x1 = bound(uint256(a1), 1, type(uint64).max);
        uint256 x2 = bound(uint256(a2), 1, type(uint64).max);
        b.line(R, 0, PAYER, address(0xCA11), VIA, bound(uint256(used), 0, 10 * H), 1);
        b.stakeBounty(R, BUILDER, x1, 1);
        b.stakeBought(R, BUYER, x2, 1);
        b.check(R, BUILDER, VIA, 1);
        b.check(R, BUYER, VIA, 1);
        uint256 pooled;
        pooled += b.line(R, p1, PAYER, address(0xCA11), VIA, 0, 2);
        pooled += b.line(R, p2, PAYER, address(0xCA11), VIA, 0, 3);
        (,, uint256 e1) = b.stakeOf(R, BUILDER, 4);
        (,, uint256 e2) = b.stakeOf(R, BUYER, 4);
        assertLe(e1 + e2, pooled);
    }
}
