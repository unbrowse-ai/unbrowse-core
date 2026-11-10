// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";

/// The attacks the 2026-11-02 audit found on the bounties (B-1, B-2, B-3, S-1), each built from its PoC's walk and
/// named for the property that now stops it under spec §84: the release is the poster's own named call.
contract BountiesAttacksTest is BountiesBase {
    function test_self_funded_bounty_release_never_gets_earned_weight() public {
        uint256 amount = 10 * K;
        uint256 id = _post(builder, amount);
        uint256 rid = _report(builder, id, ENTRY_A);
        (uint256 weightBefore,,) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeBefore,,) = st.stakeOf(ROUTE_A, builder);

        _release(id, rid, ENTRY_A);

        (uint256 weightAfter,, uint256 multBps) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeAfter,,) = st.stakeOf(ROUTE_A, builder);
        uint256 builderShare = amount * 40 / 100;
        uint256 posterShare = amount / 2;
        uint256 otherEarnedStake = stakeAfter - stakeBefore - builderShare - posterShare;
        uint256 expectedWeight = builderShare + posterShare + otherEarnedStake * multBps / 10_000;
        assertApproxEqAbs(weightAfter - weightBefore, expectedWeight, 4, "self-funded builder share is weighted one to one");
    }

    /// R6.38, spec §93: a bounty adds no paid use to its route, so the builder's part weighs its UNB even when the chain
    /// sees poster and builder as two parties. A self-dealer posting from a wallet it never linked to its builder gains
    /// no weight above par; only the named call's own counting line, which paid the entry, is staked early.
    function test_a_bounty_from_a_wallet_the_chain_cannot_link_builds_at_par() public {
        assertTrue(s.controllerOf(poster) != s.controllerOf(builder), "two parties as far as the chain can tell");
        uint256 amount = 10 * K;
        uint256 id = _post(poster, amount);
        uint256 rid = _report(builder, id, ENTRY_A);
        (uint256 weightBefore,,) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeBefore,,) = st.stakeOf(ROUTE_A, builder);
        _release(id, rid, ENTRY_A);
        (uint256 weightAfter,, uint256 multBps) = st.weightOf(ROUTE_A, builder);
        (uint256 stakeAfter,,) = st.stakeOf(ROUTE_A, builder);
        uint256 builderShare = amount * 40 / 100;
        uint256 lineStake = stakeAfter - stakeBefore - builderShare;
        assertGt(multBps, 10_000, "the route still weighs a counting line's stake early");
        assertApproxEqAbs(
            weightAfter - weightBefore, builderShare + lineStake * multBps / 10_000, 4, "the builder's part at par"
        );
    }

    /// A released stake is reopened only by its poster. Otherwise its builder could delist the entry, reopen the stake,
    /// report from a second wallet and wait out the respond window to burn the whole stake while the poster thought it
    /// settled. Here nobody else can reopen it, so no report can be filed on it and silence burns nothing.
    function test_only_the_poster_reopens_a_released_stake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertTrue(b.failureOf(id) != Bounties.Failure.None, "the route failed");
        vm.prank(builder);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.reopen(id);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.reopen(id);
        vm.prank(builder2);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.report(id, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released), "it stays released");
        assertEq(_staked(ROUTE_A, poster), 5 * K, "and staked where the poster put it");
        _reopen(id);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open), "the poster may");
    }

    /// A builder that once signed for the poster as its agent key is the poster's party for good: revoking the key before
    /// the named call doesn't turn the poster's own UNB into earned stake. Its part weighs one to one.
    function test_a_revoked_key_of_the_poster_still_builds_at_par() public {
        vm.prank(poster);
        s.authorizeAgent(builder2, 1_000 ether, 0);
        _pay(poster, _ownerKeys[builder2], ENTRY_A);
        vm.prank(poster);
        s.revokeAgent(builder2);
        assertFalse(s.linked(poster, builder2), "no longer linked");
        assertEq(s.controllerOf(builder2), poster, "still the poster's party");

        uint256 amount = 10 * K;
        uint256 id = _post(poster, amount);
        uint256 rid = _report(builder2, id, ENTRY_B);
        (uint256 weightBefore,,) = st.weightOf(ROUTE_B, builder2);
        (uint256 stakeBefore,,) = st.stakeOf(ROUTE_B, builder2);
        _release(id, rid, ENTRY_B);
        (uint256 weightAfter,, uint256 multBps) = st.weightOf(ROUTE_B, builder2);
        (uint256 stakeAfter,,) = st.stakeOf(ROUTE_B, builder2);
        uint256 builderShare = amount * 40 / 100;
        uint256 otherEarnedStake = stakeAfter - stakeBefore - builderShare;
        assertGt(multBps, 10_000, "the route still weighs earned stake early");
        assertApproxEqAbs(
            weightAfter - weightBefore, builderShare + otherEarnedStake * multBps / 10_000, 4, "the builder's part at par"
        );
    }

    /// A fraud proof against the poster takes its bounty stake with the rest of its bond. What it stakes on the route
    /// after rejoining is ordinary stake: no bounty record of the old generation shelters it, and a reopen can't pull it
    /// off the route uncooled.
    function test_bounty_stake_does_not_survive_its_owners_conviction() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        assertEq(st.bountyStakeOf(ROUTE_A, poster), 5 * K);
        vm.prank(address(st.court()));
        st.forfeitLeak(poster, ROUTE_A, ENTRY_A);
        _list(poster, _id("poster-own"), "poster.example"); // it lists again, and so rejoins
        _unb(poster, 2 * K);
        vm.prank(poster);
        st.stakeOn(ROUTE_A, 2 * K);
        assertEq(st.bountyStakeOf(ROUTE_A, poster), 0, "the convicted generation's bounty stake is gone");
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _reopen(id);
        assertEq(_staked(ROUTE_A, poster), 2 * K, "the new stake stays on the route");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Withdrawn), "nothing came back");
    }

    // ─────────────────────────────────────────── B-1: a release is the poster's named call, bound to one report

    /// A builder reports an entry that never answered the intent and the poster declines it. The poster later pays
    /// that entry for a job of its own, even naming the declined report: the line is claimed and paid as an ordinary
    /// call, and nothing is released. A declined report can never be named (R8.31).
    function test_aDeclinedReportIsNeverReleased() public {
        uint256 id = _post(poster, 100 * K);
        uint256 rid = _report(builder2, id, ENTRY_B);
        vm.prank(poster);
        b.decline(rid);
        _warp(3);
        _pay(poster, POSTER_AGENT, ENTRY_B);
        uint256 vest = s.vestingOf(builder2);
        _namedCall(poster, POSTER_AGENT, ENTRY_B, id, rid);
        assertGt(s.vestingOf(builder2), vest, "the line is still paid");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Declined), "a decline is final");
        assertEq(b.openOn(intent), 100 * K, "nothing paid to the builder");
        // The same holds for a report declined in a batch.
        uint256 rid2 = _report(builder2, id, ENTRY_B);
        vm.prank(poster);
        b.declineThrough(id, rid2);
        _namedCall(poster, POSTER_AGENT, ENTRY_B, id, rid2);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    /// One routine call to an entry its builder reported against many stakes releases none of them: a release names
    /// one stake and one report, and the call names none. Naming one releases that one only.
    function test_aPaidCallAloneReleasesNothing() public {
        string[3] memory texts = ["index a.example", "index b.example", "index c.example"];
        uint256[3] memory ids;
        uint256[3] memory rids;
        _unb(poster, 30 * K);
        for (uint256 i; i < 3; ++i) {
            vm.prank(poster);
            ids[i] = b.post(texts[i], 10 * K);
            rids[i] = _report(builder2, ids[i], ENTRY_B);
        }
        _pay(poster, POSTER_AGENT, ENTRY_B);
        for (uint256 i; i < 3; ++i) {
            assertEq(uint8(b.bountyOf(ids[i]).state), uint8(Bounties.State.Open));
        }
        _namedCall(poster, POSTER_AGENT, ENTRY_B, ids[1], rids[1]);
        assertEq(uint8(b.bountyOf(ids[0]).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.bountyOf(ids[1]).state), uint8(Bounties.State.Released));
        assertEq(uint8(b.bountyOf(ids[2]).state), uint8(Bounties.State.Open));
    }

    /// Nobody but the poster's own key can put a naming on the poster's line: a claimer can't add, change or strip it
    /// (the voucher's signature covers the line), and a line signed by another wallet's key, naming the poster's stake,
    /// releases nothing.
    function test_onlyThePostersSignedLineNamesItsStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        Paid memory plain = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, 0);
        LeanSettlement.Line memory added = plain.line;
        added.bounty = b.naming(id, rid);
        vm.prank(builder);
        vm.expectRevert(LeanSettlement.BadProof.selector);
        _claimLine(plain, added);
        // The builder signs the poster's voucher with its own key: refused.
        Paid memory forged = _sign(poster, uint256(keccak256("builder-agent")), ENTRY_A, _price(), true, b.naming(id, rid));
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        _claim(forged);
        // Its own line naming the poster's stake is paid and releases nothing.
        _namedCall(builder, _agentOf[builder], ENTRY_A, id, rid);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    // ─────────────────────────────────────────── B-2: a failed builder and route are never paid again on the stake

    /// The builder delists its released entry, anyone reopens, the builder relists, and the poster names the entry
    /// again: the old report is void, and a fresh report from the same builder on the same route is refused.
    function test_aBuilderWhoseRouteFailedIsNeverPaidAgainOnThatStake() public {
        uint256 id = _post(poster, 80 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _warp(1);
        _release(id, rid, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _reopen(id);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        _warp(1);
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Released), "its record stands");
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open), "the old report releases nothing");
        vm.prank(builder);
        vm.expectRevert(Bounties.Failed.selector);
        b.report(id, ENTRY_A);
        assertEq(b.bountyOf(id).amount, 40 * K, "the poster keeps what came back");
        // Another builder's route is paid as any re-release.
        uint256 other = _report(builder2, id, ENTRY_B);
        _release(id, other, ENTRY_B);
        assertEq(b.bountyOf(id).builder, builder2);
    }

    // ─────────────────────────────────────────── B-3: report spam

    /// Twenty-five reports cost the poster one batch decline, not twenty-five, and a missed one can't be left behind.
    function test_oneDeclineAnswersEveryReportBeforeIt() public {
        uint256 id = _post(poster, 50 * K);
        uint256 first;
        uint256 last;
        for (uint256 i; i < 25; ++i) {
            last = _report(_spammer(i), id, _spamEntry(i));
            if (i == 0) first = last;
        }
        vm.prank(poster);
        b.declineThrough(id, last);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(last);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(last - 10);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(first);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    /// A batch decline on one stake declines that stake's reports only: the same builders' reports on another stake on
    /// the same intent still owe that stake's poster an answer.
    function test_aBatchDeclineOnOneStakeLeavesOtherStakesAlone() public {
        uint256 a = _post(poster, 50 * K);
        uint256 c = _post(stranger, 20 * K);
        uint256 lastOnA;
        uint256[] memory onC = new uint256[](10);
        for (uint256 i; i < 10; ++i) {
            lastOnA = _report(_spammer(i), a, _spamEntry(i));
            onC[i] = _report(_spammer(i), c, _spamEntry(i));
        }
        vm.prank(poster);
        b.declineThrough(a, lastOnA);
        for (uint256 i; i < 10; ++i) {
            assertEq(uint8(b.statusOf(onC[i])), uint8(Bounties.Status.Live), "the other stake's reports are live");
        }
        // Naming another stake's report in the batch is refused.
        vm.prank(poster);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.declineThrough(c, onC[9]);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(lastOnA);
        b.burnSilent(onC[3]);
        assertEq(uint8(b.bountyOf(a).state), uint8(Bounties.State.Open), "the answered stake stands");
        assertEq(uint8(b.bountyOf(c).state), uint8(Bounties.State.Burned), "the silent one burns");
    }

    /// A builder can't stack reports on one stake: a second is refused while its first is live, however long.
    function test_aBuilderHasOneLiveReportPerStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 other = _post(stranger, 10 * K);
        uint256 rid = _report(builder2, id, ENTRY_B);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.prank(builder2);
        vm.expectRevert(Bounties.LiveReport.selector);
        b.report(id, ENTRY_B);
        // Another stake on the intent is another report.
        _report(builder2, other, ENTRY_B);
        vm.prank(poster);
        b.decline(rid);
        _report(builder2, id, ENTRY_B);
    }

    /// A report filed after the withdrawal was asked doesn't hold it up: front-running `withdraw` with a fresh report
    /// fails. One filed before it still has to be answered.
    function test_aReportAfterTheAskDoesntHoldTheWithdrawal() public {
        uint256 id = _post(poster, 10 * K);
        uint256 before = _report(builder, id, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        uint256 late = _report(builder2, id, ENTRY_B); // the front-run
        vm.prank(poster);
        vm.expectRevert(Bounties.Unanswered.selector);
        b.withdraw(id);
        vm.prank(poster);
        b.declineThrough(id, before);
        assertEq(uint8(b.statusOf(late)), uint8(Bounties.Status.Live), "the late report is still live");
        vm.prank(poster);
        assertEq(b.withdraw(id), 10 * K);
    }

    /// A report filed after the ask never burns the stake, however long it is left: the poster that wants out can't be
    /// held in by new reports (R8.6, §84 item C.4).
    function test_aLateReportNeverBurns() public {
        uint256 id = _post(poster, 10 * K);
        vm.prank(poster);
        b.requestWithdraw(id);
        uint256 late = _report(builder, id, ENTRY_A);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.NotReported.selector);
        b.burnSilent(late);
        vm.prank(poster);
        assertEq(b.withdraw(id), 10 * K);
    }

    // ─────────────────────────────────────────── S-1: only a line that counts releases

    /// A named line for nothing, or for less than the entry's fee, counts for nothing (R4.33): it is claimed and paid
    /// as it says, and releases nothing. One at the fee releases.
    function test_aLineForLessThanTheFeeNeverReleases() public {
        uint256 id = _post(poster, 100 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint256 n = b.naming(id, rid);
        _claim(_sign(poster, POSTER_AGENT, ENTRY_A, 0, true, n));
        _claim(_sign(poster, POSTER_AGENT, ENTRY_A, _price() - 1, true, n));
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live), "and answers nothing");
        _claim(_sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, n));
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    // ─────────────────────────────────────────── helpers

    function _spammer(uint256 i) internal returns (address w) {
        w = makeAddr(string.concat("spam-", vm.toString(i)));
        if (_ownerKeys[w] == 0) {
            _ownerKeys[w] = uint256(keccak256(bytes(string.concat("spam-", vm.toString(i)))));
            _list(w, _spamEntry(i), string.concat("spam", vm.toString(i), ".example"));
        }
    }

    function _spamEntry(uint256 i) internal returns (bytes32) {
        return _id(string.concat("spam-entry-", vm.toString(i)));
    }
}
