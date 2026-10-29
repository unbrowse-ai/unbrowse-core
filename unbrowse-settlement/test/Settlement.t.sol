// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Base} from "./utils/Base.sol";
import {Settlement} from "../src/Settlement.sol";

contract SettlementTest is Base {
    address contributor = makeAddr("contributor");
    address siteOwner = makeAddr("siteOwner");
    address operator = makeAddr("operator");
    bytes32 domain = keccak256("shop.example");

    // ─────────────────────────────────────────── vouchers

    function _postOne(uint64 epoch, uint256 cumulative) internal returns (uint256 redeemed) {
        Settlement.Voucher memory v = _voucher(agent1, payer1, epoch, cumulative);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        uint256 before = s.credits(payer1);
        vm.prank(poster);
        s.redeemVouchers(epoch, vs, sigs);
        redeemed = before - s.credits(payer1);
    }

    /// @dev Builds the roots before pranking: their leaf helpers are calls that would use up the prank.
    function _postRoots0(uint256 redeemed, address owner) internal {
        Settlement.Roots memory r = _simpleRoots(redeemed, contributor, domain, owner, operator);
        vm.prank(poster);
        s.postRoots(0, r);
    }

    function test_voucher_redeemsCumulative() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(1);
        assertEq(_postOne(0, 7 ether), 7 ether);
    }

    function test_voucher_limitedByCap() public {
        _authorize(payer1, agent1, 3 ether);
        _warpToEpoch(1);
        assertEq(_postOne(0, 7 ether), 3 ether);
    }

    function test_voucher_limitedByCredits() public {
        _authorize(payer1, agent1, 5_000 ether);
        _warpToEpoch(1);
        assertEq(_postOne(0, 2_000 ether), 1_000 ether);
    }

    function test_voucher_capIsLifetime() public {
        _authorize(payer1, agent1, 10 ether);
        _warpToEpoch(1);
        _postOne(0, 6 ether);
        _postRoots0(6 ether, siteOwner);
        _warpToEpoch(2);
        assertEq(_postOne(1, 6 ether), 4 ether);
    }

    function test_voucher_rejectsWrongSigner() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(1);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 0, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent2Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.BadSignature.selector);
        s.redeemVouchers(0, vs, sigs);
    }

    function test_voucher_rejectsTamperedAmount() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(1);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 0, 1 ether);
        bytes memory sig = _sign(agent1Pk, v);
        v.cumulative = 50 ether;
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, sig);
        vm.prank(poster);
        vm.expectRevert(Settlement.BadSignature.selector);
        s.redeemVouchers(0, vs, sigs);
    }

    function test_voucher_rejectsReplayInSameEpoch() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(1);
        _postOne(0, 1 ether);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 0, 2 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.DuplicateAgent.selector);
        s.redeemVouchers(0, vs, sigs);
    }

    function test_voucher_rejectsOtherEpoch() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(2);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 0, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.WrongEpoch.selector);
        s.redeemVouchers(1, vs, sigs);
    }

    function test_voucher_onlyRedeemableInFollowingEpoch() public {
        _authorize(payer1, agent1, 100 ether);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 0, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.startPrank(poster);
        vm.expectRevert(Settlement.VoucherWindowClosed.selector); // epoch 0 still open
        s.redeemVouchers(0, vs, sigs);
        _warpToEpoch(2);
        vm.expectRevert(Settlement.VoucherWindowClosed.selector); // too late
        s.redeemVouchers(0, vs, sigs);
        vm.stopPrank();
    }

    function test_voucher_rejectsWalletMismatch() public {
        _authorize(payer1, agent1, 100 ether);
        _warpToEpoch(1);
        Settlement.Voucher memory v = _voucher(agent1, payer2, 0, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.AgentNotValid.selector);
        s.redeemVouchers(0, vs, sigs);
    }

    function test_voucher_onlyPoster() public {
        Settlement.Voucher[] memory vs;
        bytes[] memory sigs;
        vm.expectRevert(Settlement.Unauthorized.selector);
        s.redeemVouchers(0, vs, sigs);
    }

    // ─────────────────────────────────────────── agents

    function test_agent_cannotBeBoundByAnotherWallet() public {
        _authorize(payer1, agent1, 1 ether);
        vm.prank(payer2);
        vm.expectRevert(Settlement.AgentBoundToOtherWallet.selector);
        s.authorizeAgent(agent1, 1 ether, type(uint64).max, "");
    }

    /// A key binds to a wallet only with the key's own signature naming that wallet.
    function test_agent_bindsOnlyWithItsOwnConsent() public {
        bytes memory forPayer1 = _consent(agent1Pk, payer1);
        bytes memory otherKey = _consent(agent2Pk, payer2);
        vm.startPrank(payer2);
        vm.expectRevert(Settlement.BadSignature.selector);
        s.authorizeAgent(agent1, 0, 0, "");
        vm.expectRevert(Settlement.BadSignature.selector);
        s.authorizeAgent(agent1, 0, 0, forPayer1); // consent given to another wallet
        vm.expectRevert(Settlement.BadSignature.selector);
        s.authorizeAgent(agent1, 0, 0, otherKey); // another key's consent
        vm.stopPrank();
        (address wallet,,,,) = s.agents(agent1);
        assertEq(wallet, address(0));

        vm.prank(payer1);
        s.authorizeAgent(agent1, 100 ether, type(uint64).max, forPayer1);
        (wallet,,,,) = s.agents(agent1);
        assertEq(wallet, payer1);
    }

    function test_agent_capOnlyIncreasesWhileActive() public {
        _authorize(payer1, agent1, 5 ether);
        vm.prank(payer1);
        vm.expectRevert(Settlement.CapCanOnlyIncrease.selector);
        s.authorizeAgent(agent1, 1 ether, type(uint64).max, "");
    }

    function test_agent_cannotCutCurrentEpoch() public {
        _authorize(payer1, agent1, 5 ether);
        vm.prank(payer1);
        vm.expectRevert(Settlement.CannotShortenCurrentEpoch.selector);
        s.authorizeAgent(agent1, 5 ether, uint64(block.timestamp + 1), "");
    }

    function test_agent_revokeHonoursCurrentEpochOnly() public {
        _authorize(payer1, agent1, 100 ether);
        vm.prank(payer1);
        s.revokeAgent(agent1);
        // this epoch's voucher still redeems
        _warpToEpoch(1);
        assertEq(_postOne(0, 2 ether), 2 ether);
        _postRoots0(2 ether, siteOwner);
        // next epoch's does not
        _warpToEpoch(2);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 1, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.AgentNotValid.selector);
        s.redeemVouchers(1, vs, sigs);
    }

    function test_agent_reauthorizeWaitsForSettlement() public {
        _authorize(payer1, agent1, 100 ether);
        vm.prank(payer1);
        s.revokeAgent(agent1); // valid through epoch 0
        _warpToEpoch(1); // epoch 0's vouchers redeem now
        vm.prank(payer1);
        vm.expectRevert(Settlement.AgentStillSettling.selector);
        s.authorizeAgent(agent1, 100 ether, type(uint64).max, "");
        _warpToEpoch(2);
        vm.prank(payer1);
        s.authorizeAgent(agent1, 100 ether, type(uint64).max, "");
        // vouchers for epoch 1, when it was revoked, do not redeem
        Settlement.Voucher memory v = _voucher(agent1, payer1, 1, 1 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        vm.prank(poster);
        vm.expectRevert(Settlement.AgentNotValid.selector);
        s.redeemVouchers(1, vs, sigs);
    }

    // ─────────────────────────────────────────── withdrawals

    function test_withdraw_waitsTwoEpochs() public {
        vm.startPrank(payer1);
        s.requestWithdraw(400 ether);
        assertEq(s.spendable(payer1), 600 ether);
        vm.expectRevert(Settlement.NotWithdrawable.selector);
        s.withdraw();
        vm.stopPrank();
        _warpToEpoch(1);
        vm.prank(payer1);
        vm.expectRevert(Settlement.NotWithdrawable.selector);
        s.withdraw();
        _warpToEpoch(2);
        vm.prank(payer1);
        s.withdraw();
        assertEq(unb.balanceOf(payer1), 400 ether);
        assertEq(s.credits(payer1), 600 ether);
    }

    function test_withdraw_signedVouchersPaidFirst() public {
        _authorize(payer1, agent1, 2_000 ether);
        vm.prank(payer1);
        s.requestWithdraw(1_000 ether);
        _warpToEpoch(1);
        _postOne(0, 300 ether);
        _warpToEpoch(2);
        vm.prank(payer1);
        s.withdraw();
        assertEq(unb.balanceOf(payer1), 700 ether);
    }

    // ─────────────────────────────────────────── roots

    function _redeemed(uint256 amount) internal {
        _authorize(payer1, agent1, 1_000 ether);
        _warpToEpoch(1);
        _postOne(0, amount);
    }

    function test_roots_mustConserve() public {
        _redeemed(10 ether);
        Settlement.Roots memory r = _simpleRoots(10 ether, contributor, domain, siteOwner, operator);
        r.contributorTotal += 1;
        vm.prank(poster);
        vm.expectRevert(Settlement.NotConserved.selector);
        s.postRoots(0, r);
    }

    function test_roots_networkCappedAtTenPercent() public {
        _redeemed(10 ether);
        Settlement.Roots memory r = _simpleRoots(10 ether, contributor, domain, siteOwner, operator);
        r.networkTotal += 1;
        r.contributorTotal -= 1;
        vm.prank(poster);
        vm.expectRevert(Settlement.NetworkCapExceeded.selector);
        s.postRoots(0, r);
    }

    function test_roots_websiteCappedAtThirtyPercent() public {
        _redeemed(10 ether);
        Settlement.Roots memory r = _simpleRoots(10 ether, contributor, domain, siteOwner, operator);
        r.domainTotal += 1;
        r.contributorTotal -= 1;
        vm.prank(poster);
        vm.expectRevert(Settlement.WebsiteShareExceeded.selector);
        s.postRoots(0, r);
    }

    function test_roots_notBeforeEpochCloses() public {
        Settlement.Roots memory r;
        vm.prank(poster);
        vm.expectRevert(Settlement.EpochNotClosed.selector);
        s.postRoots(0, r);
    }

    function test_roots_postedOnce() public {
        _redeemed(10 ether);
        Settlement.Roots memory r = _simpleRoots(10 ether, contributor, domain, siteOwner, operator);
        vm.startPrank(poster);
        s.postRoots(0, r);
        vm.expectRevert(Settlement.RootsAlreadyPosted.selector);
        s.postRoots(0, r);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────── council and claims

    function _postedEpoch0(uint256 amount) internal returns (Settlement.Roots memory r) {
        _redeemed(amount);
        r = _simpleRoots(amount, contributor, domain, siteOwner, operator);
        vm.prank(poster);
        s.postRoots(0, r);
    }

    function test_claims_needCouncilAndWindow() public {
        Settlement.Roots memory r = _postedEpoch0(10 ether);
        vm.prank(contributor);
        vm.expectRevert(Settlement.ClaimsNotOpen.selector);
        s.claim(0, r.contributorTotal, _empty());

        vm.warp(block.timestamp + WINDOW); // window passed, no co-signature
        vm.prank(contributor);
        vm.expectRevert(Settlement.ClaimsNotOpen.selector);
        s.claim(0, r.contributorTotal, _empty());

        vm.prank(council);
        s.approveEpoch(0);
        vm.prank(contributor);
        s.claim(0, r.contributorTotal, _empty());
        assertEq(unb.balanceOf(contributor), r.contributorTotal / 4);
    }

    function test_claim_vestsLinearlyOver90Days() public {
        Settlement.Roots memory r = _postedEpoch0(40 ether); // contributor total 24
        _openClaims(0);
        vm.prank(contributor);
        s.claim(0, r.contributorTotal, _empty());
        assertEq(unb.balanceOf(contributor), 6 ether);

        vm.warp(s.epochEnd(0) + 45 days);
        vm.prank(contributor);
        s.release(0);
        assertEq(unb.balanceOf(contributor), 6 ether + 9 ether);

        vm.warp(s.epochEnd(0) + 200 days);
        vm.prank(contributor);
        s.release(0);
        assertEq(unb.balanceOf(contributor), 24 ether);

        vm.prank(contributor);
        vm.expectRevert(Settlement.NothingToRelease.selector);
        s.release(0);
    }

    function test_claim_onceAndOnlyWithProof() public {
        Settlement.Roots memory r = _postedEpoch0(10 ether);
        _openClaims(0);
        vm.prank(contributor);
        vm.expectRevert(Settlement.InvalidProof.selector);
        s.claim(0, r.contributorTotal + 1, _empty());
        vm.startPrank(contributor);
        s.claim(0, r.contributorTotal, _empty());
        vm.expectRevert(Settlement.AlreadyClaimed.selector);
        s.claim(0, r.contributorTotal, _empty());
        vm.stopPrank();
    }

    function test_void_thenRepost() public {
        Settlement.Roots memory r = _postedEpoch0(10 ether);
        vm.prank(address(0xBEEF));
        s.challenge(0, "contributor root misattributes call 7");
        vm.prank(council);
        s.voidEpoch(0);
        assertEq(s.escrowAccrued(), 0);

        address rightful = makeAddr("rightful");
        Settlement.Roots memory fixed_ = _simpleRoots(10 ether, rightful, domain, siteOwner, operator);
        vm.prank(poster);
        s.repostRoots(0, fixed_);
        _openClaims(0);
        vm.prank(contributor);
        vm.expectRevert(Settlement.InvalidProof.selector);
        s.claim(0, r.contributorTotal, _empty());
        vm.prank(rightful);
        s.claim(0, fixed_.contributorTotal, _empty());
    }

    function test_void_notAfterClaimsOpen() public {
        _postedEpoch0(10 ether);
        _openClaims(0);
        vm.prank(council);
        vm.expectRevert(Settlement.ClaimsAlreadyOpen.selector);
        s.voidEpoch(0);
    }

    function test_network_claimsCappedByEpochTotal() public {
        Settlement.Roots memory r = _postedEpoch0(10 ether);
        _openClaims(0);
        s.claimNetwork(0, operator, "operator", r.networkTotal, _empty());
        assertEq(unb.balanceOf(operator), 1 ether);
        vm.expectRevert(Settlement.AlreadyClaimed.selector);
        s.claimNetwork(0, operator, "operator", r.networkTotal, _empty());
    }

    // ─────────────────────────────────────────── escrow

    function test_escrow_cumulativeAcrossEpochs() public {
        // epoch 0: domain accrues 3, unclaimed owner
        _authorize(payer1, agent1, 1_000 ether);
        _warpToEpoch(1);
        _postOne(0, 10 ether);
        _postRoots0(10 ether, address(0));
        // epoch 1: accrues 6 more, owner now bound; leaf carries the cumulative 9
        _warpToEpoch(2);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 1, 20 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        Settlement.Roots memory r1 = _simpleRoots(20 ether, contributor, domain, siteOwner, operator);
        r1.domainRoot = s.domainLeaf(domain, siteOwner, 9 ether);
        vm.prank(poster);
        s.postEpoch(1, vs, sigs, r1);
        vm.startPrank(council);
        s.approveEpoch(0);
        s.approveEpoch(1);
        vm.stopPrank();
        vm.warp(block.timestamp + WINDOW);

        vm.expectRevert(Settlement.ZeroAddress.selector);
        s.claimEscrow(0, domain, address(0), 3 ether, _empty());
        s.claimEscrow(1, domain, siteOwner, 9 ether, _empty());
        assertEq(unb.balanceOf(siteOwner), 9 ether);
        vm.expectRevert(Settlement.NothingToClaim.selector);
        s.claimEscrow(1, domain, siteOwner, 9 ether, _empty());
    }

    /// A later epoch's cumulative leaf can't pay out an earlier epoch's accrual before that epoch
    /// opens, so voiding it still means something, and its corrected leaf still pays.
    function test_escrow_neverPaysAnUnopenedEpochsAccrual() public {
        _authorize(payer1, agent1, 1_000 ether);
        _warpToEpoch(1);
        _postOne(0, 10 ether);
        _postRoots0(10 ether, address(0)); // 3 to the domain, not approved
        _warpToEpoch(2);
        Settlement.Voucher memory v = _voucher(agent1, payer1, 1, 20 ether);
        (Settlement.Voucher[] memory vs, bytes[] memory sigs) = _one(v, _sign(agent1Pk, v));
        Settlement.Roots memory r1 = _simpleRoots(20 ether, contributor, domain, siteOwner, operator);
        r1.domainRoot = s.domainLeaf(domain, siteOwner, 9 ether); // folds in epoch 0's 3
        vm.prank(poster);
        s.postEpoch(1, vs, sigs, r1);
        _openClaims(1);

        vm.expectRevert(Settlement.EarlierEpochUnsettled.selector);
        s.claimEscrow(1, domain, siteOwner, 9 ether, _empty());

        vm.prank(council);
        s.voidEpoch(0);
        bytes32 domain2 = keccak256("news.example");
        address owner2 = makeAddr("owner2");
        Settlement.Roots memory fixed_ = _simpleRoots(10 ether, contributor, domain2, owner2, operator);
        vm.prank(poster);
        s.repostRoots(0, fixed_);
        _openClaims(0);

        s.claimEscrow(0, domain2, owner2, 3 ether, _empty());
        assertEq(unb.balanceOf(owner2), 3 ether);
        assertEq(s.escrowSettledBefore(), 1);
        // Epoch 1's leaf still says 9, but only 6 settled accrual is left to back it.
        vm.expectRevert(Settlement.ExceedsEpochTotal.selector);
        s.claimEscrow(1, domain, siteOwner, 9 ether, _empty());
        assertEq(s.escrowSettledBefore(), 1, "a reverted claim moves nothing");
        vm.prank(council);
        vm.expectRevert(Settlement.ClaimsAlreadyOpen.selector);
        s.voidEpoch(0);
    }

    // ─────────────────────────────────────────── clawbacks and disputes

    function _clawbackEpoch1(Settlement.ClawbackLeaf memory leaf) internal {
        // epoch 1 carries no vouchers, only the clawback
        _warpToEpoch(2);
        Settlement.Roots memory r1;
        r1.clawbackRoot = s.clawbackLeaf(leaf.account, leaf.sourceEpoch, leaf.amount, leaf.refundWallet);
        vm.prank(poster);
        s.postRoots(1, r1);
        _openClaims(1);
    }

    function test_clawback_takesUnvestedAndRefundsPayer() public {
        Settlement.Roots memory r = _postedEpoch0(40 ether); // contributor total 24
        _openClaims(0);
        vm.prank(contributor);
        s.claim(0, r.contributorTotal, _empty()); // 6 now, 18 vesting from end of epoch 0

        Settlement.ClawbackLeaf memory leaf = Settlement.ClawbackLeaf(contributor, 0, 100 ether, payer1);
        _clawbackEpoch1(leaf);
        uint256 unvestedBefore = s.unvested(contributor, 0);
        uint256 creditsBefore = s.credits(payer1);
        s.applyClawback(1, leaf, _empty(), _noSource());
        assertEq(s.credits(payer1) - creditsBefore, unvestedBefore, "refund equals unvested taken");
        assertEq(s.unvested(contributor, 0), 0);

        vm.warp(block.timestamp + 365 days);
        vm.prank(contributor);
        s.release(0);
        assertEq(unb.balanceOf(contributor), 24 ether - unvestedBefore, "clawed tail never vests");

        vm.expectRevert(Settlement.AlreadyClaimed.selector);
        s.applyClawback(1, leaf, _empty(), _noSource());
    }

    function test_clawback_claimsOnBehalfWhenUnclaimed() public {
        Settlement.Roots memory r = _postedEpoch0(40 ether);
        _openClaims(0);
        Settlement.ClawbackLeaf memory leaf = Settlement.ClawbackLeaf(contributor, 0, 5 ether, payer2);
        _clawbackEpoch1(leaf);
        s.applyClawback(1, leaf, _empty(), Settlement.SourceClaim(r.contributorTotal, _empty()));
        assertTrue(s.claimed(0, contributor));
        assertEq(unb.balanceOf(contributor), 6 ether, "contributor still got its first quarter");
        assertEq(s.credits(payer2), 1_000 ether + 5 ether);
    }

    function test_dispute_callerRight_refundAndBondBack() public {
        Settlement.Roots memory r = _postedEpoch0(40 ether);
        _fund(payer1, 1 ether);
        vm.prank(payer1);
        uint256 id = s.dispute(0, keccak256("call-42"), 1 ether);
        _openClaims(0);
        vm.prank(contributor);
        s.claim(0, r.contributorTotal, _empty());

        uint256 creditsBefore = s.credits(payer1);
        vm.prank(arbiter);
        s.resolveDispute(id, true, contributor, 0, 2 ether, _noSource());
        assertEq(s.credits(payer1) - creditsBefore, 2 ether);
        assertEq(unb.balanceOf(payer1), 1 ether, "bond returned");
    }

    function test_dispute_callerWrong_bondToContributor() public {
        _postedEpoch0(40 ether);
        _fund(payer1, 1 ether);
        vm.prank(payer1);
        uint256 id = s.dispute(0, keccak256("call-42"), 1 ether);
        vm.prank(arbiter);
        s.resolveDispute(id, false, contributor, 0, 0, _noSource());
        assertEq(unb.balanceOf(contributor), 1 ether);
        vm.prank(arbiter);
        vm.expectRevert(Settlement.AlreadyResolved.selector);
        s.resolveDispute(id, false, contributor, 0, 0, _noSource());
    }

    function test_dispute_onlyWithinWindow() public {
        _postedEpoch0(40 ether);
        vm.warp(block.timestamp + WINDOW);
        _fund(payer1, 1 ether);
        vm.prank(payer1);
        vm.expectRevert(Settlement.ChallengeWindowClosed.selector);
        s.dispute(0, keccak256("call-42"), 1 ether);
    }

    // ─────────────────────────────────────────── skills

    bytes32 readRoute = keccak256("GET /search");
    bytes32 writeRoute = keccak256("POST /checkout");

    function _routes(bytes32 a) internal pure returns (bytes32[] memory r) {
        r = new bytes32[](1);
        r[0] = a;
    }

    function _setSkillBond(uint256 bond) internal {
        vm.prank(admin);
        s.proposeChange(Settlement.Param.SkillBond, bond);
        vm.warp(block.timestamp + 7 days);
        s.executeChange(Settlement.Param.SkillBond);
    }

    function test_skill_readOnlyNeedsNoBond() public {
        vm.prank(payer1);
        s.publishSkill("search-shoes", _routes(readRoute), keccak256("desc"), 0);
        (address author,,,,,) = s.skills("search-shoes");
        assertEq(author, payer1);
    }

    function test_skill_writeNeedsBond() public {
        _setSkillBond(5 ether);
        vm.prank(poster);
        s.setStateChanging(_routes(writeRoute), true);
        vm.prank(payer1);
        vm.expectRevert(Settlement.BondTooSmall.selector);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 1 ether);

        _fund(payer1, 5 ether);
        vm.prank(payer1);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 5 ether);
        (,,, uint256 bond,,) = s.skills("buy-shoes");
        assertEq(bond, 5 ether);
    }

    function test_skill_challengeAtFault_forfeitsBond() public {
        _setSkillBond(5 ether);
        vm.prank(poster);
        s.setStateChanging(_routes(writeRoute), true);
        _fund(payer1, 5 ether);
        vm.prank(payer1);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 5 ether);

        address challenger = makeAddr("challenger");
        _fund(challenger, 1 ether);
        vm.prank(challenger);
        s.challengeSkill("buy-shoes", 1 ether);
        vm.prank(arbiter);
        s.resolveSkillChallenge("buy-shoes", challenger, true);
        assertEq(unb.balanceOf(challenger), 6 ether);
        (,,,,, bool delisted) = s.skills("buy-shoes");
        assertTrue(delisted);
    }

    /// An author's own wallet challenging first neither shuts out other challengers nor decides
    /// who takes the forfeited bond: the arbiter upholds the challenge it rules on.
    function test_skill_aChallengeNeverHoldsTheOnlySlot() public {
        _setSkillBond(5 ether);
        vm.prank(poster);
        s.setStateChanging(_routes(writeRoute), true);
        _fund(payer1, 5 ether);
        vm.prank(payer1);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 5 ether);

        address sock = makeAddr("sock");
        _fund(sock, 1);
        vm.prank(sock);
        s.challengeSkill("buy-shoes", 1);
        vm.prank(sock);
        vm.expectRevert(Settlement.ChallengeOpen.selector);
        s.challengeSkill("buy-shoes", 1);

        address challenger = makeAddr("challenger");
        _fund(challenger, 1 ether);
        vm.prank(challenger);
        s.challengeSkill("buy-shoes", 1 ether);
        assertEq(s.openSkillChallenges("buy-shoes"), 2);

        vm.startPrank(arbiter);
        s.resolveSkillChallenge("buy-shoes", challenger, true);
        assertEq(unb.balanceOf(challenger), 6 ether, "the upheld challenger takes the forfeit");
        s.resolveSkillChallenge("buy-shoes", sock, true);
        vm.stopPrank();
        assertEq(unb.balanceOf(sock), 1, "a later ruling finds nothing left to forfeit");
        assertEq(s.openSkillChallenges("buy-shoes"), 0);
    }

    /// The bond stays locked while any challenge is open, however many there are.
    function test_skill_bondLockedWhileAnyChallengeOpen() public {
        _setSkillBond(5 ether);
        vm.prank(poster);
        s.setStateChanging(_routes(writeRoute), true);
        _fund(payer1, 5 ether);
        vm.startPrank(payer1);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 5 ether);
        s.retireSkill("buy-shoes");
        vm.stopPrank();
        address a = makeAddr("a");
        address b = makeAddr("b");
        _fund(a, 1);
        _fund(b, 1);
        vm.prank(a);
        s.challengeSkill("buy-shoes", 1);
        vm.prank(b);
        s.challengeSkill("buy-shoes", 1);
        vm.warp(block.timestamp + WINDOW);
        vm.prank(arbiter);
        s.resolveSkillChallenge("buy-shoes", a, false);
        vm.prank(payer1);
        vm.expectRevert(Settlement.ChallengeOpen.selector);
        s.withdrawSkillBond("buy-shoes");
        vm.prank(arbiter);
        s.resolveSkillChallenge("buy-shoes", b, false);
        vm.prank(payer1);
        s.withdrawSkillBond("buy-shoes");
        assertEq(unb.balanceOf(payer1), 5 ether + 2);
    }

    function test_skill_challengeFails_bondToAuthor() public {
        vm.prank(payer1);
        s.publishSkill("search-shoes", _routes(readRoute), keccak256("desc"), 0);
        address challenger = makeAddr("challenger");
        _fund(challenger, 1 ether);
        vm.prank(challenger);
        s.challengeSkill("search-shoes", 1 ether);
        vm.prank(arbiter);
        s.resolveSkillChallenge("search-shoes", challenger, false);
        assertEq(unb.balanceOf(payer1), 1 ether);
    }

    function test_skill_retiredBondStaysChallengeable() public {
        _setSkillBond(5 ether);
        vm.prank(poster);
        s.setStateChanging(_routes(writeRoute), true);
        _fund(payer1, 5 ether);
        vm.startPrank(payer1);
        s.publishSkill("buy-shoes", _routes(writeRoute), keccak256("desc"), 5 ether);
        s.retireSkill("buy-shoes");
        vm.expectRevert(Settlement.BondLocked.selector);
        s.withdrawSkillBond("buy-shoes");
        vm.stopPrank();
        vm.warp(block.timestamp + WINDOW);
        vm.prank(payer1);
        s.withdrawSkillBond("buy-shoes");
        assertEq(unb.balanceOf(payer1), 5 ether);
    }

    // ─────────────────────────────────────────── timelock

    function test_timelock_posterChangeWaits() public {
        address newPoster = makeAddr("newPoster");
        vm.prank(admin);
        s.proposeChange(Settlement.Param.Poster, uint256(uint160(newPoster)));
        vm.expectRevert(Settlement.TimelockNotElapsed.selector);
        s.executeChange(Settlement.Param.Poster);
        vm.warp(block.timestamp + 7 days);
        s.executeChange(Settlement.Param.Poster);
        assertEq(s.poster(), newPoster);
    }

    function test_timelock_onlyAdminProposes() public {
        vm.expectRevert(Settlement.Unauthorized.selector);
        s.proposeChange(Settlement.Param.Poster, 1);
    }

    function test_timelock_challengeWindowBounded() public {
        vm.prank(admin);
        vm.expectRevert(Settlement.BadConfig.selector);
        s.proposeChange(Settlement.Param.ChallengeWindow, 30 days);
    }
}
