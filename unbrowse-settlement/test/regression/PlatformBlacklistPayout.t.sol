// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlementTest} from "../lean/Settlement.t.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {BlacklistUSDC} from "./BlacklistUSDC.sol";

/// Core M3 patch regression, on the payee that replaced the platform: a route share the fetch can't receive waits in
/// Settlement (`routeHeld`) and is sent on by anyone once it can (`sendHeld`), once.
contract PlatformBlacklistPayoutTest is LeanSettlementTest {
    function _blacklist(address who) internal {
        BlacklistUSDC impl = new BlacklistUSDC(_usdcDecimals());
        vm.etch(address(usdc), address(impl).code);
        BlacklistUSDC(address(usdc)).setBlocked(who);
    }

    function test_m3_blacklistedFetch_holdsThenSendsOnceUnblocked() public {
        _blacklist(address(coinFetch));
        bytes32 k = keccak256(abi.encode(ENTRY_A, payer));
        vm.expectEmit(true, true, true, true, address(s));
        emit LeanSettlement.LegFailed(1, ENTRY_A, payer, usd(6.5 ether));
        _claim(_signed(), 0);
        assertEq(s.routeHeld(k), usd(6.5 ether), "65% held");
        assertEq(s.heldRoute(), usd(6.5 ether));
        assertEq(usdc.balanceOf(address(coinFetch)), 0);

        // While blacklisted, sending it on fails and the share is kept.
        vm.expectRevert(bytes("blacklisted"));
        s.sendHeld(ENTRY_A, payer);
        assertEq(s.routeHeld(k), usd(6.5 ether), "still held after the failed send");

        // Once unblocked, anyone can send it on, it goes only to the fetch, and only once.
        BlacklistUSDC(address(usdc)).setBlocked(address(0));
        uint256 before = usdc.balanceOf(address(s));
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.HeldSent(ENTRY_A, payer, usd(6.5 ether));
        vm.prank(makeAddr("anyone"));
        s.sendHeld(ENTRY_A, payer);
        assertEq(usdc.balanceOf(address(coinFetch)), usd(6.5 ether), "the fetch was paid");
        assertEq(earned(contributor), usd(6.5 ether), "and owes it to the contributor");
        assertEq(s.routeHeld(k), 0);
        assertEq(s.heldRoute(), 0);
        assertEq(before - usdc.balanceOf(address(s)), usd(6.5 ether), "exactly the held amount left the contract");
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.sendHeld(ENTRY_A, payer); // nothing held: no double send
        assertEq(usdc.balanceOf(address(coinFetch)), usd(6.5 ether), "no double pay");
    }

    function test_m3_unblockedFetch_isPaidDirectly_nothingHeld() public {
        _claim(_signed(), 0);
        assertEq(usdc.balanceOf(address(coinFetch)), usd(6.5 ether));
        assertEq(s.heldRoute(), 0);
        assertEq(s.routeHeld(keccak256(abi.encode(ENTRY_A, payer))), 0);
    }
}
