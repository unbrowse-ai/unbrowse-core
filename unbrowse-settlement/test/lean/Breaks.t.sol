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

    function _pass(address who, bytes32 entry) internal returns (Paid memory x) {
        x = _sign(who, _agentOf[who], entry, _price(), true, 0);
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
        // Within the cap the line still can't be claimed (R4.20).
        vm.expectRevert();
        _claim(x);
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

    function test_aPassAfterTheVoidWindowVoidsNothing() public {
        uint256 brk = _report();
        _warp(k.VOID_WINDOW() + 1);
        Paid memory x = _pass(poster, ENTRY_A);
        vm.expectRevert(Breaks.TooLate.selector);
        _void(brk, x);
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
        assertEq(_unbHeld(stranger), EXIT, "the reporter has only its own stake back");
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

    // ─────────────────────────────────────────── rule 6: a route's income while no stake counts funds its bounty

    /// Pays four lines on entry A while no stake counts on route A, has their held income bought as UNB for the
    /// route's bounty, and returns the UNB bought.
    function _fundRouteA() internal returns (uint256 fund) {
        for (uint256 i; i < 4; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        (, fund) = s.fundBounty(ROUTE_A);
    }

    /// Lines paid while no stake counts on route A are held for its bounty (docs/STAKE-ROUTES.md rule 6): anyone has
    /// them bought as UNB, which waits on the route for its next repair bounty, and no stake that counts later is
    /// paid them.
    function test_incomeWhileNoStakeCountsBuysUnbForTheRoutesBounty() public {
        for (uint256 i; i < 4; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        uint256 idle = st.idleOf(ROUTE_A);
        assertEq(idle, 4 * _price() * 55 / 100, "the whole contributor share, held");
        uint256 quote = pool.quoteUnbOut(idle);
        uint256 heldBefore = b.held();
        (uint256 usdcIn, uint256 unbOut) = s.fundBounty(ROUTE_A);
        assertEq(usdcIn, idle, "all of it, under the cap");
        assertEq(unbOut, quote, "bought through the pool");
        assertEq(st.idleOf(ROUTE_A), 0);
        (,,, uint256 held) = st.routePool(ROUTE_A);
        assertEq(held, 0, "the pool holds nothing more for it");
        assertEq(b.fundOn(ROUTE_A), unbOut, "waiting on the route for its bounty");
        assertEq(b.held() - heldBefore, unbOut);
        assertEq(unb.balanceOf(address(b)), b.held(), "the bounties hold exactly what they owe");
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.fundBounty(ROUTE_A);

        // A stake that counts later is paid only the lines after it counts: its own check's line is held too.
        _back(stranger, EXIT);
        _warp(1);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        (,, uint256 earned) = st.stakeOf(ROUTE_A, stranger);
        assertApproxEqAbs(earned, _price() * 55 / 100, 1, "the one line since it counted");
        assertEq(st.idleOf(ROUTE_A), _price() * 55 / 100, "its check's line waits for the bounty");
    }

    /// The next repair bounty posted on the route takes its fund, and its release stakes all of the fund for the
    /// builder, beside the builder's part. The poster's kept part is as without a fund.
    function test_theNextRepairOnTheRouteTakesItsFundForItsBuilder() public {
        uint256 fund = _fundRouteA();
        uint256 brk = _report();
        uint256 x = 10 * K;
        uint256 id = _postRepair(poster, x, brk);
        assertEq(b.bountyOf(id).fund, fund, "the repair took the route's fund");
        assertEq(b.fundOn(ROUTE_A), 0);
        uint256 rid = _report(builder2, id, ENTRY_B);
        _confirm(poster, brk);
        _release(id, rid, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        assertEq(_staked(ROUTE_B, builder2), x * 40 / 100 + fund, "the builder's part and the whole fund, its stake");
        assertEq(_staked(ROUTE_B, poster), x * 40 / 100, "the poster keeps what it would without a fund");
        assertEq(b.bountyOf(id).fund, 0);
        assertEq(unb.balanceOf(address(b)), b.held(), "the bounties hold exactly what they owe");
    }

    /// A repair bounty withdrawn unreleased gives the fund back to wait on its route: the poster takes only its own.
    function test_aWithdrawnRepairGivesItsFundBackToTheRoute() public {
        uint256 fund = _fundRouteA();
        uint256 brk = _report();
        uint256 id = _postRepair(poster, 10 * K, brk);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        uint256 before = unb.balanceOf(poster);
        vm.prank(poster);
        b.withdraw(id);
        assertEq(unb.balanceOf(poster) - before, 10 * K, "the poster takes back only its own stake");
        assertEq(b.fundOn(ROUTE_A), fund, "the fund waits on its route again");
        assertEq(unb.balanceOf(address(b)), b.held());
    }

    /// Only Settlement adds to a route's fund.
    function test_onlySettlementFundsARoute() public {
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotSettlement.selector);
        b.fund(ROUTE_A, 1);
        vm.prank(stranger);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.takeIdle(ROUTE_A, 0);
    }
}
