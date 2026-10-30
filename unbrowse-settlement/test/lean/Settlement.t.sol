// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {Merkle} from "../utils/Merkle.sol";

contract LeanSettlementTest is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant P_LIST = 1000 ether;
    uint256 constant P_HOLD = 100 ether;
    uint64 constant UNBOND = 2;

    UNB unb;
    LeanSettlement s;

    address payer = makeAddr("payer");
    address contributor = makeAddr("contributor");
    address contributor2 = makeAddr("contributor2");
    address holder1 = makeAddr("holder1");
    address holder2 = makeAddr("holder2");
    address holder3 = makeAddr("holder3");
    address siteOwner = makeAddr("siteOwner");
    address relayer = makeAddr("relayer");
    address platform = makeAddr("platform");
    address constant BURN = 0x000000000000000000000000000000000000dEaD;

    uint256 agentPk = 0xA11CE;
    uint256 otherPk = 0xB0B;
    address agent;
    address other;

    bytes32 constant ENTRY_A = keccak256("entry-a");
    bytes32 constant ENTRY_B = keccak256("entry-b");
    string constant DOMAIN = "shop.example";
    string constant DOMAIN_B = "news.example";

    uint64 e0;

    function setUp() public {
        vm.warp(1_790_000_000);
        unb = new UNB();
        s = new LeanSettlement(unb, EPOCH, P_LIST, P_HOLD, UNBOND, platform);
        agent = vm.addr(agentPk);
        other = vm.addr(otherPk);
        e0 = s.epoch();

        _deposit(payer, 1_000 ether);
        _pledge(contributor, P_LIST * 2);
        _pledge(contributor2, P_LIST);
        _pledge(holder1, P_HOLD);
        _pledge(holder2, P_HOLD);
        _pledge(holder3, P_HOLD);
        _list(contributor, ENTRY_A, DOMAIN, 1 ether);
        _list(contributor2, ENTRY_B, DOMAIN_B, 1 ether);
        _hold(holder1, ENTRY_A);
        _hold(holder2, ENTRY_A);
        _authorize(payer, agent, 100 ether, 0);
    }

    // ─────────────────────────────────────────── helpers

    function _fund(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(s), type(uint256).max);
    }

    function _deposit(address who, uint256 amount) internal {
        _fund(who, amount);
        vm.prank(who);
        s.deposit(amount);
    }

    function _pledge(address who, uint256 amount) internal {
        _fund(who, amount);
        vm.prank(who);
        s.pledge(amount);
    }

    function _list(address who, bytes32 id, string memory domain, uint256 fee) internal {
        vm.startPrank(who);
        s.setFee(fee);
        s.listEntry(id, domain, "a route");
        vm.stopPrank();
    }

    function _hold(address who, bytes32 id) internal {
        vm.prank(who);
        s.holdRoute(id);
    }

    function _authorize(address p, address a, uint256 cap, uint64 expiry) internal {
        vm.prank(p);
        s.authorizeAgent(a, cap, expiry);
    }

    function _warpEpochs(uint64 n) internal {
        vm.warp(block.timestamp + uint256(n) * EPOCH);
    }

    function _holders(address a, address b) internal pure returns (address[] memory h) {
        h = new address[](2);
        h[0] = a;
        h[1] = b;
    }

    function _noHolders() internal pure returns (address[] memory h) {
        h = new address[](0);
    }

    /// The test's three receipt lines: a passed line on A served by two holders, a failed
    /// line on A, and a passed line on B with no holders.
    function _lines() internal view returns (LeanSettlement.Line[] memory ls) {
        ls = new LeanSettlement.Line[](3);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, 10 ether, true, _holders(holder1, holder2));
        ls[1] = LeanSettlement.Line(1, ENTRY_A, 5 ether, false, _holders(holder1, holder2));
        ls[2] = LeanSettlement.Line(2, ENTRY_B, 7 ether, true, _noHolders());
    }

    /// The leaf, computed here independently of the contract.
    function _leaf(LeanSettlement.Line memory l) internal pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(abi.encode(l.index, l.entryId, l.amount, l.passed, keccak256(abi.encodePacked(l.holders))))
            )
        );
    }

    function _tree(LeanSettlement.Line[] memory ls) internal pure returns (bytes32[] memory leaves) {
        leaves = new bytes32[](ls.length);
        for (uint256 i; i < ls.length; ++i) {
            leaves[i] = _leaf(ls[i]);
        }
    }

    function _voucher(uint64 epoch_, uint256 cumulative, bytes32 root)
        internal
        view
        returns (LeanSettlement.Voucher memory)
    {
        return LeanSettlement.Voucher(payer, agent, epoch_, cumulative, root);
    }

    function _sign(uint256 pk, LeanSettlement.Voucher memory v) internal view returns (bytes memory) {
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        return abi.encodePacked(r, ss, sv);
    }

    struct Signed {
        LeanSettlement.Voucher v;
        bytes sig;
        LeanSettlement.Line[] lines;
        bytes32[] leaves;
    }

    /// A voucher over the three lines, signed by the agent, cumulative = 10 + 5 + 7.
    function _signed() internal view returns (Signed memory out) {
        out.lines = _lines();
        out.leaves = _tree(out.lines);
        out.v = _voucher(e0, 22 ether, Merkle.root(out.leaves));
        out.sig = _sign(agentPk, out.v);
    }

    /// The same voucher, for and signed by another key of the payer's.
    function _signedBy(address a, uint256 pk) internal view returns (Signed memory out) {
        out = _signed();
        out.v.agent = a;
        out.sig = _sign(pk, out.v);
    }

    function _claim(Signed memory x, uint256 i) internal {
        vm.prank(relayer);
        s.claim(x.v, x.sig, x.lines[i], Merkle.proof(x.leaves, i));
    }

    function _expectClaimRevert(Signed memory x, uint256 i, bytes4 err) internal {
        bytes32[] memory proof = Merkle.proof(x.leaves, i);
        vm.expectRevert(err);
        s.claim(x.v, x.sig, x.lines[i], proof);
    }

    // ─────────────────────────────────────────── token

    function test_unb_metadata_and_faucetOwnerOnly() public {
        assertEq(unb.name(), "Unbrowse Test UNB");
        assertEq(unb.symbol(), "UNB");
        assertEq(unb.decimals(), 18);
        vm.prank(payer);
        vm.expectRevert();
        unb.faucet(payer, 1);
    }

    // ─────────────────────────────────────────── deposits

    function test_deposit_withdraw_waitsTwoEpochs() public {
        vm.prank(payer);
        s.requestWithdraw(400 ether);
        (uint256 bal, uint256 pending, uint64 at) = s.account(payer);
        assertEq(bal, 1_000 ether);
        assertEq(pending, 400 ether);
        assertEq(at, e0 + 2);
        assertEq(s.spendable(payer), 600 ether);

        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();

        _warpEpochs(1);
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();

        _warpEpochs(1);
        vm.prank(payer);
        s.withdraw();
        assertEq(unb.balanceOf(payer), 400 ether);
        (bal, pending, at) = s.account(payer);
        assertEq(bal, 600 ether);
        assertEq(pending, 0);
        assertEq(s.spendable(payer), 600 ether);
    }

    function test_requestWithdraw_overSpendable_reverts() public {
        vm.startPrank(payer);
        s.requestWithdraw(800 ether);
        vm.expectRevert(LeanSettlement.InsufficientSpendable.selector);
        s.requestWithdraw(201 ether);
        vm.stopPrank();
    }

    function test_requestWithdraw_restartsDelay() public {
        vm.prank(payer);
        s.requestWithdraw(100 ether);
        _warpEpochs(1);
        vm.prank(payer);
        s.requestWithdraw(100 ether);
        (, uint256 pending, uint64 at) = s.account(payer);
        assertEq(pending, 200 ether);
        assertEq(at, e0 + 3);
    }

    function test_withdraw_nothingPending_reverts() public {
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.NothingPending.selector);
        s.withdraw();
    }

    /// Claims during the delay draw on the pending amount: the payer can't leave ahead of
    /// what its agent signed.
    function test_claimsDuringDelay_reducePendingWithdrawal() public {
        vm.prank(payer);
        s.requestWithdraw(1_000 ether);
        assertEq(s.spendable(payer), 0);
        Signed memory x = _signed();
        _claim(x, 0);
        (uint256 bal, uint256 pending,) = s.account(payer);
        assertEq(bal, 990 ether);
        assertEq(pending, 990 ether);
        _warpEpochs(2);
        vm.prank(payer);
        s.withdraw();
        assertEq(unb.balanceOf(payer), 990 ether);
    }

    // ─────────────────────────────────────────── agents

    function test_agent_authorize_revoke_view() public {
        _authorize(payer, other, 5 ether, 123);
        (uint256 cap, uint64 expiry, bool revoked, uint256 spent) = s.agentOf(payer, other);
        assertEq(cap, 5 ether);
        assertEq(expiry, 123);
        assertFalse(revoked);
        assertEq(spent, 0);

        assertEq(s.revokedAt(payer, other), 0);

        vm.prank(payer);
        s.revokeAgent(other);
        (,, revoked,) = s.agentOf(payer, other);
        assertTrue(revoked);
        assertEq(s.revokedAt(payer, other), e0 + 1);

        vm.prank(payer);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        s.revokeAgent(other);

        // Re-authorising clears the revocation.
        _authorize(payer, other, 6 ether, 0);
        (cap,, revoked,) = s.agentOf(payer, other);
        assertEq(cap, 6 ether);
        assertFalse(revoked);
        assertEq(s.revokedAt(payer, other), 0);
    }

    function test_agent_zeroCap_and_unknownRevoke_revert() public {
        vm.startPrank(payer);
        vm.expectRevert(LeanSettlement.BadCap.selector);
        s.authorizeAgent(other, 0, 0);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.revokeAgent(other);
        vm.stopPrank();
    }

    function test_agentOf_reportsSpentThisEpoch() public {
        Signed memory x = _signed();
        _claim(x, 0);
        (,,, uint256 spent) = s.agentOf(payer, agent);
        assertEq(spent, 10 ether);
        _warpEpochs(1);
        (,,, spent) = s.agentOf(payer, agent);
        assertEq(spent, 0);
        assertEq(s.claimedOf(payer, agent, e0), 10 ether);
    }

    function test_claim_overCap_rejected() public {
        _authorize(payer, other, 15 ether, 0);
        Signed memory x = _signedBy(other, otherPk);
        _claim(x, 0); // 10
        _expectClaimRevert(x, 2, LeanSettlement.OverCap.selector); // 10 + 7 > 15
    }

    function test_claim_capIsPerEpoch() public {
        _authorize(payer, agent, 10 ether, 0);
        Signed memory x = _signed();
        _claim(x, 0);

        // The next epoch's stream has its own cap.
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, 10 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, 10 ether, Merkle.root(leaves));
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(s.claimedOf(payer, agent, e0 + 1), 10 ether);
    }

    function test_claim_expiredAtVoucherEpoch_rejected() public {
        uint256 epochStart = uint256(e0) * EPOCH;
        _authorize(payer, other, 100 ether, uint64(epochStart)); // expired as e0 began
        Signed memory x = _signedBy(other, otherPk);
        _expectClaimRevert(x, 0, LeanSettlement.AgentExpired.selector);

        // Live during e0, expired by claim time: still claimable.
        _authorize(payer, other, 100 ether, uint64(epochStart + 1));
        _warpEpochs(1);
        _claim(x, 0);
    }

    /// A payer that lowers its key's terms after the key signed cannot void what it signed, nor
    /// withdraw the deposit that backs it.
    function test_reauthorize_neverVoidsSignedVouchers() public {
        Signed memory x = _signed(); // signed in e0 under a 100 cap and no expiry
        vm.startPrank(payer);
        s.requestWithdraw(1_000 ether);
        s.authorizeAgent(agent, 100 ether, 1); // expired long ago
        vm.stopPrank();
        _claim(x, 0);
        _authorize(payer, agent, 1, 0); // a cap of 1 wei
        _warpEpochs(1);
        _claim(x, 2);
        assertEq(s.claimedOf(payer, agent, e0), 17 ether);
        (uint256 cap, uint64 expiry) = s.termsFor(payer, agent, e0);
        assertEq(cap, 100 ether);
        assertEq(expiry, 0);
        _warpEpochs(1);
        vm.prank(payer);
        s.withdraw();
        assertEq(unb.balanceOf(payer), 1_000 ether - 17 ether, "only what was not signed for leaves");
    }

    /// Terms raised and lowered again within an epoch: that epoch's vouchers keep the highest.
    function test_reauthorize_keepsTheMostGenerousTermsOfTheEpoch() public {
        _authorize(payer, agent, 30 ether, 0);
        _authorize(payer, agent, 5 ether, uint64(block.timestamp + 10));
        Signed memory x = _signed();
        _claim(x, 0);
        _claim(x, 2);
        assertEq(s.claimedOf(payer, agent, e0), 17 ether);
    }

    /// Lower terms set in e0 judge the vouchers of e0 + 1 on.
    function test_reauthorize_lowerTermsApplyFromTheNextEpoch() public {
        _authorize(payer, agent, 5 ether, 0);
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, 10 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, 10 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.OverCap.selector);
        s.claim(v, sig, ls[0], p0);

        // Raised at once; then an expiry set in e0 + 1 leaves e0 + 1's vouchers alone and judges e0 + 2's.
        _authorize(payer, agent, 100 ether, 1);
        s.claim(v, sig, ls[0], p0);
        _warpEpochs(1);
        v = _voucher(e0 + 2, 10 ether, Merkle.root(leaves));
        sig = _sign(agentPk, v);
        vm.expectRevert(LeanSettlement.AgentExpired.selector);
        s.claim(v, sig, ls[0], p0);
    }

    /// PRD US-004: vouchers signed before revocation can still be claimed.
    function test_revoke_preRevocationVoucherStillClaims() public {
        Signed memory x = _signed(); // signed in e0
        vm.prank(payer);
        s.revokeAgent(agent); // in e0: refuses vouchers from e0 + 1
        _claim(x, 0); // same epoch
        _warpEpochs(1);
        _claim(x, 2); // last epoch of its window
        assertEq(s.claimedOf(payer, agent, e0), 17 ether);
    }

    /// PRD US-004: the contract honours nothing the key signs afterwards.
    function test_revoke_postRevocationVoucherRejected() public {
        vm.prank(payer);
        s.revokeAgent(agent);
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, 22 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        s.claim(v, sig, ls[0], p0);

        // Later epochs too.
        _warpEpochs(3);
        v = _voucher(e0 + 4, 22 ether, Merkle.root(leaves));
        sig = _sign(agentPk, v);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        s.claim(v, sig, ls[0], p0);
    }

    function test_claim_unauthorizedAgent_rejected() public {
        Signed memory x = _signed();
        x.v.agent = other;
        x.sig = _sign(otherPk, x.v);
        _expectClaimRevert(x, 0, LeanSettlement.NotAuthorized.selector);
    }

    function test_claim_wrongSigner_rejected() public {
        Signed memory x = _signed();
        x.sig = _sign(otherPk, x.v);
        _expectClaimRevert(x, 0, LeanSettlement.BadSignature.selector);
    }

    function test_claim_payerSignatureIsNotEnough() public {
        uint256 payerPk = 0xCAFE;
        address p = vm.addr(payerPk);
        _deposit(p, 100 ether);
        _authorize(p, agent, 100 ether, 0);
        Signed memory x = _signed();
        x.v.payer = p;
        x.sig = _sign(payerPk, x.v); // the voucher must be the agent's
        _expectClaimRevert(x, 0, LeanSettlement.BadSignature.selector);
    }

    // ─────────────────────────────────────────── EIP-712 and leaves

    function test_voucherDigest_matchesManualEip712() public view {
        Signed memory x = _signed();
        bytes32 typehash =
            keccak256("Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,bytes32 receiptsRoot)");
        assertEq(typehash, s.VOUCHER_TYPEHASH());
        bytes32 domainSeparator = keccak256(
            abi.encode(
                keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256("Unbrowse Settlement"),
                keccak256("1"),
                block.chainid,
                address(s)
            )
        );
        bytes32 structHash =
            keccak256(abi.encode(typehash, x.v.payer, x.v.agent, x.v.epoch, x.v.cumulative, x.v.receiptsRoot));
        assertEq(s.voucherDigest(x.v), keccak256(abi.encodePacked("\x19\x01", domainSeparator, structHash)));
    }

    function test_lineLeaf_matchesManual() public view {
        LeanSettlement.Line[] memory ls = _lines();
        for (uint256 i; i < ls.length; ++i) {
            assertEq(s.lineLeaf(ls[i]), _leaf(ls[i]));
        }
    }

    // ─────────────────────────────────────────── claims

    function test_claim_fullSplit_withHolders() public {
        Signed memory x = _signed();
        vm.expectEmit(true, true, true, true, address(s));
        emit LeanSettlement.Claimed(payer, agent, ENTRY_A, 10 ether, 0);
        _claim(x, 0);

        assertEq(unb.balanceOf(contributor), 5.5 ether); // 55%
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 3 ether); // 30%
        assertEq(unb.balanceOf(platform), 0.5 ether); // 5%
        assertEq(unb.balanceOf(holder1), 0.25 ether); // 5% split between two holders
        assertEq(unb.balanceOf(holder2), 0.25 ether);
        assertEq(unb.balanceOf(BURN), 0.5 ether); // 5% burned
        assertEq(unb.balanceOf(relayer), 0);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, 990 ether);
        assertEq(s.claimedOf(payer, agent, e0), 10 ether);
    }

    function test_claim_noHolders_theirShareBurns() public {
        Signed memory x = _signed();
        _claim(x, 2);
        assertEq(unb.balanceOf(contributor2), 7 ether * 55 / 100); // 55%, never the holders' share
        assertEq(s.escrow(keccak256(bytes(DOMAIN_B))), 7 ether * 30 / 100); // 30%
        assertEq(unb.balanceOf(platform), 7 ether * 5 / 100); // 5%
        // No holder served, so the holders' 5% joins the 5% burn: 10% burned.
        assertEq(unb.balanceOf(BURN), 7 ether * 10 / 100);
    }

    function test_claim_onlyPledgedHoldersShare() public {
        // holder2 stops holding: holder1 takes the whole 5%.
        vm.prank(holder2);
        s.releaseHold(ENTRY_A);
        Signed memory x = _signed();
        _claim(x, 0);
        assertEq(unb.balanceOf(holder1), 0.5 ether);
        assertEq(unb.balanceOf(holder2), 0);
        assertEq(unb.balanceOf(contributor), 5.5 ether);
    }

    function test_claim_listedNonHoldersAndDuplicatesIgnored() public {
        address[] memory hs = new address[](4);
        hs[0] = holder1;
        hs[1] = holder1; // duplicate
        hs[2] = holder3; // pledged, but does not hold ENTRY_A
        hs[3] = holder2;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, 10 ether, true, hs);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, 10 ether, Merkle.root(leaves));
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(unb.balanceOf(holder1), 0.25 ether);
        assertEq(unb.balanceOf(holder2), 0.25 ether);
        assertEq(unb.balanceOf(holder3), 0);
    }

    function test_claim_roundingDustToBurn() public {
        _hold(holder3, ENTRY_A);
        address[] memory hs = new address[](3);
        hs[0] = holder1;
        hs[1] = holder2;
        hs[2] = holder3;
        uint256 amount = 1001; // site 300, platform 50, holders' pool 50 -> 16 each (48), contributor 550, burn 53
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, amount, true, hs);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, amount, Merkle.root(leaves));
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 300);
        assertEq(unb.balanceOf(platform), 50);
        assertEq(unb.balanceOf(holder1), 16);
        assertEq(unb.balanceOf(holder2), 16);
        assertEq(unb.balanceOf(holder3), 16);
        assertEq(unb.balanceOf(contributor), 550); // exactly 55%, never the dust
        assertEq(unb.balanceOf(BURN), 53); // 5% plus the holders' and rounding remainder
        // Conservation: everything taken from the deposit is accounted for.
        (uint256 bal,,) = s.account(payer);
        assertEq(1_000 ether - bal, amount);
    }

    function test_claim_double_rejected() public {
        Signed memory x = _signed();
        _claim(x, 0);
        _expectClaimRevert(x, 0, LeanSettlement.LineSpent.selector);
    }

    /// A later running voucher re-proves earlier lines; they stay spent.
    function test_claim_runningVoucher_lineStaysSpent() public {
        Signed memory x = _signed();
        _claim(x, 0);

        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](4);
        ls[0] = x.lines[0];
        ls[1] = x.lines[1];
        ls[2] = x.lines[2];
        ls[3] = LeanSettlement.Line(3, ENTRY_B, 3 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, 25 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);

        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.LineSpent.selector);
        s.claim(v, sig, ls[0], p0);

        s.claim(v, sig, ls[3], Merkle.proof(leaves, 3));
        s.claim(v, sig, ls[2], Merkle.proof(leaves, 2));
        assertEq(s.claimedOf(payer, agent, e0), 20 ether);
    }

    function test_claim_failedLine_rejected() public {
        Signed memory x = _signed();
        _expectClaimRevert(x, 1, LeanSettlement.LineFailed.selector);
    }

    function test_claim_flippedToPassed_badProof() public {
        Signed memory x = _signed();
        x.lines[1].passed = true; // not what the agent signed
        _expectClaimRevert(x, 1, LeanSettlement.BadProof.selector);
    }

    function test_claim_inflatedAmount_badProof() public {
        Signed memory x = _signed();
        x.lines[0].amount = 11 ether;
        _expectClaimRevert(x, 0, LeanSettlement.BadProof.selector);
    }

    function test_claim_overCumulative_rejected() public {
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        // The agent signed only 12 so far: line 0 (10) fits, line 2 (7) would exceed it.
        LeanSettlement.Voucher memory v = _voucher(e0, 12 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        s.claim(v, sig, ls[0], Merkle.proof(leaves, 0));
        bytes32[] memory p2 = Merkle.proof(leaves, 2);
        vm.expectRevert(LeanSettlement.OverCumulative.selector);
        s.claim(v, sig, ls[2], p2);
    }

    function test_claim_insufficientDeposit_rejected() public {
        vm.prank(payer);
        s.requestWithdraw(995 ether);
        _warpEpochs(2);
        vm.prank(payer);
        s.withdraw();
        // A voucher for the current epoch, but only 5 remain.
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 2, 22 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.InsufficientDeposit.selector);
        s.claim(v, sig, ls[0], p0);
    }

    /// PRD US-003: a withdrawal requested in e cannot complete while e's vouchers are claimable.
    function test_withdrawal_neverRacesClaims() public {
        assertLt(s.CLAIM_WINDOW(), s.WITHDRAW_DELAY());
        Signed memory x = _signed(); // e0 voucher
        vm.prank(payer);
        s.requestWithdraw(1_000 ether); // also in e0

        // Through e0 + 1 the voucher is claimable and the withdrawal is not complete.
        _warpEpochs(1);
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();
        _claim(x, 0);

        // At e0 + 2 the withdrawal completes, and the window has already closed.
        _warpEpochs(1);
        _expectClaimRevert(x, 2, LeanSettlement.OutsideClaimWindow.selector);
        vm.prank(payer);
        s.withdraw();
        assertEq(unb.balanceOf(payer), 990 ether);
    }

    /// The same holds at the last second of the request epoch.
    function test_withdrawal_requestedLateInEpoch_stillOutlastsWindow() public {
        Signed memory x = _signed();
        vm.warp((uint256(e0) + 1) * EPOCH - 1);
        vm.prank(payer);
        s.requestWithdraw(500 ether);
        (,, uint64 at) = s.account(payer);
        assertGt(at, x.v.epoch + s.CLAIM_WINDOW());
    }

    function test_claim_unknownEntry_rejected() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, keccak256("nobody"), 1 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, 1 ether, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        s.claim(v, sig, ls[0], p);
    }

    function test_claim_delistedEntry_stillPays() public {
        Signed memory x = _signed();
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        _claim(x, 0);
        assertEq(unb.balanceOf(contributor), 5.5 ether);
    }

    function test_claim_window() public {
        Signed memory x = _signed();

        // A voucher for a future epoch can't be claimed yet.
        LeanSettlement.Voucher memory future = _voucher(e0 + 1, 22 ether, x.v.receiptsRoot);
        bytes memory fsig = _sign(agentPk, future);
        bytes32[] memory p0 = Merkle.proof(x.leaves, 0);
        vm.expectRevert(LeanSettlement.OutsideClaimWindow.selector);
        s.claim(future, fsig, x.lines[0], p0);

        // e0 + 1 is the last epoch for an e0 voucher; e0 + 2 is closed.
        assertEq(s.CLAIM_WINDOW(), 1);
        _warpEpochs(1);
        _claim(x, 0);
        _warpEpochs(1);
        _expectClaimRevert(x, 2, LeanSettlement.OutsideClaimWindow.selector);
    }

    function test_claimBatch() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        uint256[2] memory pick = [uint256(0), 2];
        for (uint256 i; i < 2; ++i) {
            vs[i] = x.v;
            sigs[i] = x.sig;
            ls[i] = x.lines[pick[i]];
            proofs[i] = Merkle.proof(x.leaves, pick[i]);
        }
        vm.prank(relayer);
        s.claimBatch(vs, sigs, ls, proofs);

        assertEq(unb.balanceOf(contributor), 5.5 ether);
        assertEq(unb.balanceOf(contributor2), 3.85 ether);
        assertEq(unb.balanceOf(holder1), 0.25 ether);
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 3 ether);
        assertEq(s.escrow(keccak256(bytes(DOMAIN_B))), 2.1 ether);
        assertEq(s.claimedOf(payer, agent, e0), 17 ether);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, 983 ether);
    }

    function test_claimBatch_allOrNothing() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        for (uint256 i; i < 2; ++i) {
            vs[i] = x.v;
            sigs[i] = x.sig;
            ls[i] = x.lines[i]; // line 1 failed
            proofs[i] = Merkle.proof(x.leaves, i);
        }
        vm.expectRevert(LeanSettlement.LineFailed.selector);
        s.claimBatch(vs, sigs, ls, proofs);
        assertEq(unb.balanceOf(contributor), 0);
    }

    function test_claimBatch_differentVouchersEachChecked() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        vs[0] = x.v;
        sigs[0] = x.sig;
        ls[0] = x.lines[0];
        proofs[0] = Merkle.proof(x.leaves, 0);
        vs[1] = _voucher(e0, 30 ether, x.v.receiptsRoot); // different voucher, forged signature
        sigs[1] = _sign(otherPk, vs[1]);
        ls[1] = x.lines[2];
        proofs[1] = Merkle.proof(x.leaves, 2);
        vm.expectRevert(LeanSettlement.BadSignature.selector);
        s.claimBatch(vs, sigs, ls, proofs);
    }

    function test_claimBatch_lengthMismatch() public {
        vm.expectRevert(LeanSettlement.LengthMismatch.selector);
        s.claimBatch(
            new LeanSettlement.Voucher[](1), new bytes[](0), new LeanSettlement.Line[](1), new bytes32[][](1)
        );
    }

    // ─────────────────────────────────────────── escrow

    function test_escrow_bindAndClaim() public {
        Signed memory x = _signed();
        _claim(x, 0);
        bytes32 h = keccak256(bytes(DOMAIN));

        vm.expectRevert(LeanSettlement.DomainUnbound.selector);
        s.claimEscrow(DOMAIN);

        vm.prank(payer);
        vm.expectRevert(LeanSettlement.NotAdmin.selector);
        s.bindDomain(DOMAIN, payer);

        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.DomainBound(h, DOMAIN, siteOwner);
        s.bindDomain(DOMAIN, siteOwner); // this test contract deployed it, so it is admin
        assertEq(s.domainOwner(h), siteOwner);

        vm.prank(relayer);
        s.claimEscrow(DOMAIN);
        assertEq(unb.balanceOf(siteOwner), 3 ether);
        assertEq(s.escrow(h), 0);

        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.claimEscrow(DOMAIN);
    }

    /// Lists `id` under `domain` and claims one passed 10 UNB line on it: 3 UNB accrue to its escrow.
    function _accrueOn(bytes32 id, string memory domain) internal {
        _list(contributor, id, domain, 1 ether);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, id, 10 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, 10 ether, Merkle.root(leaves));
        _warpEpochs(1);
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    function test_escrow_everySpellingOfAHostKeysOneEscrow() public {
        _accrueOn(keccak256("c"), "Shop.Example.");
        bytes32 h = keccak256(bytes(DOMAIN));
        (, bytes32 dh,,) = s.entry(keccak256("c"));
        assertEq(dh, h);
        assertEq(s.escrow(h), 3 ether);

        s.bindDomain("SHOP.example", siteOwner);
        assertEq(s.domainOwner(h), siteOwner);
        s.claimEscrow("shop.EXAMPLE.");
        assertEq(unb.balanceOf(siteOwner), 3 ether);
    }

    function test_escrow_aHostsEscrowPaysItsDomainsOwner() public {
        _accrueOn(keccak256("c"), "www.shop.example");
        vm.expectRevert(LeanSettlement.DomainUnbound.selector);
        s.claimEscrow("www.shop.example");

        s.bindDomain(DOMAIN, siteOwner);
        assertEq(s.escrowOwnerOf("www.shop.example"), siteOwner);
        s.claimEscrow("www.shop.example");
        assertEq(unb.balanceOf(siteOwner), 3 ether);

        // A host bound on its own is paid to its own owner.
        address hostOwner = makeAddr("hostOwner");
        s.bindDomain("api.shop.example", hostOwner);
        assertEq(s.escrowOwnerOf("v2.api.shop.example"), hostOwner);
        assertEq(s.escrowOwnerOf("shop.example"), siteOwner);
        assertEq(s.escrowOwnerOf("other.example"), address(0));
    }

    function test_listEntry_refusesANameThatIsNotAHostname() public {
        string[6] memory bad = ["", ".", "shop..example", ".shop.example", "shop example", unicode"shöp.example"];
        for (uint256 i; i < bad.length; ++i) {
            vm.prank(contributor);
            vm.expectRevert(LeanSettlement.BadDomain.selector);
            s.listEntry(keccak256("c"), bad[i], "a route");
        }
        vm.expectRevert(LeanSettlement.BadDomain.selector);
        s.bindDomain("shop..example", siteOwner);
    }

    // ─────────────────────────────────────────── pledges, listing, holding

    function test_pledges_view() public view {
        (uint256 total, uint256 locked, uint256 free) = s.pledges(contributor);
        assertEq(total, 2 * P_LIST);
        assertEq(locked, P_LIST);
        assertEq(free, P_LIST);
    }

    function test_listing_limitedByPledge() public {
        _list(contributor, keccak256("c"), DOMAIN, 1 ether); // uses the second P_LIST
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.InsufficientFreePledge.selector);
        s.listEntry(keccak256("d"), DOMAIN, "one too many");

        address nobody = makeAddr("nobody");
        vm.prank(nobody);
        vm.expectRevert(LeanSettlement.InsufficientFreePledge.selector);
        s.listEntry(keccak256("e"), DOMAIN, "no pledge");
    }

    function test_holding_limitedByPledge() public {
        assertTrue(s.holding(holder1, ENTRY_A));
        vm.prank(holder1);
        vm.expectRevert(LeanSettlement.InsufficientFreePledge.selector);
        s.holdRoute(ENTRY_B);

        vm.prank(holder1);
        vm.expectRevert(LeanSettlement.AlreadyHolding.selector);
        s.holdRoute(ENTRY_A);
    }

    function test_listEntry_emitsRegistryEvent() public {
        bytes32 id = keccak256("c");
        vm.startPrank(contributor);
        s.setFee(2 ether);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.EntryListed(id, contributor, DOMAIN, "search products");
        s.listEntry(id, DOMAIN, "search products");
        vm.stopPrank();
        (address c, bytes32 dh, uint256 fee, bool live) = s.entry(id);
        assertEq(c, contributor);
        assertEq(dh, keccak256(bytes(DOMAIN)));
        assertEq(fee, 2 ether);
        assertTrue(live);
    }

    function test_listEntry_firstListerKeepsIt() public {
        vm.prank(contributor2);
        vm.expectRevert(LeanSettlement.EntryTaken.selector);
        s.listEntry(ENTRY_A, DOMAIN, "copy");

        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        vm.prank(contributor2);
        vm.expectRevert(LeanSettlement.EntryTaken.selector);
        s.listEntry(ENTRY_A, DOMAIN, "copy");

        // The contributor can relist from its remaining free pledge.
        _list(contributor, ENTRY_A, DOMAIN, 3 ether);
        (,, uint256 fee, bool live) = s.entry(ENTRY_A);
        assertEq(fee, 3 ether);
        assertTrue(live);
    }

    function test_setFee_pricesEveryEntryOfTheNode() public {
        bytes32 second = keccak256("c");
        _list(contributor, second, DOMAIN, 1 ether);

        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.FeeSet(contributor, 9 ether);
        vm.prank(contributor);
        s.setFee(9 ether);
        (,, uint256 a,) = s.entry(ENTRY_A);
        (,, uint256 b,) = s.entry(second);
        assertEq(a, 9 ether);
        assertEq(b, 9 ether);
        assertEq(s.feeOf(contributor), 9 ether);

        // Another node's price is its own.
        (,, uint256 other,) = s.entry(ENTRY_B);
        assertEq(other, 1 ether);
    }

    function test_delist_unbondsThenReleases() public {
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertFalse(live);
        (uint256 amount, uint64 at) = s.unbonding(contributor, ENTRY_A);
        assertEq(amount, P_LIST);
        assertEq(at, e0 + UNBOND);

        // Still locked while unbonding.
        (, uint256 locked, uint256 free) = s.pledges(contributor);
        assertEq(locked, P_LIST);
        assertEq(free, P_LIST);

        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.release(ENTRY_A);

        _warpEpochs(UNBOND);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.Released(contributor, ENTRY_A, P_LIST);
        vm.prank(contributor);
        s.release(ENTRY_A);
        (, locked, free) = s.pledges(contributor);
        assertEq(locked, 0);
        assertEq(free, 2 * P_LIST);

        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingPending.selector);
        s.release(ENTRY_A);
    }

    function test_delist_contributorOnly_and_onlyLive() public {
        vm.prank(contributor2);
        vm.expectRevert(LeanSettlement.NotContributor.selector);
        s.delistEntry(ENTRY_A);
        vm.startPrank(contributor);
        s.delistEntry(ENTRY_A);
        vm.expectRevert(LeanSettlement.EntryNotLive.selector);
        s.delistEntry(ENTRY_A);
        vm.stopPrank();
    }

    function test_releaseHold_unbondsThenReleases() public {
        vm.prank(holder1);
        s.releaseHold(ENTRY_A);
        assertFalse(s.holding(holder1, ENTRY_A));

        // The pledge is still unbonding, so it can't back a new hold yet.
        vm.prank(holder1);
        vm.expectRevert(LeanSettlement.InsufficientFreePledge.selector);
        s.holdRoute(ENTRY_B);

        _warpEpochs(UNBOND);
        vm.prank(holder1);
        s.release(ENTRY_A);
        _hold(holder1, ENTRY_B);
        assertTrue(s.holding(holder1, ENTRY_B));

        vm.prank(holder1);
        vm.expectRevert(LeanSettlement.NotHolding.selector);
        s.releaseHold(ENTRY_A);
    }

    /// A contributor that holds its own route unbonds both pledges under one id.
    function test_listAndHoldSameId_mergeUnbonding() public {
        _hold(contributor, ENTRY_A);
        vm.startPrank(contributor);
        s.delistEntry(ENTRY_A);
        s.releaseHold(ENTRY_A);
        vm.stopPrank();
        (uint256 amount,) = s.unbonding(contributor, ENTRY_A);
        assertEq(amount, P_LIST + P_HOLD);
        _warpEpochs(UNBOND);
        vm.prank(contributor);
        s.release(ENTRY_A);
        (uint256 total, uint256 locked, uint256 free) = s.pledges(contributor);
        assertEq(total, 2 * P_LIST);
        assertEq(locked, 0);
        assertEq(free, 2 * P_LIST);
    }

    function test_unpledge_onlyFree_afterUnbonding() public {
        vm.startPrank(contributor);
        vm.expectRevert(LeanSettlement.InsufficientFreePledge.selector);
        s.requestUnpledge(P_LIST + 1); // only P_LIST is free

        s.requestUnpledge(P_LIST);
        (uint256 total, uint256 locked, uint256 free) = s.pledges(contributor);
        assertEq(total, 2 * P_LIST);
        assertEq(locked, 2 * P_LIST);
        assertEq(free, 0);
        (uint256 amt, uint64 at) = s.unpledging(contributor);
        assertEq(amt, P_LIST);
        assertEq(at, e0 + UNBOND);

        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.unpledge();
        vm.stopPrank();

        _warpEpochs(UNBOND);
        vm.prank(contributor);
        s.unpledge();
        assertEq(unb.balanceOf(contributor), P_LIST);
        (total, locked, free) = s.pledges(contributor);
        assertEq(total, P_LIST);
        assertEq(locked, P_LIST);
    }

    /// Stake gates capacity, never earnings: a contributor with nothing free still gets paid.
    function test_earningsIndependentOfPledge() public {
        vm.prank(contributor2);
        s.delistEntry(ENTRY_B);
        _warpEpochs(UNBOND);
        vm.startPrank(contributor2);
        s.release(ENTRY_B);
        s.requestUnpledge(P_LIST);
        vm.stopPrank();
        (uint256 total,,) = s.pledges(contributor2);
        assertEq(total, P_LIST); // still waiting to unpledge, nothing free

        // A voucher from this epoch for ENTRY_B still pays in full.
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_B, 10 ether, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), 10 ether, Merkle.root(leaves));
        s.claim(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(unb.balanceOf(contributor2), 5.5 ether);
    }

    // ─────────────────────────────────────────── listing roots

    function test_postRoot_anyoneWithNoBond_recordsTheBlock() public {
        address stranger = makeAddr("stranger");
        bytes32[] memory leaves = new bytes32[](3);
        leaves[0] = keccak256("listing-1");
        leaves[1] = keccak256("listing-2");
        leaves[2] = keccak256("listing-3");
        bytes32 root = Merkle.root(leaves);
        vm.roll(42);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.RootPosted(root, stranger, 42);
        vm.prank(stranger);
        s.postRoot(root);
        assertEq(s.rootBlock(root), 42);
        // Nothing was asked of the poster: no pledge locked, no token moved.
        (uint256 total, uint256 locked,) = s.pledges(stranger);
        assertEq(total, 0);
        assertEq(locked, 0);
        assertEq(unb.balanceOf(address(s)), 1_000 ether + P_LIST * 3 + P_HOLD * 3);
    }

    function test_postRoot_postedAgainKeepsItsFirstBlock() public {
        bytes32 root = keccak256("root");
        vm.roll(10);
        vm.prank(contributor);
        s.postRoot(root);
        vm.roll(99);
        vm.recordLogs();
        vm.prank(contributor2);
        s.postRoot(root);
        assertEq(vm.getRecordedLogs().length, 0, "a repeat post says nothing");
        assertEq(s.rootBlock(root), 10, "a later post never moves a listing's priority");
    }

    function test_postRoot_refusesTheZeroRoot() public {
        vm.expectRevert(LeanSettlement.ZeroRoot.selector);
        s.postRoot(bytes32(0));
    }

    function test_rootBlock_aRootNeverPostedReadsZero() public view {
        assertEq(s.rootBlock(keccak256("never posted")), 0);
    }

    function test_constructorViews() public view {
        assertEq(address(s.unb()), address(unb));
        assertEq(s.epochLength(), EPOCH);
        assertEq(s.pList(), P_LIST);
        assertEq(s.pHold(), P_HOLD);
        assertEq(s.unbondEpochs(), UNBOND);
        assertEq(s.admin(), address(this));
        assertEq(s.epoch(), uint64(block.timestamp / EPOCH));
    }
}
