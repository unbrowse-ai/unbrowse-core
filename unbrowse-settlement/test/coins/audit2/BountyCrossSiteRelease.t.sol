// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {console2} from "forge-std/console2.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinBounties} from "../../../src/coins/ICoins.sol";
import {StackBase} from "../utils/StackBase.sol";

/// @notice Audit round 2 H-1 (`poc-skills/BountyCrossSiteRelease.t.sol`, inverted): `releaseByUse` read an entry's use
///         keyed by entry alone, counting its lines on whatever site it had when they were claimed, while the bounty's
///         denominator `useUsdc` counts only its own site's lines; an entry of another site (or one that moved in) took a
///         share of the reserve the site's own entries are owed, and the last of those then underflowed for ever. Use is
///         now kept per (site, entry), and a bounty reads its own site's.
contract BountyCrossSiteReleaseTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant OTHER_SITE = keccak256("other.example");
    bytes32 private constant E = keccak256("entry on site");
    bytes32 private constant X = keccak256("entry on other site");
    uint256 private constant AMOUNT = 10_000 ether;
    uint64 private constant TERM = 3 days;
    uint256 private constant LINES = 20_000; // 20,000 lines of 0.01 USDC = 200 USDC

    address private lister = makeAddr("lister"); // honest contributor of E on SITE
    address private carol = makeAddr("carol"); // unrelated contributor of X on OTHER_SITE
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice"); // honest user of E
    address private bob = makeAddr("bob"); // honest user of X

    address private coinE;
    uint256 private id;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _list(X, carol, OTHER_SITE);
        coinE = _launch(lister, E, 1_000_000 ether);
        _launch(carol, X, 1_000_000 ether);
        _warpBy(1 hours); // past the snipe window

        // The poster's bounty for SITE, at market.
        _fundUnb(poster, AMOUNT + 1);
        vm.startPrank(poster);
        id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + TERM));
        // One wei for OTHER_SITE keeps that site's lines counted over the same window (any open bounty there does).
        bounties.post(OTHER_SITE, 1, 0, uint64(_now() + TERM));
        vm.stopPrank();

        _warpBy(1);
        _pay(E, alice, lister, LINES); // SITE's use: 200 USDC on E from alice
        _pay(E, poster, lister, 1); // and the poster's own counted call on the lister's entry (F9's case)
        _pay(X, bob, carol, LINES + 1); // OTHER_SITE's use: the same 200.01 USDC on X
        _warpBy(TERM);
    }

    /// Baseline: the bounty settles, E's release buys E's coin, half staked for the lister.
    function test_honest_release_pays_the_lister() public {
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        console2.log("useUsdc (SITE only)", b.useUsdc);
        console2.log("reserved UNB", b.reserved);
        uint256 before = _staked(coinE, lister);
        uint256 coins = bounties.releaseByUse(id, E);
        console2.log("coins bought for E", coins);
        console2.log("lister's staked grant", _staked(coinE, lister) - before);
        console2.log("poster refundable", bounties.refundableOf(id));
        assertEq(bounties.bountyOf(id).amount, 0);
        assertGt(_staked(coinE, lister) - before, 0);
        assertEq(bounties.refundableOf(id), AMOUNT - b.reserved);
    }

    /// @notice Audit round 2 H-1, its PoC inverted: right after the deadline, anyone (here the poster) settles and asks to
    ///         release the OTHER site's entry X against SITE's bounty. X's 200.01 USDC was counted for OTHER_SITE, so it
    ///         has no use to release here: refused, the reserve stays whole, and E's release (and the lister's grant) runs.
    function test_a_release_never_draws_use_counted_for_another_site() public {
        vm.startPrank(poster);
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertGt(b.reserved, 0);
        assertGe(bounties.lastCounted(E, poster), b.postedAt, "the poster used the lister's entry");
        assertEq(bounties.useOf(id, X), 0, "X's use was counted for another site");
        assertEq(bounties.useOf(id, E), b.useUsdc, "E's is all of SITE's");

        vm.expectRevert(CoinBounties.NoUse.selector);
        bounties.releaseByUse(id, X);
        assertEq(bounties.bountyOf(id).amount, b.reserved, "the reserve is whole");
        assertEq(bounties.refundableOf(id), AMOUNT - b.reserved, "the poster has only what nobody's use reserved");
        assertEq(bounties.refund(id), AMOUNT - b.reserved);
        vm.stopPrank();

        // The honest entry's release runs and stakes the lister's grant.
        uint256 before = _staked(coinE, lister);
        assertGt(bounties.releaseByUse(id, E), 0);
        assertGt(_staked(coinE, lister), before, "the lister got its grant");
        assertTrue(bounties.releasedFor(id, E));
        assertEq(bounties.bountyOf(id).amount, 0, "E's share is the whole reserve");
    }

    /// @notice Audit round 2 H-1's variant inverted: an entry whose site changes after its lines (Settlement's
    ///         `creditEntry` rewrites `domainHash` when an earlier listing re-credits it) brings none of its OTHER_SITE use
    ///         into SITE's bounty, and E keeps the whole reserve.
    function test_an_entry_that_moved_in_releases_nothing_it_earned_elsewhere() public {
        bounties.settle(id);
        settlement.setSite(X, SITE); // X is re-credited to a listing that names SITE
        assertEq(bounties.useOf(id, X), 0);
        vm.expectRevert(CoinBounties.NoUse.selector);
        bounties.releaseByUse(id, X);
        uint256 before = _staked(coinE, lister);
        assertGt(bounties.releaseByUse(id, E), 0);
        assertGt(_staked(coinE, lister), before);
        assertEq(bounties.bountyOf(id).amount, 0);
    }

    /// @notice An entry that moves out after its lines keeps its use on the site it earned it on: its share is the
    ///         poster's (it is no longer the site's entry), and the other entries' shares are untouched.
    function test_an_entry_that_moved_out_takes_only_its_own_share() public {
        bounties.settle(id);
        settlement.setSite(E, OTHER_SITE);
        uint256 reserved = bounties.bountyOf(id).reserved;
        uint256 refundable = bounties.refundableOf(id);
        assertEq(bounties.releaseByUse(id, E), 0);
        assertEq(bounties.refundableOf(id), refundable + reserved, "E's share, the whole reserve, is the poster's");
        assertEq(bounties.bountyOf(id).amount, 0);
    }
}
