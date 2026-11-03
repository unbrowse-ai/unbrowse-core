// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// The attacks the 2026-11-02 audit found on the route stakes, each built from its PoC's walk and named for the
/// property that now stops it. Delegation (R-2) is in `Settlement.t.sol`, where its helpers are.
///
/// R-5: the bounty part of a stake a proof froze comes back as bounty.
contract BountyAfterFreezeTest is BountiesBase {
    /// A poster that verified the builder by use is spared by the proof (R8.30), and its bounty stake goes back on the
    /// route as bounty: once the proof unfreezes it, `reopen` pulls it back into the bounty, which opens again (R8.5).
    function test_aSparedBountyStakeStillReturnsToTheBounty() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(_staked(ROUTE_A, poster), 5 * K);
        _checkPay(poster, POSTER_AGENT, ENTRY_A, builder, DOMAIN);

        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        assertTrue(b.failureOf(id) != Bounties.Failure.None, "the route failed");
        // During the vote the stake is the proof's: reopen waits for it.
        vm.expectRevert(RoutePool.OverStake.selector);
        b.reopen(id);

        st.register(ROUTE_A, poster, k);
        _warp(8); // the court decides at close, once the vote is over
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, false);
        st.unfreeze(ROUTE_A, k, poster);
        assertEq(_staked(ROUTE_A, poster), 5 * K, "the spared bounty is back on the route");

        uint256 heldBefore = b.held();
        b.reopen(id);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open), "open again");
        assertEq(b.held(), heldBefore + 5 * K, "the stake is back in the bounty");
        assertEq(_staked(ROUTE_A, poster), 0);
    }
}
