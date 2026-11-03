// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Bounties} from "../../src/lean/Bounties.sol";

/// The attacks the 2026-11-02 audit found on the bounties (B-1, B-2, B-3, S-1), each built from its PoC's walk and
/// named for the property that now stops it.
contract BountiesAttacksTest is BountiesBase {
    // ─────────────────────────────────────────── B-1: a release is the poster's own act, bound to one report

    /// A builder reports an entry that never answered the intent and the poster declines it. The poster later pays
    /// that entry for a job of its own. Neither the builder nor anyone else can release the stake with that line, and
    /// even the poster can't: a declined report is never released.
    function test_aDeclinedReportIsNeverReleased() public {
        uint256 id = _post(poster, 100 * K);
        uint256 rid = _report(builder2, ENTRY_B);
        vm.prank(poster);
        b.decline(id, rid);
        _warp(3);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_B);
        vm.prank(builder2);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.release(id, rid, p.agent, p.epoch, p.line);
        vm.prank(poster);
        vm.expectRevert(Bounties.Answered.selector);
        b.release(id, rid, p.agent, p.epoch, p.line);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(b.openOn(intent), 100 * K, "nothing paid to the builder");
    }

    /// One routine call to an entry its builder reported against many intents releases none of them: only the poster,
    /// naming each report, could.
    function test_aPaidCallAloneReleasesNothing() public {
        string[3] memory texts = ["index a.example", "index b.example", "index c.example"];
        uint256[3] memory ids;
        uint256[3] memory rids;
        _unb(poster, 30 * K);
        for (uint256 i; i < 3; ++i) {
            vm.prank(poster);
            ids[i] = b.post(texts[i], 10 * K);
            bytes32 it = b.intentOf(texts[i]);
            vm.prank(builder2);
            rids[i] = b.report(it, ENTRY_B);
        }
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_B);
        for (uint256 i; i < 3; ++i) {
            vm.prank(builder2);
            vm.expectRevert(Bounties.NotPoster.selector);
            b.release(ids[i], rids[i], p.agent, p.epoch, p.line);
            vm.prank(stranger);
            vm.expectRevert(Bounties.NotPoster.selector);
            b.release(ids[i], rids[i], p.agent, p.epoch, p.line);
            assertEq(uint8(b.bountyOf(ids[i]).state), uint8(Bounties.State.Open));
        }
    }

    /// Anyone may send the release with the poster's EIP-712 signature over (id, rid, since); a signature by anyone
    /// else, or for another report, is refused, and none outlives a reopen.
    function test_releaseForTakesOnlyThePostersSignatureForThatReport() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        uint256 rid2 = _report(builder2, ENTRY_B);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        uint64 since = b.bountyOf(id).since;
        bytes memory forOther = _sign(_ownerKeys[poster], b.verifyDigest(id, rid2, since));
        vm.expectRevert(Bounties.NotPoster.selector);
        b.releaseFor(id, rid, p.agent, p.epoch, p.line, forOther);
        bytes memory byBuilder = _sign(_ownerKeys[builder], b.verifyDigest(id, rid, since));
        vm.expectRevert(Bounties.NotPoster.selector);
        b.releaseFor(id, rid, p.agent, p.epoch, p.line, byBuilder);
        bytes memory good = _sign(_ownerKeys[poster], b.verifyDigest(id, rid, since));
        vm.prank(stranger);
        b.releaseFor(id, rid, p.agent, p.epoch, p.line, good);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        // The route fails and the stake reopens: the old signature verifies nothing any more.
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        _warp(1);
        Paid memory q = _pay(poster, POSTER_AGENT, ENTRY_A);
        vm.expectRevert(Bounties.NotReported.selector);
        b.releaseFor(id, rid, q.agent, q.epoch, q.line, good);
    }

    // ─────────────────────────────────────────── B-2: a failed builder and route are never paid again on the stake

    /// The builder delists its released entry, anyone reopens, the builder relists, and the poster pays the entry
    /// again: the old report is dead, and a fresh report from the same builder on the same route is refused.
    function test_aBuilderWhoseRouteFailedIsNeverPaidAgainOnThatStake() public {
        uint256 id = _post(poster, 80 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _warp(1);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        _warp(1);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        vm.expectRevert(Bounties.NotReported.selector);
        _release(id, rid, p);
        _warp(b.RESPOND_WINDOW());
        uint256 again = _report(builder, ENTRY_A);
        Paid memory q = _pay(poster, POSTER_AGENT, ENTRY_A);
        vm.expectRevert(Bounties.Failed.selector);
        _release(id, again, q);
        assertEq(b.bountyOf(id).amount, 40 * K, "the poster keeps what came back");
        // Another builder's route is paid as any re-release.
        uint256 other = _report(builder2, ENTRY_B);
        _release(id, other, _pay(poster, POSTER_AGENT, ENTRY_B));
        assertEq(b.bountyOf(id).builder, builder2);
    }

    // ─────────────────────────────────────────── B-3: report spam

    /// Twenty-five reports cost the poster one decline, not twenty-five, and a missed one can't be left behind.
    function test_oneDeclineAnswersEveryReportBeforeIt() public {
        uint256 id = _post(poster, 50 * K);
        uint256 last;
        for (uint256 i; i < 25; ++i) {
            address w = _named(string.concat("spam-", vm.toString(i)));
            bytes32 e = _id(string.concat("spam-entry-", vm.toString(i)));
            _list(w, e, string.concat("spam", vm.toString(i), ".example"));
            last = _report(w, e);
        }
        assertEq(b.unanswered(id), 25);
        vm.prank(poster);
        b.decline(id, last);
        assertEq(b.unanswered(id), 0);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(id, last);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(id, last - 10);
    }

    /// A builder can't stack reports on one intent: its next waits until its last one's respond window has passed.
    function test_aBuilderHasOneLiveReportPerIntent() public {
        _report(builder2, ENTRY_B);
        vm.prank(builder2);
        vm.expectRevert(Bounties.Answered.selector);
        b.report(intent, ENTRY_B);
        _warp(b.RESPOND_WINDOW());
        vm.prank(builder2);
        vm.expectRevert(Bounties.Answered.selector);
        b.report(intent, ENTRY_B);
        _warp(1); // past its window, as a silence burn reckons it
        _report(builder2, ENTRY_B);
        // Another intent is another report.
        vm.prank(builder2);
        b.report(keccak256("index elsewhere"), ENTRY_B);
    }

    /// A report made after the withdrawal was asked doesn't hold it up: front-running `withdraw` with a fresh report
    /// fails. One made before it still has to be answered.
    function test_aReportAfterTheAskDoesntHoldTheWithdrawal() public {
        uint256 id = _post(poster, 10 * K);
        uint256 before = _report(builder, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        _report(builder2, ENTRY_B); // the front-run
        vm.prank(poster);
        vm.expectRevert(Bounties.Unanswered.selector);
        b.withdraw(id);
        vm.prank(poster);
        b.decline(id, before);
        assertEq(b.unanswered(id), 1, "the late report still counts against the stake");
        vm.prank(poster);
        assertEq(b.withdraw(id), 10 * K);
    }

    // ─────────────────────────────────────────── S-1: a paid call pays something

    /// A line for nothing, or for less than the entry's fee, is no use of the route and releases nothing.
    function test_aLineForLessThanTheFeeNeverReleases() public {
        uint256 id = _post(poster, 100 * K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory zero = _payAmount(poster, POSTER_AGENT, ENTRY_A, 0);
        vm.expectRevert(Bounties.NotPaid.selector);
        _release(id, rid, zero);
        Paid memory dust = _payAmount(poster, POSTER_AGENT, ENTRY_A, _price() - 1);
        vm.expectRevert(Bounties.NotPaid.selector);
        _release(id, rid, dust);
        _release(id, rid, _payAmount(poster, POSTER_AGENT, ENTRY_A, _price()));
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    // ─────────────────────────────────────────── helpers

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s_) = vm.sign(pk, digest);
        return abi.encodePacked(r, s_, v);
    }

}
