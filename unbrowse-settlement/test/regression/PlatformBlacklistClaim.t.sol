// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlementTest} from "../lean/Settlement.t.sol";
import {BlacklistUSDC} from "./BlacklistUSDC.sol";

/// Core M3: a USDC blacklist on a payee must not stop claims. The platform share is gone; the payees a claim pays at
/// once are the site's wallet (`Domains.payee`), which `test_escrow_aSiteTheTransferCannotReachLeavesItsShareInEscrow`
/// covers, and the fetch, which takes the route share. A claim that sent the route share without catching a refusal
/// would revert here with "blacklisted".
contract PlatformBlacklistClaimTest is LeanSettlementTest {
    function _blacklist(address who) internal {
        BlacklistUSDC impl = new BlacklistUSDC(_usdcDecimals());
        vm.etch(address(usdc), address(impl).code);
        BlacklistUSDC(address(usdc)).setBlocked(who);
    }

    function test_m3_claimSucceedsWhileTheFetchIsBlacklisted() public {
        _blacklist(address(coinFetch));
        Signed memory x = _signed();
        _claim(x, 0);
        bytes32 k = keccak256(abi.encode(ENTRY_A, payer));
        assertEq(s.routeHeld(k), usd(6.5 ether), "the route's 65% waits to be sent on");
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether), "site escrow still credited 30%");
        assertEq(s.burnBuffer(), usd(0.5 ether), "the burn still buffered");
        assertEq(usdc.balanceOf(address(coinFetch)), 0, "nothing reached the blacklisted fetch");
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether), "and the line is claimed");
    }
}
