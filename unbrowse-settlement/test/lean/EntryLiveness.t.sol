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

    /// A delisting is an event, so a coming back must be: readers of the record held an entry ended for good
    /// otherwise, on every node.
    function test_comingBackFromADelistingIsAnEvent() public {
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _relist(builder, ENTRY_A);
    }
}
