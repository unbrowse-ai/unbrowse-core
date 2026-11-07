// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";

/// What the chain says of an entry's life: every way back into the live set is an event a reader can follow, and `live`
/// never says an entry can be paid when no claim on it can.
contract EntryLivenessTest is BountiesBase {
    function _relist(address who, bytes32 id) internal {
        vm.expectEmit(true, true, false, false, address(s));
        emit LeanSettlement.EntryRelisted(id, who);
        vm.prank(who);
        s.relistEntry(id);
    }

    /// A delisting and a leaving are events, so a coming back must be: readers of the record held an entry ended for
    /// good otherwise, on every node.
    function test_comingBackFromADelistingIsAnEvent() public {
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _relist(builder, ENTRY_A);
    }

    function test_comingBackFromLeavingIsAnEvent() public {
        vm.prank(builder);
        s.leave();
        _relist(builder, ENTRY_A);
    }

    /// A leak proof takes the leaker's entries on the route down for good (R6.36), relisted or not. A claim on one
    /// reverts, so `live` must not tell a client to pay for it.
    function test_anEntryNoLineCanPayNeverReadsLive() public {
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertFalse(live, "takenDown holds whatever the listing says");
        Paid memory x = _sign(stranger, STRANGER_AGENT, ENTRY_A, _price(), true, 0);
        vm.expectRevert(RouteStakes.TakenDown.selector);
        _claim(x);
    }

    /// The takedown is the leaker's on that route: its other routes and other wallets' entries are untouched.
    function test_aTakedownReadsOnlyOnItsWalletAndRoute() public {
        bytes32 other = _id("other-route");
        _list(builder, other, DOMAIN);
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        vm.prank(builder);
        s.relistEntry(other);
        (,,, bool live) = s.entry(other);
        assertTrue(live, "its entry on another route lists again");
        (,,, live) = s.entry(ENTRY_B);
        assertTrue(live, "another wallet's entry is untouched");
    }
}
