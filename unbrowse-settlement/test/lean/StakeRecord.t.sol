// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// Stake counts once checked, until it is taken off (R6.27). So taking all of it off ends its counting, and stake put
/// back waits for its next check.
contract StakeRecordTest is BountiesBase {
    function _keepKeyAlive() internal {
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
    }

    /// The stranger stakes `amount` on route A and checks it: it counts from the close.
    function _stakeAndCheck(uint256 amount) internal {
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, amount);
        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        _warp(1);
        _keepKeyAlive();
    }

    function setUp() public override {
        super.setUp();
        _unb(stranger, 100 * K);
    }

    /// Taken off, it no longer counts, in the record as in the route's sum. Put back, it waits for a check.
    function test_takingAllStakeOffEndsItsCounting() public {
        _stakeAndCheck(10 * K);
        (, bool counts,) = st.stakeOf(ROUTE_A, stranger);
        assertTrue(counts, "counting");
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, 10 * K);
        (, counts,) = st.stakeOf(ROUTE_A, stranger);
        assertFalse(counts, "not counting, so a client knows a check is due");
        (uint256 counted,,,) = st.routePool(ROUTE_A);
        assertEq(counted, 0);

        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 5 * K);
        _warp(2);
        _keepKeyAlive();
        (, counts,) = st.stakeOf(ROUTE_A, stranger);
        assertFalse(counts, "stake put back waits for its check");
        (counted,,,) = st.routePool(ROUTE_A);
        assertEq(counted, 0);

        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        _warp(1);
        (, counts,) = st.stakeOf(ROUTE_A, stranger);
        assertTrue(counts);
        assertEq(st.heldOn(ROUTE_A, stranger), 5 * K, "all of it");
    }

    /// Part of it off keeps the rest counting.
    function test_takingPartOffLeavesTheRestCounting() public {
        _stakeAndCheck(10 * K);
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, 4 * K);
        (, bool counts,) = st.stakeOf(ROUTE_A, stranger);
        assertTrue(counts);
        _warp(90);
        assertEq(st.heldOn(ROUTE_A, stranger), 6 * K);
    }
}
