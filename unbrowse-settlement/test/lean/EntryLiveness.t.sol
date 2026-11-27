// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";

/// What the chain says of an entry's life: every way back into the live set is an event a reader can follow, and `live`
/// never says an entry can be paid when no claim on it can.
contract EntryLivenessTest is LeanClaims {
    address internal builder;
    bytes32 internal ENTRY_A;

    function setUp() public {
        _setUpLean(18, 1_000_000 ether, 1_000_000 ether);
        builder = _wallet("builder");
        ENTRY_A = _list(builder, "entry-a", "shop.example", 1 ether);
    }

    function _relist(address who, bytes32 id) internal {
        vm.expectEmit(true, true, false, false, address(s));
        emit LeanSettlement.EntryRelisted(id, who);
        vm.prank(who);
        s.relistEntry(id);
    }

    /// A delisting is an event, so a coming back must be: readers of the record held an entry ended for good otherwise,
    /// on every node.
    function test_comingBackFromADelistingIsAnEvent() public {
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _relist(builder, ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertTrue(live);
    }

    /// An entry no line can pay never reads live. With no takedowns left, the one such entry is one no listing has
    /// credited: it has no contributor, reads not live, and a claim on it reverts.
    function test_anEntryNoLineCanPayNeverReadsLive() public {
        bytes32 none = keccak256("unbrowse/content/never-listed");
        (address c,,, bool live) = s.entry(none);
        assertEq(c, address(0));
        assertFalse(live, "nothing credited it");
        address payer = makeAddr("payer");
        _deposit(payer, 10 ether);
        _authorize(payer, agent, 10 ether);
        Batch memory b = _batch(payer, agentPk, _one(_line(0, none, 1 ether, true, address(0))));
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        _claim(b);
    }
}
