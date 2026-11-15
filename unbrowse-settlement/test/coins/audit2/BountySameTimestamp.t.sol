// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {StackBase} from "../utils/StackBase.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Audit round 2 (stack) Low, its PoC (`poc-stack/BountySameTimestamp.t.sol`) inverted: a line claimed before a
///         bounty is posted, in the same timestamp, used to pass the bounty's "since posting" gate, which compared
///         timestamps alone. Lines and posts are now ordered within a second.
contract BountySameTimestampTest is StackBase {
    bytes32 private constant SITE = keccak256("poc.example");
    bytes32 private constant ENTRY = keccak256("poc-entry");
    address private lister = makeAddr("poc-lister");
    address private poster = makeAddr("poc-poster");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(ENTRY, lister, SITE);
        _launch(lister, ENTRY, 1 ether); // a confirmation buys a coin that trades; it never launches one
        _warpBy(1 hours); // and only past the coin's snipe window
    }

    function test_a_line_before_the_post_in_the_same_timestamp_does_not_confirm_it() public {
        // An earlier bounty keeps onCountingLine open for this site.
        _fundUnb(poster, 2 ether);
        vm.prank(poster);
        uint256 earlier = bounties.post(SITE, 1 ether, 0, uint64(_now() + 3 days));

        // This claimed line is ordered after the first bounty and before the second, in the same timestamp.
        _pay(ENTRY, poster, lister, 1);
        _fundUnb(poster, 1 ether);
        vm.prank(poster);
        uint256 later = bounties.post(SITE, 1 ether, 0, uint64(_now() + 3 days));

        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(later, ENTRY, _now(), type(uint256).max);
        // It is after the first, so it confirms that one.
        vm.prank(poster);
        bounties.confirm(earlier, ENTRY, _now(), type(uint256).max);
        assertTrue(bounties.bountyOf(earlier).confirmed);
        assertFalse(bounties.bountyOf(later).confirmed);
    }
}
