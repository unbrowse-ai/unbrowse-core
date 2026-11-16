// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {console2} from "forge-std/console2.sol";
import {StackBase} from "../utils/StackBase.sol";
import {CoinState, ICoinBounties} from "../../../src/coins/ICoins.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Audit round 2 (skills), the parent's own checks on the bounty contract (L-1), as regression tests. (Its L-2,
///         a release cut short by the curve selling out, no longer applies: the curve never sells out.)
contract ParentChecksTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private opener = makeAddr("opener");
    address private mallory = makeAddr("mallory");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_modelScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        coin = _launch(lister, E, 300);
        // Anyone keeps the site counting with a 1-unit bounty.
        _fundUnb(opener, 1);
        vm.prank(opener);
        bounties.post(SITE, 1, 0, uint64(_now() + 30 days));
        _warpBy(1 hours);
    }

    /// @notice Audit round 2 L-1 (skills), its PoC inverted: `coin.bounty-confirm` needs the poster's own counting line
    ///         claimed *since posting*. A line Settlement claims earlier in the second the bounty is posted in is before
    ///         the post, and does not confirm it; one claimed after the post, in the same second, does.
    function test_a_line_claimed_before_the_post_in_the_same_second_does_not_confirm() public {
        _pay(E, poster, lister, 1);
        assertEq(bounties.lastCounted(E, poster), _now());
        _fundUnb(poster, 1000);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        assertEq(bounties.bountyOf(id).postedAt, _now());
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);

        _pay(E, poster, lister, 1); // after the post, in the same second
        vm.prank(poster);
        bounties.confirm(id, E, _now(), type(uint256).max);
        assertTrue(bounties.bountyOf(id).confirmed);
    }

    /// @notice Audit round 2 L-1's use side: of the lines in the posting second, those claimed after the post count for
    ///         its release by use, and those claimed before it do not; a second post in the same second sits after both.
    function test_the_posting_seconds_lines_count_for_use_by_their_order() public {
        _fundUnb(poster, 2000);
        _pay(E, alice, lister, 3); // before the post
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        _pay(E, alice, lister, 5); // after it, same second
        vm.prank(poster);
        uint256 later = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        _pay(E, alice, lister, 7); // after both
        uint256 line = scale.linePrice;
        assertEq(bounties.useOf(id, E), 12 * line, "the lines after the first post");
        assertEq(bounties.useOf(later, E), 7 * line, "the lines after the second");
        _warpBy(1 days + 1);
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).useUsdc, 12 * line);
    }
}
