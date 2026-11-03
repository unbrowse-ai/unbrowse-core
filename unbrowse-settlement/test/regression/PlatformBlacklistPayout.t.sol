// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlementTest} from "../lean/Settlement.t.sol";
import {BlacklistUSDC} from "./BlacklistUSDC.sol";

/// Core M3 patch regression (patched contract only: it uses `platformOwed` and `payPlatform`).
contract PlatformBlacklistPayoutTest is LeanSettlementTest {
    function _blacklist(address who) internal {
        BlacklistUSDC impl = new BlacklistUSDC(_usdcDecimals());
        vm.etch(address(usdc), address(impl).code);
        BlacklistUSDC(address(usdc)).setBlocked(who);
    }

    function test_m3_blacklistedPlatform_accruesThenPaysOnceUnblocked() public {
        _blacklist(platform);
        _claim(_signed(), 0);
        assertEq(s.platformOwed(), usd(0.5 ether), "5% held as owed");
        assertEq(usdc.balanceOf(platform), 0);

        // While blacklisted, paying out fails and the debt is kept.
        vm.expectRevert(bytes("blacklisted"));
        s.payPlatform();
        assertEq(s.platformOwed(), usd(0.5 ether), "still owed after the failed payout");

        // Once unblocked, anyone can trigger it, it pays only the platform, and only once.
        BlacklistUSDC(address(usdc)).setBlocked(address(0));
        uint256 before = usdc.balanceOf(address(s));
        vm.prank(makeAddr("anyone"));
        s.payPlatform();
        assertEq(usdc.balanceOf(platform), usd(0.5 ether), "platform paid");
        assertEq(s.platformOwed(), 0);
        assertEq(before - usdc.balanceOf(address(s)), usd(0.5 ether), "exactly the owed amount left the contract");
        s.payPlatform(); // nothing owed: a zero transfer, no double pay
        assertEq(usdc.balanceOf(platform), usd(0.5 ether), "no double pay");
    }

    function test_m3_unblockedPlatform_isPaidDirectly_nothingOwed() public {
        _claim(_signed(), 0);
        assertEq(usdc.balanceOf(platform), usd(0.5 ether));
        assertEq(s.platformOwed(), 0);
    }
}
