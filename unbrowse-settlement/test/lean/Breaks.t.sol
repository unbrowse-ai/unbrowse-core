// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {Breaks} from "../../src/lean/Breaks.sol";
import {BountiesBase} from "./Bounties.t.sol";

/// Spec §96 (PROPOSED): the staker who leaves a broken route proves the break, and the proof pays.
/// `stranger` is the verifier: it stakes on route A, checks it through entry A (builder's), leaves, and reports.
/// `poster` funds the repair; `builder2`'s entry B is the repair.
contract BreaksTest is BountiesBase {
    Breaks k;
    uint256 constant EXIT = 2_000 ether;

    function setUp() public override {
        super.setUp();
        k = b.breaks();
        unb.faucet(address(this), 1_000_000 ether);
        unb.approve(address(k), type(uint256).max);
    }

    // ─────────────────────────────────────────── helpers

    /// `who` stakes `amount` on route A and checks it through entry A.
    function _back(address who, uint256 amount) internal {
        _unb(who, amount);
        vm.prank(who);
        st.stakeOn(ROUTE_A, amount);
        _checkPay(who, _agentOf[who], ENTRY_A, builder, DOMAIN);
    }

    /// `who` takes all its stake off route A: its exit (R6.24).
    function _exit(address who) internal {
        uint256 x = _staked(ROUTE_A, who);
        vm.prank(who);
        st.unstakeFrom(ROUTE_A, x);
    }

    function _fail(address who, bytes32 entry) internal returns (Paid memory x) {
        x = _sign(who, _agentOf[who], entry, _price(), false, 0);
    }

    /// `who` pays for a passed line on `entry`, claimed at once: a void's evidence is a call that paid.
    function _pass(address who, bytes32 entry) internal returns (Paid memory x) {
        x = _sign(who, _agentOf[who], entry, _price(), true, 0);
        _claim(x);
    }

    function _reportWith(address who, Paid memory x) internal returns (uint256) {
        vm.prank(who);
        return k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    /// The usual report: `stranger` backs route A, leaves it, and reports entry A broken.
    function _report() internal returns (uint256 brk) {
        _back(stranger, EXIT);
        _exit(stranger);
        brk = _reportWith(stranger, _fail(stranger, ENTRY_A));
    }

    /// A line a claim would refuse shows nothing (R4.34): the key that signed it had expired by its voucher's epoch.
    function test_aLineOfAnExpiredKeyShowsNothing() public {
        _back(stranger, EXIT);
        _exit(stranger);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(_agentOf[stranger]), 1_000 ether, uint64(block.timestamp + 1));
        _warp(2);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotAuthorized.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    /// The test contract voids, holding (from `setUp`) and approving the UNB a void burns of its caller's own
    /// (`VOID_MATCH_BPS`).
    function _void(uint256 brk, Paid memory x) internal {
        k.voidBreak(brk, x.v, x.sig, x.line, new bytes32[](0));
    }

    function _confirm(address who, uint256 brk) internal {
        Paid memory x = _fail(who, ENTRY_A);
        vm.prank(who);
        k.confirm(brk, x.v, x.sig, x.line, new bytes32[](0));
    }

    function _postRepair(address who, uint256 amount, uint256 brk) internal returns (uint256 id) {
        _unb(who, amount);
        vm.prank(who);
        id = b.postRepair(INTENT, amount, brk);
        _posterOf[id] = who;
    }

    /// The split of the release in the logs recorded since `vm.recordLogs`: the builder's part, the burn, the platform
    /// share and the poster's kept stake (`Bounties.Released`), and the prover's share (`Bounties.ProverPaid`).
    function _releaseLogged()
        internal
        returns (bool released, uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked, uint256 prover)
    {
        Vm.Log[] memory logs = vm.getRecordedLogs();
        bytes32 rel = keccak256("Released(uint256,uint256,address,bytes32,uint256,uint256,uint256,uint256)");
        bytes32 pp = keccak256("ProverPaid(uint256,uint256,address,uint256)");
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter != address(b)) continue;
            if (logs[i].topics[0] == rel) {
                released = true;
                (, toBuilder, burned, toPlatform, staked) =
                    abi.decode(logs[i].data, (bytes32, uint256, uint256, uint256, uint256));
            } else if (logs[i].topics[0] == pp) {
                prover = abi.decode(logs[i].data, (uint256));
            }
        }
    }

    // ─────────────────────────────────────────── R8.36: a report is an exit with its evidence

    function test_aReportRecordsTheFirstProverAndItsExit() public {
        _back(stranger, EXIT);
        _exit(stranger);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.expectEmit(true, true, true, true, address(k));
        emit Breaks.BreakReported(1, ENTRY_A, ROUTE_A, stranger, EXIT);
        uint256 brk = _reportWith(stranger, x);
        Breaks.Break memory r = k.breakOf(brk);
        assertEq(r.reporter, stranger);
        assertEq(r.entry, ENTRY_A);
        assertEq(r.route, ROUTE_A);
        assertEq(r.exited, EXIT);
        assertEq(k.openOn(ENTRY_A), brk);
        assertTrue(k.standing(brk));
    }

    function test_break_evidence_can_only_change_standing_once() public {
        _back(stranger, EXIT);
        _exit(stranger);
        Paid memory failed = _fail(stranger, ENTRY_A);
        uint256 brk = _reportWith(stranger, failed);
        Paid memory passed = _pass(poster, ENTRY_A);
        _void(brk, passed);
        vm.prank(stranger);
        vm.expectRevert(Breaks.EvidenceUsed.selector);
        k.reportBreak(failed.v, failed.sig, failed.line, new bytes32[](0));
        _back(poster, EXIT);
        _exit(poster);
        uint256 second = _reportWith(poster, _fail(poster, ENTRY_A));
        vm.expectRevert(Breaks.EvidenceUsed.selector);
        _void(second, passed);
    }

    /// A report puts `FALSE_REPORT_SLASH_BPS` of its exit at risk the moment it is filed: it leaves the reporter's bond
    /// and cooling at once and is held by the reports; a void burns it.
    function test_false_break_report_has_at_risk_bond() public {
        _back(stranger, EXIT);
        _exit(stranger);
        uint256 supply = unb.totalSupply();
        uint256 brk = _reportWith(stranger, _fail(stranger, ENTRY_A));
        uint256 risk = k.breakOf(brk).risk;
        assertEq(risk, EXIT * k.FALSE_REPORT_SLASH_BPS() / 10_000);
        assertEq(s.filledOf(stranger), EXIT - risk, "held at filing");
        assertEq(st.cooling(stranger), EXIT - risk);
        assertEq(unb.balanceOf(address(k)), risk);
        _void(brk, _pass(poster, ENTRY_A));
        assertEq(unb.balanceOf(address(k)), 0);
        assertEq(supply - unb.totalSupply(), 2 * risk, "burned, with as much of the voider's own");
        assertEq(k.breakOf(brk).risk, 0);
        assertEq(s.filledOf(stranger), EXIT - risk);
    }

    /// A void burns what the report had at risk only by burning as much of its caller's own UNB: the contributor that
    /// pays its own entry through a wallet the chain can't link (a cheap passed line) can't burn an honest reporter's
    /// risk for less than the risk. Without the approval the void doesn't happen.
    function test_a_void_costs_its_caller_what_it_burns_of_the_reporter() public {
        uint256 brk = _report();
        uint256 risk = k.breakOf(brk).risk;
        Paid memory x = _pass(poster, ENTRY_A);
        address voider = makeAddr("voider");
        vm.prank(voider);
        vm.expectRevert();
        k.voidBreak(brk, x.v, x.sig, x.line, new bytes32[](0));
        assertEq(k.openOn(ENTRY_A), brk, "still standing");
        unb.faucet(voider, risk);
        vm.prank(voider);
        unb.approve(address(k), risk);
        uint256 supply = unb.totalSupply();
        vm.prank(voider);
        k.voidBreak(brk, x.v, x.sig, x.line, new bytes32[](0));
        assertTrue(k.breakOf(brk).voided);
        assertEq(unb.balanceOf(voider), 0, "the voider burned as much as the reporter lost");
        assertEq(supply - unb.totalSupply(), 2 * risk, "both burned");
    }

    /// A report always risks something: the share is not zero (the constructor refuses zero), and a dust exit is refused.
    function test_a_report_always_puts_something_at_risk() public {
        assertGt(k.FALSE_REPORT_SLASH_BPS(), 0);
        assertGe(k.VOID_MATCH_BPS(), 10_000);
        uint256 brk = _report();
        assertGt(k.breakOf(brk).risk, 0);
    }

    /// The reporter can't take its risk back before a void: what is at risk left its cooling stake when it filed, so
    /// releasing the rest once it has cooled leaves the void working, and the void still burns it. (Charged at the void,
    /// a report filed just before its exit finished cooling could release the stake and make every void revert.)
    function test_a_reporter_cannot_release_its_risk_before_a_void() public {
        _back(stranger, EXIT);
        _exit(stranger);
        _warp(UNBOND - 1);
        uint256 brk = _reportWith(stranger, _fail(stranger, ENTRY_A));
        uint256 risk = k.breakOf(brk).risk;
        _warp(1);
        vm.prank(stranger);
        st.release(ROUTE_A);
        assertEq(st.cooling(stranger), 0, "the rest cooled and left");
        _void(brk, _pass(poster, ENTRY_A));
        assertTrue(k.breakOf(brk).voided);
        assertEq(unb.balanceOf(address(k)), 0, "burned");
        vm.prank(stranger);
        s.unbond(EXIT - risk);
        assertEq(unb.balanceOf(stranger), EXIT - risk, "the reporter keeps only what was never at risk");
    }

    /// A report no one voids within its window gets its risk back: anyone may return it, once, to the reporter.
    function test_an_unvoided_report_gets_its_risk_back() public {
        uint256 brk = _report();
        uint256 risk = k.breakOf(brk).risk;
        vm.expectRevert(Breaks.StillAtRisk.selector);
        k.returnRisk(brk);
        _warp(k.VOID_WINDOW() + 1);
        k.returnRisk(brk);
        assertEq(unb.balanceOf(stranger), risk);
        k.returnRisk(brk); // nothing left: a no-op
        assertEq(unb.balanceOf(stranger), risk);
        assertTrue(k.standing(brk), "returning the risk lifts nothing");
    }

    /// A void is a call that paid: a passed line signed and never claimed costs its payer nothing, so it voids nothing.
    function test_a_void_must_be_a_paid_call() public {
        uint256 brk = _report();
        Paid memory x = _sign(poster, _agentOf[poster], ENTRY_A, _price(), true, 0);
        vm.expectRevert(Breaks.NotPaid.selector);
        _void(brk, x);
        _claim(x);
        _void(brk, x);
        assertTrue(k.breakOf(brk).voided);
    }

    /// The contributor can't cut its fee to make a void cheap: a void pays at least the fee the entry had when the
    /// report was filed.
    function test_a_fee_cut_after_a_report_does_not_cheapen_its_void() public {
        uint256 brk = _report();
        vm.prank(builder);
        s.setFee(1);
        Paid memory x = _sign(poster, _agentOf[poster], ENTRY_A, 1, true, 0);
        _claim(x);
        vm.expectRevert(Breaks.NotCounting.selector);
        _void(brk, x);
        assertTrue(k.standing(brk));
    }

    function test_aStakerStillOnTheRouteCannotReport() public {
        _back(stranger, EXIT);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.StillStaked.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_aWalletThatNeverCheckedTheEntryCannotReport() public {
        _unb(stranger, EXIT);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, EXIT);
        _exit(stranger);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotChecked.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_aDustExitCannotReport() public {
        _back(stranger, k.MIN_EXIT() - 1);
        _exit(stranger);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NoExit.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_anExitThatFinishedCoolingNoLongerReports() public {
        _back(stranger, EXIT);
        _exit(stranger);
        _warp(UNBOND);
        Paid memory x = _fail(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NoExit.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_theReportNeedsAFailedCountingLineOfTheReportersOwn() public {
        _back(stranger, EXIT);
        _exit(stranger);
        // a passed line
        Paid memory x = _pass(stranger, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotFailed.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
        // below the entry's fee: not a counting line (R4.33)
        x = _sign(stranger, _agentOf[stranger], ENTRY_A, _price() - 1, false, 0);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotCounting.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
        // someone else's line
        x = _fail(poster, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotPayer.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
        // a line the voucher does not cover
        x = _fail(stranger, ENTRY_A);
        LeanSettlement.Line memory other = _copy(x.line);
        other.index += 1000;
        vm.prank(stranger);
        vm.expectRevert(Breaks.BadProof.selector);
        k.reportBreak(x.v, x.sig, other, new bytes32[](0));
        // a signature by a key the payer never granted
        x = _sign(stranger, 0xDEAD, ENTRY_A, _price(), false, 0);
        vm.prank(stranger);
        vm.expectRevert(Breaks.NotAuthorized.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
        // a stale line, past the claim window
        x = _fail(stranger, ENTRY_A);
        _warp(2);
        vm.prank(stranger);
        vm.expectRevert(Breaks.OutsideWindow.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_aContributorCannotReportItsOwnEntry() public {
        _unb(builder, EXIT);
        vm.prank(builder);
        st.stakeOn(ROUTE_A, EXIT);
        _exit(builder);
        Paid memory x = _fail(builder, ENTRY_A);
        vm.prank(builder);
        vm.expectRevert(Breaks.OwnEntry.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    function test_oneOpenReportPerEntry() public {
        _report();
        address second = _named("second");
        _payer(second, 0x5EC0);
        _back(second, EXIT);
        _exit(second);
        Paid memory x = _fail(second, ENTRY_A);
        vm.prank(second);
        vm.expectRevert(Breaks.OpenReport.selector);
        k.reportBreak(x.v, x.sig, x.line, new bytes32[](0));
    }

    // ─────────────────────────────────────────── R4.34: a free failure is shown, never claimed

    function test_showingAFreeFailureChargesNothingAndClaimsNothing() public {
        _back(stranger, EXIT);
        _exit(stranger);
        Paid memory x = _fail(stranger, ENTRY_A);
        (uint256 balBefore,,) = s.account(stranger);
        uint256 claimedBefore = s.claimedOf(stranger, x.agent, x.epoch); // its check, claimed this epoch
        _reportWith(stranger, x);
        (uint256 balAfter,,) = s.account(stranger);
        assertEq(balAfter, balBefore, "the payer is charged nothing");
        assertEq(s.claimedOf(stranger, x.agent, x.epoch), claimedBefore, "nothing is claimed");
        // Within the cap a claim of the line pays nobody either (R4.20).
        _claim(x);
        (balAfter,,) = s.account(stranger);
        assertEq(balAfter, balBefore, "a free failure claimed charges nothing");
        assertEq(s.claimedOf(stranger, x.agent, x.epoch), claimedBefore);
    }

    // ─────────────────────────────────────────── R8.37: a later pass voids

    function test_aLaterPassByAnotherIdentityVoidsTheReport() public {
        uint256 brk = _report();
        Paid memory x = _pass(poster, ENTRY_A);
        vm.expectEmit(true, true, false, true, address(k));
        emit Breaks.BreakVoided(brk, ENTRY_A, poster);
        _void(brk, x);
        assertFalse(k.standing(brk));
        assertEq(k.openOn(ENTRY_A), 0);
        // final: no second void, no confirmation, no repair bounty
        Paid memory again = _pass(poster, ENTRY_A);
        vm.expectRevert(Breaks.Voided.selector);
        _void(brk, again);
        Paid memory f = _fail(poster, ENTRY_A);
        vm.prank(poster);
        vm.expectRevert(Breaks.Voided.selector);
        k.confirm(brk, f.v, f.sig, f.line, new bytes32[](0));
        _unb(poster, K);
        vm.prank(poster);
        vm.expectRevert(Bounties.NoBreak.selector);
        b.postRepair(INTENT, K, brk);
    }

    function test_afterAVoidAnotherExitedVerifierMayReport() public {
        uint256 brk = _report();
        _void(brk, _pass(poster, ENTRY_A));
        address second = _named("second");
        _payer(second, 0x5EC0);
        _back(second, EXIT);
        _exit(second);
        uint256 brk2 = _reportWith(second, _fail(second, ENTRY_A));
        assertEq(k.openOn(ENTRY_A), brk2);
    }

    function test_theContributorsOwnPassVoidsNothing() public {
        uint256 brk = _report();
        Paid memory x = _pass(builder, ENTRY_A);
        vm.expectRevert(Breaks.OwnEntry.selector);
        _void(brk, x);
    }

    function test_aPassFromBeforeTheReportVoidsNothing() public {
        Paid memory early = _pass(poster, ENTRY_A);
        _warp(1);
        uint256 brk = _report();
        vm.expectRevert(Breaks.OutsideWindow.selector);
        _void(brk, early);
    }

    /// Past the void window a passed line still lifts the report: clients stop demoting the entry and another exited
    /// verifier may report it again. It isn't a void, so the reporter stays the first prover. It used to revert, and a
    /// report past its window stood for good with no second report possible (CHAIN-14).
    function test_aPassAfterTheVoidWindowLiftsTheReportWithoutVoidingIt() public {
        uint256 brk = _report();
        _warp(k.VOID_WINDOW() + 1);
        Paid memory lift = _pass(poster, ENTRY_A);
        vm.expectEmit(true, true, false, true, address(k));
        emit Breaks.BreakLifted(brk, ENTRY_A, poster);
        _void(brk, lift);
        assertFalse(k.standing(brk), "clients stop demoting");
        assertEq(unb.balanceOf(stranger), EXIT * k.FALSE_REPORT_SLASH_BPS() / 10_000, "a lift returns the risk");
        assertEq(k.openOn(ENTRY_A), 0);
        assertFalse(k.breakOf(brk).voided, "not a void");
        Paid memory again = _pass(poster, ENTRY_A);
        vm.expectRevert(Breaks.NotStanding.selector);
        _void(brk, again);
        _unb(poster, K);
        vm.prank(poster);
        vm.expectRevert(Bounties.NoBreak.selector);
        b.postRepair(INTENT, K, brk);
        address second = _named("second");
        _payer(second, 0x5EC0);
        _back(second, EXIT);
        _exit(second);
        uint256 brk2 = _reportWith(second, _fail(second, ENTRY_A));
        assertEq(k.openOn(ENTRY_A), brk2, "a second report");
        // Lifting the first again can't take the second down.
        Paid memory late = _pass(poster, ENTRY_A);
        vm.expectRevert(Breaks.NotStanding.selector);
        _void(brk, late);
        assertEq(k.openOn(ENTRY_A), brk2);
    }

    /// A repair its poster confirmed still releases after a late pass lifts the report, and pays the first prover: a
    /// void would have left it unreleasable for good (CHAIN-14).
    function test_aRepairStillReleasesAfterALatePassLiftsItsReport() public {
        uint256 brk = _report();
        uint256 x = 10 * K;
        uint256 id = _postRepair(poster, x, brk);
        _confirm(poster, brk);
        _warp(k.VOID_WINDOW() + 1);
        _void(brk, _pass(stranger, ENTRY_A));
        uint256 rid = _report(builder2, id, ENTRY_B);
        uint256 proverBefore = unb.balanceOf(stranger);
        _release(id, rid, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        assertEq(unb.balanceOf(stranger) - proverBefore, x / 10, "the first prover's share");
    }

    // ─────────────────────────────────────────── R8.38, R8.39: the repair bounty and the prover's share

    function test_aRepairReleasesOnlyAfterItsPosterConfirmsAndPaysTheProver() public {
        uint256 brk = _report();
        uint256 x = 10 * K;
        uint256 id = _postRepair(poster, x, brk);
        uint256 rid = _report(builder2, id, ENTRY_B);
        // Not confirmed yet: the named call answers nothing, the report stays live.
        _release(id, rid, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live));
        // The poster sees entry A fail itself, then releases.
        _confirm(poster, brk);
        uint256 proverBefore = unb.balanceOf(stranger);
        vm.recordLogs();
        _release(id, rid, ENTRY_B);
        (bool released, uint256 toBuilder, uint256 burned, uint256 toPlatform,, uint256 prover) = _releaseLogged();
        assertTrue(released);
        assertEq(prover, x / 10, "ProverPaid carries the share");
        assertEq(toBuilder, x * 40 / 100, "the builder still nets 40%");
        assertEq(burned + toPlatform, x / 10, "burn and platform unchanged");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        assertEq(unb.balanceOf(stranger) - proverBefore, x / 10, "10% to the first prover");
        assertEq(b.bountyOf(id).amount, x * 40 / 100, "the poster keeps 50% less the prover's 10%");
        assertEq(_staked(ROUTE_B, poster), x * 40 / 100);
        assertTrue(b.bountyOf(id).proverPaid);
    }

    function test_aRepairNeverReleasesOnTheBrokenEntry() public {
        uint256 brk = _report();
        uint256 id = _postRepair(poster, 10 * K, brk);
        uint256 rid = _report(builder, id, ENTRY_A);
        _confirm(poster, brk);
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    function test_onlyThePostersOwnConfirmationCounts() public {
        uint256 brk = _report();
        uint256 id = _postRepair(poster, 10 * K, brk);
        uint256 rid = _report(builder2, id, ENTRY_B);
        _confirm(stranger, brk); // the reporter confirming its own report is not the poster's check
        _release(id, rid, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    function test_aConfirmationMadeBeforeAVoidStillReleases() public {
        uint256 brk = _report();
        uint256 id = _postRepair(poster, 10 * K, brk);
        uint256 rid = _report(builder2, id, ENTRY_B);
        _confirm(poster, brk);
        _void(brk, _pass(stranger, ENTRY_A));
        assertFalse(k.standing(brk), "clients stop demoting");
        _release(id, rid, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    function test_aReopenedRepairPaysNoSecondProversShare() public {
        uint256 brk = _report();
        uint256 x = 10 * K;
        uint256 id = _postRepair(poster, x, brk);
        _confirm(poster, brk);
        _release(id, _report(builder2, id, ENTRY_B), ENTRY_B);
        uint256 proverAfterFirst = unb.balanceOf(stranger);
        // The repair goes dark; the stake reopens and a new builder's entry is released.
        vm.prank(builder2);
        s.delistEntry(ENTRY_B);
        b.reopen(id);
        bytes32 entryC = _id("entry-c");
        _list(builder, entryC, DOMAIN_B);
        _release(id, _report(builder, id, entryC), entryC);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        assertEq(unb.balanceOf(stranger), proverAfterFirst, "no second share");
    }

    function test_anOrdinaryBountyIsUnchanged() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder2, id, ENTRY_B);
        _release(id, rid, ENTRY_B);
        assertEq(_staked(ROUTE_B, poster), 5 * K);
        assertEq(b.bountyOf(id).brk, 0);
    }

    // ─────────────────────────────────────────── §96.2: false reports and washes

    /// A false report against an honest poster: the poster's own call to the "broken" entry passes, it voids the report
    /// and withdraws its stake whole. One owner holding the reporter and the builder wallets recovers nothing.
    function test_aWashAgainstAnHonestPosterRecoversNothing() public {
        // The owner's two wallets: `stranger` reports, `builder2` builds.
        uint256 brk = _report(); // entry A works: the report is false
        uint256 x = 10 * K;
        uint256 id = _postRepair(poster, x, brk);
        uint256 rid = _report(builder2, id, ENTRY_B);
        // The honest poster checks entry A before releasing: it passes, so it voids the report and declines.
        _void(brk, _pass(poster, ENTRY_A));
        Paid memory f = _fail(poster, ENTRY_A);
        vm.prank(poster);
        vm.expectRevert(Breaks.Voided.selector);
        k.confirm(brk, f.v, f.sig, f.line, new bytes32[](0));
        vm.recordLogs();
        _release(id, rid, ENTRY_B); // its named call releases nothing without its confirmation
        (bool released,,,,, uint256 prover) = _releaseLogged();
        assertFalse(released, "no release");
        assertEq(prover, 0, "no prover's share");
        vm.prank(poster);
        b.declineThrough(id, rid);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        vm.prank(poster);
        b.withdraw(id);
        assertEq(unb.balanceOf(poster), x, "the poster gets its stake back whole");
        // The owner got no UNB from the bounty: the reporter holds only its own exit, the builder no bounty stake.
        assertEq(unb.balanceOf(stranger), 0);
        assertEq(
            _filled(stranger),
            EXIT - EXIT * k.FALSE_REPORT_SLASH_BPS() / 10_000,
            "the voided report forfeits its bounded cooling-stake risk"
        );
        assertEq(b.held(), 0);
    }

    /// The same owner holds the poster, the reporter and the builder: only its own UNB moves, and the burn and the
    /// platform share leave it. It recovers at most 90% of what it paid in.
    function test_aWashByItsOwnPosterLosesTheBurnAndThePlatformShare() public {
        uint256 x = 10 * K;
        uint256 brk = _report();
        uint256 id = _postRepair(poster, x, brk); // the owner pays in x
        _confirm(poster, brk);
        uint256 rid = _report(builder2, id, ENTRY_B);
        vm.recordLogs();
        _release(id, rid, ENTRY_B);
        (bool released, uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked, uint256 prover) =
            _releaseLogged();
        assertTrue(released);
        uint256 back = toBuilder + staked + prover; // to the owner's builder, poster and reporter wallets
        assertEq(back + burned + toPlatform, x, "the release conserves the stake");
        assertEq(back, x * 90 / 100, "recovers 90%: the burn and the platform share leave it");
        assertLt(back, x);
    }

    // ─────────────────────────────────────────── R8.40: what clients read

    function test_aStakeChangeEmitsTheRoutesCountedStake() public {
        _unb(stranger, EXIT);
        vm.recordLogs();
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, EXIT);
        Vm.Log[] memory logs = vm.getRecordedLogs();
        bytes32 sig = keccak256("RouteStake(bytes32,uint256,uint256)");
        bool seen;
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(st) && logs[i].topics[0] == sig) {
                assertEq(logs[i].topics[1], ROUTE_A);
                (uint256 counted, uint256 warming) = abi.decode(logs[i].data, (uint256, uint256));
                (uint256 c, uint256 w,,) = st.routePool(ROUTE_A);
                assertEq(counted, c);
                assertEq(warming, w);
                seen = true;
            }
        }
        assertTrue(seen);
    }
}
