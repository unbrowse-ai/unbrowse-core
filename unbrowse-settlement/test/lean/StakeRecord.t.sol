// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";

/// Stake counts once checked, until it is taken off (R6.27), and a juror's clock runs for as long as it counts (R6.34).
/// So taking all of it off ends both, and stake put back starts both again from its next check.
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

    /// A first check at dust used to fix the run at dust for good: nothing short of a freeze could start another, and
    /// stake staked after it never reached the juror's test, however long it stood.
    function test_stakeBackOnARouteRunsAFreshClockFromItsNextCheck() public {
        _stakeAndCheck(1);
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, 1);
        _stakeAndCheck(10 * K);
        uint64 jurorEpochs = st.court().JUROR_EPOCHS();
        _warp(jurorEpochs);
        assertEq(st.heldOn(ROUTE_A, stranger, jurorEpochs), 10 * K, "the whole stake has counted throughout");
    }

    /// Taken off, it no longer counts, in the record as in the route's sum. Put back, it waits for a check.
    function test_takingAllStakeOffEndsItsCounting() public {
        _stakeAndCheck(10 * K);
        (uint64 lapse,,,) = st.checkOf(ROUTE_A, stranger);
        assertGt(lapse, 0, "counting");
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, 10 * K);
        (lapse,,,) = st.checkOf(ROUTE_A, stranger);
        assertEq(lapse, 0, "not counting, so a client knows a check is due");
        (uint256 counted,,,) = st.routePool(ROUTE_A);
        assertEq(counted, 0);

        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 5 * K);
        _warp(2);
        _keepKeyAlive();
        (, bool counts,) = st.stakeOf(ROUTE_A, stranger);
        assertFalse(counts, "stake put back waits for its check");
        (counted,,,) = st.routePool(ROUTE_A);
        assertEq(counted, 0);

        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        _warp(1);
        (, counts,) = st.stakeOf(ROUTE_A, stranger);
        assertTrue(counts);
        assertEq(st.heldOn(ROUTE_A, stranger, 0), 5 * K, "all of it");
    }

    /// Part of it off keeps the rest counting and the run going, at no more than what stayed.
    function test_takingPartOffLeavesTheRestCountingOnItsRun() public {
        _stakeAndCheck(10 * K);
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, 4 * K);
        (, bool counts,) = st.stakeOf(ROUTE_A, stranger);
        assertTrue(counts);
        _warp(90);
        assertEq(st.heldOn(ROUTE_A, stranger, 90), 6 * K);
    }

    /// Stake added while a run goes on is no part of it (R6.34): the clock credits only what was there throughout.
    function test_stakeAddedDuringARunStaysOutOfIt() public {
        _stakeAndCheck(1 * K);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 9 * K);
        _warp(90);
        assertEq(st.heldOn(ROUTE_A, stranger, 90), 1 * K);
        assertEq(st.heldOn(ROUTE_A, stranger, 0), 10 * K, "though all of it counts");
    }

    /// `lapse` reads the epoch stake began counting, so a freeze, which ends the counting, reads as a check being due
    /// again. It used to read the first check ever, and a client left stake put back after a freeze unchecked for good.
    function test_aFreezeReadsAsACheckDueAgain() public {
        _stakeAndCheck(10 * K);
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K); // a bond that opens a proof (`MIN_BACKING_BOND`)
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, stranger, k);
        (uint64 lapse,,,) = st.checkOf(ROUTE_A, stranger);
        assertEq(lapse, 0);
    }
}
