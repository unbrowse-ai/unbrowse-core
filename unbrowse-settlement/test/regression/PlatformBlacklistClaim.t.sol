// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlementTest} from "../lean/Settlement.t.sol";
import {BlacklistUSDC} from "./BlacklistUSDC.sol";

/// Core M3: a USDC blacklist on the immutable `platform` must not stop claims. Runs on both the unpatched and the
/// patched contract (it calls no new function): unpatched it fails, because the claim reverts.
contract PlatformBlacklistClaimTest is LeanSettlementTest {
    function _blacklist(address who) internal {
        BlacklistUSDC impl = new BlacklistUSDC(_usdcDecimals());
        vm.etch(address(usdc), address(impl).code);
        BlacklistUSDC(address(usdc)).setBlocked(who);
    }

    function test_m3_claimSucceedsWhilePlatformIsBlacklisted() public {
        _blacklist(platform);
        Signed memory x = _signed();
        _claim(x, 0); // unpatched: reverts with "blacklisted"
        assertEq(_pooled(ROUTE_A), usd(5.5 ether), "the route's pool still paid 55%");
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether), "site escrow still credited 30%");
        assertEq(usdc.balanceOf(platform), 0, "nothing reached the blacklisted platform");
    }
}
