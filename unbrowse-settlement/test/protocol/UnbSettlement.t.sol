// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {UnbSettlement, IIdentityRegistry} from "../../src/protocol/UnbSettlement.sol";
import {TestUSDC} from "../../src/devnet/TestUSDC.sol";
import {TestIdentityRegistry} from "../../src/devnet/TestIdentityRegistry.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {Merkle} from "../utils/Merkle.sol";

contract UnbSettlementTest is Test {
    uint64 constant EPOCH_BLOCKS = 100;
    uint256 constant USDC = 1e6;

    TestUSDC usdc;
    UNB unb;
    TestIdentityRegistry reg;
    UnbSettlement s;

    uint256 payerPk = 0xBA7E5;
    uint256 contributorPk = 0xC0417;
    uint256 copierPk = 0xC0B1E5;
    uint256 agentPk = 0xA11CE;
    address payerW;
    address contributorW;
    address copierW;
    address serverW = makeAddr("server");
    address platformW = makeAddr("platform");
    address agent;

    uint256 payer;
    uint256 contributor;
    uint256 copier;
    uint256 server;
    uint256 platform;

    bytes32 constant BODY_A = keccak256("body-a");
    bytes32 constant BODY_B = keccak256("body-b");
    bytes32 constant SITE_1 = keccak256("shop.example");
    bytes32 constant SITE_2 = keccak256("news.example");
    bytes32 constant SITE_3 = keccak256("maps.example");

    UnbSettlement.Listing listA;
    UnbSettlement.Listing listB;
    bytes32 rootAB;
    bytes32[] proofA;
    bytes32[] proofB;

    function setUp() public {
        vm.roll(1_000);
        usdc = new TestUSDC();
        unb = new UNB();
        reg = new TestIdentityRegistry();
        payerW = vm.addr(payerPk);
        contributorW = vm.addr(contributorPk);
        copierW = vm.addr(copierPk);
        agent = vm.addr(agentPk);
        payer = _register(payerW);
        contributor = _register(contributorW);
        copier = _register(copierW);
        server = _register(serverW);
        platform = _register(platformW);
        s = new UnbSettlement(usdc, unb, IIdentityRegistry(address(reg)), platform, uint64(block.number), EPOCH_BLOCKS);

        _deposit(payer, 1_000 * USDC);
        vm.prank(payerW);
        s.authorizeAgent(payer, agent, 100 * USDC, 0);

        listA = _listing(BODY_A, contributor);
        listB = _listing(BODY_B, contributor);
        bytes32[] memory leaves = new bytes32[](2);
        leaves[0] = s.listingLeaf(listA);
        leaves[1] = s.listingLeaf(listB);
        rootAB = Merkle.root(leaves);
        proofA = Merkle.proof(leaves, 0);
        proofB = Merkle.proof(leaves, 1);
        s.postRoot(rootAB);
    }

    // ─────────────────────────────────────────── helpers

    function _register(address who) internal returns (uint256 id) {
        vm.prank(who);
        id = reg.register("ipfs://registration");
    }

    function _deposit(uint256 id, uint256 amount) internal {
        usdc.faucet(address(this), amount);
        usdc.approve(address(s), amount);
        s.deposit(id, amount);
    }

    function _listing(bytes32 body, uint256 by) internal pure returns (UnbSettlement.Listing memory) {
        return UnbSettlement.Listing(keccak256(abi.encode("route", body)), body, by, 1, bytes32(0), keccak256("terms"));
    }

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 sv) = vm.sign(pk, digest);
        return abi.encodePacked(r, sv, v);
    }

    function _proofOf(UnbSettlement.Listing memory l, uint256 pk, bytes32 root, bytes32[] memory proof)
        internal
        view
        returns (UnbSettlement.ListingProof memory)
    {
        return UnbSettlement.ListingProof(l, _sign(pk, s.listingDigest(l)), root, proof);
    }

    function _noListing() internal pure returns (UnbSettlement.ListingProof memory lp) {}

    function _line(uint256 index, bytes32 entry, uint256 amount, bool passed, bytes32 site)
        internal
        view
        returns (UnbSettlement.Line memory)
    {
        return UnbSettlement.Line(index, entry, s.DETAIL(), amount, passed, contributor, site, server, false, false);
    }

    /// Signs a voucher over `lines` for epoch `e` and returns a claim for each line, the first carrying the
    /// listing of its entry.
    function _claims(UnbSettlement.Line[] memory lines, uint64 e)
        internal
        view
        returns (UnbSettlement.Claim[] memory out)
    {
        return _claimsUpTo(lines, e, type(uint256).max);
    }

    /// As `_claims`, with the voucher's cumulative set to `cap` when that is lower than the lines' total.
    function _claimsUpTo(UnbSettlement.Line[] memory lines, uint64 e, uint256 cap)
        internal
        view
        returns (UnbSettlement.Claim[] memory out)
    {
        bytes32[] memory leaves = new bytes32[](lines.length);
        uint256 cumulative;
        uint64 passed;
        for (uint256 i; i < lines.length; ++i) {
            leaves[i] = s.lineLeaf(lines[i]);
            cumulative += lines[i].amount;
            if (lines[i].passed) passed++;
        }
        if (cap < cumulative) cumulative = cap;
        UnbSettlement.Voucher memory v =
            UnbSettlement.Voucher(payer, agent, e, cumulative, uint64(lines.length), passed, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, s.voucherDigest(v));
        out = new UnbSettlement.Claim[](lines.length);
        for (uint256 i; i < lines.length; ++i) {
            out[i] = UnbSettlement.Claim(v, sig, lines[i], Merkle.proof(leaves, i), _listingFor(lines[i].entry));
        }
    }

    function _listingFor(bytes32 entry) internal view returns (UnbSettlement.ListingProof memory) {
        if (entry == BODY_A) return _proofOf(listA, contributorPk, rootAB, proofA);
        if (entry == BODY_B) return _proofOf(listB, contributorPk, rootAB, proofB);
        return _noListing();
    }

    function _one(uint256 amount, bool passed) internal view returns (UnbSettlement.Claim memory) {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](1);
        lines[0] = _line(0, BODY_A, amount, passed, SITE_1);
        return _claims(lines, s.epoch())[0];
    }

    function _toEpoch(uint64 e) internal {
        vm.roll(s.epochStartBlock(e));
    }

    function _balance(uint256 id) internal view returns (uint256 b) {
        (b,,) = s.depositOf(id);
    }

    // ─────────────────────────────────────────── the split (R4.1 to R4.5)

    function test_a_passed_detail_line_splits_55_30_5_5_and_the_burn_takes_the_rest() public {
        uint256 p = 1 * USDC + 7;
        uint64 e = s.epoch();
        s.claim(_one(p, true));
        uint256 c = s.vesting(contributor, e);
        uint256 site = s.escrow(SITE_1);
        uint256 h = s.vesting(server, e);
        uint256 q = s.vesting(platform, e);
        uint256 b = s.burnable();
        assertEq(c, p * 5_500 / 10_000);
        assertEq(site, p * 3_000 / 10_000);
        assertEq(h, p * 500 / 10_000);
        assertEq(q, p * 500 / 10_000);
        assertEq(c + site + h + q + b, p, "the parts add up to the price");
        assertGe(b * 20, p, "the burn is at least a twentieth");
        assertEq(_balance(payer), 1_000 * USDC - p, "paid from the payer's deposit");
    }

    function test_a_skill_line_pays_its_author_90_and_the_platform_5() public {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](1);
        lines[0] = _line(0, BODY_B, 2 * USDC, true, SITE_1);
        lines[0].kind = s.SKILL();
        uint64 e = s.epoch();
        s.claim(_claims(lines, e)[0]);
        assertEq(s.vesting(contributor, e), 1_800_000);
        assertEq(s.vesting(platform, e), 100_000);
        assertEq(s.burnable(), 100_000);
        assertEq(s.escrow(SITE_1), 0, "skill calls pay no escrow");
        assertEq(s.vesting(server, e), 0, "and no serving share");
    }

    function test_execute_and_credit_lines_are_refused_until_they_exist() public {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](2);
        lines[0] = _line(0, BODY_A, USDC, true, SITE_1);
        lines[0].kind = s.EXECUTE();
        lines[1] = _line(1, BODY_A, USDC, true, SITE_1);
        lines[1].credit = true;
        UnbSettlement.Claim[] memory cs = _claims(lines, s.epoch());
        vm.expectRevert(UnbSettlement.KindNotSupported.selector);
        s.claim(cs[0]);
        vm.expectRevert(UnbSettlement.CreditNotSupported.selector);
        s.claim(cs[1]);
    }

    // ─────────────────────────────────────────── vesting and agent wallets (R3.27, R4.5, R1.16)

    function test_shares_vest_before_they_pay_and_go_to_the_agent_wallet() public {
        uint64 e = s.epoch();
        s.claim(_one(USDC, true));
        uint64[] memory es = new uint64[](1);
        es[0] = e;
        _toEpoch(e + s.VEST() - 1);
        vm.expectRevert(UnbSettlement.NotVested.selector);
        s.release(contributor, es);

        address newWallet = makeAddr("new wallet");
        vm.prank(contributorW);
        reg.setAgentWallet(contributor, newWallet);
        _toEpoch(e + s.VEST());
        s.release(contributor, es);
        assertEq(usdc.balanceOf(newWallet), 550_000, "paid to the identity's agent wallet, not its owner");
        vm.expectRevert(UnbSettlement.ZeroAmount.selector);
        s.release(contributor, es);
    }

    function test_a_transferred_identity_is_paid_nothing_until_its_wallet_is_set() public {
        uint64 e = s.epoch();
        s.claim(_one(USDC, true));
        address buyer = makeAddr("buyer");
        vm.prank(contributorW);
        reg.transferFrom(contributorW, buyer, contributor);
        _toEpoch(e + s.VEST());
        uint64[] memory es = new uint64[](1);
        es[0] = e;
        vm.expectRevert(UnbSettlement.NoWallet.selector);
        s.release(contributor, es);
        vm.prank(buyer);
        reg.setAgentWallet(contributor, buyer);
        s.release(contributor, es);
        assertEq(usdc.balanceOf(buyer), 550_000);
    }

    // ─────────────────────────────────────────── listings and credit (R2.17, R2.18)

    function test_the_first_claim_credits_the_listing_and_later_claims_need_none() public {
        s.claim(_one(USDC, true));
        (uint256 who, uint64 at) = s.creditOf(BODY_A);
        assertEq(who, contributor);
        assertEq(at, block.number);
        // The epoch's next voucher covers every line so far.
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](2);
        lines[0] = _line(0, BODY_A, USDC, true, SITE_1);
        lines[1] = _line(1, BODY_A, USDC, true, SITE_1);
        UnbSettlement.Claim memory c = _claims(lines, s.epoch())[1];
        c.listing = _noListing();
        s.claim(c);
    }

    function test_an_uncredited_entry_needs_its_listing() public {
        UnbSettlement.Claim memory c = _one(USDC, true);
        c.listing = _noListing();
        vm.expectRevert(UnbSettlement.NotCredited.selector);
        s.claim(c);
    }

    function test_a_listing_its_contributor_did_not_sign_is_refused() public {
        UnbSettlement.Claim memory c = _one(USDC, true);
        c.listing = _proofOf(listA, copierPk, rootAB, proofA);
        vm.expectRevert(UnbSettlement.BadListing.selector);
        s.claim(c);
    }

    function test_a_listing_in_no_posted_root_is_refused() public {
        UnbSettlement.Claim memory c = _one(USDC, true);
        c.listing.root = keccak256("never posted");
        vm.expectRevert(UnbSettlement.UnknownRoot.selector);
        s.claim(c);
    }

    function test_an_earlier_root_takes_the_credit_from_a_copy() public {
        bytes32 body = keccak256("copied body");
        UnbSettlement.Listing memory original = _listing(body, contributor);
        UnbSettlement.Listing memory copy = _listing(body, copier);
        bytes32[] memory none = new bytes32[](0);
        bytes32 rootOriginal = s.listingLeaf(original);
        bytes32 rootCopy = s.listingLeaf(copy);
        s.postRoot(rootOriginal);
        vm.roll(block.number + 1);
        s.postRoot(rootCopy);

        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](2);
        lines[0] = _line(0, body, USDC, true, SITE_1);
        lines[1] = _line(1, body, USDC, true, SITE_1);
        uint64 e = s.epoch();
        UnbSettlement.Claim[] memory cs = _claims(lines, e);
        cs[0].listing = _proofOf(copy, copierPk, rootCopy, none);
        s.claim(cs[0]);
        assertEq(s.vesting(copier, e), 550_000, "the copy's listing was shown first");

        UnbSettlement.ListingProof memory sameRoot = _proofOf(copy, copierPk, rootCopy, none);
        vm.expectRevert(UnbSettlement.NotEarlier.selector);
        s.correctCredit(sameRoot);
        s.correctCredit(_proofOf(original, contributorPk, rootOriginal, none));
        cs[1].listing = _noListing();
        s.claim(cs[1]);
        assertEq(s.vesting(contributor, e), 550_000, "later claims pay the earlier listing's contributor");
    }

    // ─────────────────────────────────────────── vouchers and keys (R1.20 to R1.22, R3.13, R3.23)

    function test_a_line_is_paid_once() public {
        UnbSettlement.Claim memory c = _one(USDC, true);
        s.claim(c);
        vm.expectRevert(UnbSettlement.LineSpent.selector);
        s.claim(c);
    }

    function test_a_voucher_not_signed_by_its_agent_is_refused() public {
        UnbSettlement.Claim memory c = _one(USDC, true);
        c.agentSig = _sign(copierPk, s.voucherDigest(c.voucher));
        vm.expectRevert(UnbSettlement.BadSignature.selector);
        s.claim(c);
    }

    function test_claims_never_exceed_the_vouchers_cumulative_or_the_keys_cap() public {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](2);
        lines[0] = _line(0, BODY_A, 3 * USDC, true, SITE_1);
        lines[1] = _line(1, BODY_A, 3 * USDC, true, SITE_1);
        UnbSettlement.Claim[] memory low = _claimsUpTo(lines, s.epoch(), 3 * USDC);
        s.claim(low[0]);
        vm.expectRevert(UnbSettlement.OverCumulative.selector);
        s.claim(low[1]);

        UnbSettlement.Claim[] memory full = _claims(lines, s.epoch());
        vm.prank(payerW);
        s.authorizeAgent(payer, agent, 4 * USDC, 0);
        vm.expectRevert(UnbSettlement.OverCap.selector);
        s.claim(full[1]);
    }

    function test_a_revoked_key_pays_its_last_epoch_but_not_the_next() public {
        UnbSettlement.Claim memory before = _one(USDC, true);
        vm.prank(payerW);
        s.revokeAgent(payer, agent);
        s.claim(before);
        _toEpoch(s.epoch() + 1);
        UnbSettlement.Claim memory next = _one(USDC, true);
        vm.expectRevert(UnbSettlement.AgentRevokedKey.selector);
        s.claim(next);
    }

    function test_an_expired_key_pays_nothing() public {
        uint64 expiry = s.epochStartBlock(1);
        vm.prank(payerW);
        s.authorizeAgent(payer, agent, 100 * USDC, expiry);
        s.claim(_one(USDC, true));
        _toEpoch(1);
        UnbSettlement.Claim memory late = _one(USDC, true);
        vm.expectRevert(UnbSettlement.AgentExpired.selector);
        s.claim(late);
    }

    // ─────────────────────────────────────────── deposits (R1.26, R1.27)

    function test_a_withdrawal_waits_two_epochs_and_claims_draw_first() public {
        UnbSettlement.Claim memory c = _one(10 * USDC, true);
        vm.prank(payerW);
        s.requestWithdraw(payer, 1_000 * USDC);
        assertEq(s.spendable(payer), 0, "a server counts on nothing being withdrawn");
        _toEpoch(1);
        vm.prank(payerW);
        vm.expectRevert(UnbSettlement.NotWithdrawable.selector);
        s.withdraw(payer);
        s.claim(c);
        _toEpoch(2);
        vm.prank(payerW);
        s.withdraw(payer);
        assertEq(usdc.balanceOf(payerW), 990 * USDC, "what was claimed in the delay was paid first");
    }

    function test_only_the_owner_moves_a_deposit_or_grants_a_key() public {
        vm.expectRevert(UnbSettlement.NotOwner.selector);
        s.requestWithdraw(payer, 1);
        vm.expectRevert(UnbSettlement.NotOwner.selector);
        s.authorizeAgent(payer, makeAddr("thief"), 1, 0);
    }

    // ─────────────────────────────────────────── failed lines and the refund right (R4.20 to R4.25)

    function test_a_failed_line_from_a_payer_without_the_right_pays_as_a_passed_line() public {
        uint64 e = s.epoch();
        s.claim(_one(USDC, false));
        assertEq(_balance(payer), 999 * USDC);
        assertEq(s.vesting(contributor, e), 550_000);
    }

    /// Twenty passed lines on three sites, then two epochs: the payer holds the right, and a failed line costs it
    /// only the serving share, which is burned.
    function _earnTheRight(uint256 failures) internal {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](20);
        bytes32[3] memory sites = [SITE_1, SITE_2, SITE_3];
        for (uint256 i; i < 20; ++i) {
            lines[i] = _line(i, BODY_A, USDC, i >= failures, sites[i % 3]);
        }
        UnbSettlement.Claim[] memory cs = _claims(lines, s.epoch());
        s.claimBatch(cs);
        _toEpoch(s.epoch() + 2);
    }

    function test_a_payer_with_the_right_pays_only_the_burned_serving_share_on_a_failed_line() public {
        _earnTheRight(0);
        assertTrue(s.refundRight(payer, s.epoch()));
        uint256 before = _balance(payer);
        uint256 burned = s.burnable();
        uint64 e = s.epoch();
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](1);
        lines[0] = _line(0, BODY_A, USDC, false, SITE_1);
        s.claim(_claims(lines, e)[0]);
        assertEq(before - _balance(payer), 50_000, "the failed line cost the serving share");
        assertEq(s.burnable() - burned, 50_000, "and it was burned");
        assertEq(s.vesting(contributor, e), 0, "nobody is paid for a failure");
        assertEq(s.vesting(server, e), 0);
    }

    function test_the_right_needs_age_and_a_low_failure_rate() public {
        UnbSettlement.Line[] memory lines = new UnbSettlement.Line[](20);
        bytes32[3] memory sites = [SITE_1, SITE_2, SITE_3];
        for (uint256 i; i < 20; ++i) lines[i] = _line(i, BODY_A, USDC, true, sites[i % 3]);
        s.claimBatch(_claims(lines, s.epoch()));
        assertFalse(s.refundRight(payer, s.epoch() + 1), "one epoch old is too young");
        assertTrue(s.refundRight(payer, s.epoch() + 2));
        assertFalse(s.refundRight(payer, s.epoch() + 40), "lines outside the window don't count");
    }

    function test_a_payer_failing_more_than_a_quarter_has_no_right() public {
        _earnTheRight(6);
        assertFalse(s.refundRight(payer, s.epoch()), "six failures in twenty is over 25%");
    }

    // ─────────────────────────────────────────── the entry bond (R6.1 to R6.14)

    function _bondUp(uint256 id, uint256 amount) internal {
        unb.faucet(address(this), amount);
        unb.approve(address(s), amount);
        s.postBond(id, amount);
    }

    function test_the_bond_opens_at_250k_and_falls_to_the_floor_when_nobody_joins() public {
        assertEq(s.openPrice(), 250_000 ether);
        assertEq(s.joinPrice(), 250_000 ether, "the first joins pay the opening price");
        _toEpoch(1);
        assertEq(s.openPrice(), 218_750 ether, "no joins against a mean of 20: down an eighth");
        _toEpoch(400);
        assertEq(s.openPrice(), 50_000 ether, "never under the floor");
    }

    function test_joins_beyond_the_mean_raise_the_price_within_the_epoch() public {
        for (uint256 i; i < 25; ++i) {
            uint256 id = _register(address(uint160(0x1000 + i)));
            assertEq(s.joinPrice() >= 250_000 ether, true);
            _bondUp(id, s.joinPrice());
        }
        assertEq(s.joins(0), 25);
        // 25 joins against a mean of 20: up 1/8 · 5/20.
        assertEq(s.joinPrice(), 250_000 ether + 250_000 ether * 1_250 * 5 / (10_000 * 20));
        _toEpoch(1);
        assertEq(s.openPrice(), 250_000 ether + 250_000 ether * 1_250 * 5 / (10_000 * 20), "the close keeps it");
    }

    function test_a_partial_bond_is_not_a_join_until_it_reaches_the_price() public {
        _bondUp(contributor, 100_000 ether);
        (uint256 filled, bool joined,) = s.bondOf(contributor);
        assertEq(filled, 100_000 ether);
        assertFalse(joined);
        assertEq(s.joins(0), 0);
        _bondUp(contributor, 150_000 ether);
        (, joined,) = s.bondOf(contributor);
        assertTrue(joined);
        assertEq(s.joins(0), 1);
    }

    function test_a_bond_comes_back_thirty_epochs_after_leaving() public {
        _bondUp(contributor, 250_000 ether);
        vm.prank(contributorW);
        s.leaveBond(contributor);
        vm.expectRevert(UnbSettlement.BondLeaving.selector);
        s.postBond(contributor, 1);
        _toEpoch(s.UNBOND() - 1);
        vm.expectRevert(UnbSettlement.NotWithdrawable.selector);
        s.withdrawBond(contributor);
        _toEpoch(s.UNBOND());
        s.withdrawBond(contributor);
        assertEq(unb.balanceOf(contributorW), 250_000 ether);
    }

    function test_the_price_rule_matches_its_lean_definition(uint8 joinsNow, uint16 epochsLater) public {
        // bondNext and closePrice of formal/UnbEconomy.lean and UnbLaunch.lean, on the opening price.
        uint256 n = uint256(joinsNow) % 60;
        for (uint256 i; i < n; ++i) {
            uint256 id = _register(address(uint160(0x5000 + i)));
            _bondUp(id, s.joinPrice());
        }
        uint256 b = 250_000 ether;
        uint256 m = 20;
        uint256 next = m <= n ? b + b * 1_250 * (n - m) / (10_000 * m) : b - b * 1_250 * (m - n) / (10_000 * m);
        if (next < 50_000 ether) next = 50_000 ether;
        uint256 lowest = b - b * 1_250 / 10_000;
        uint256 close = next > lowest ? next : lowest;
        _toEpoch(1 + uint64(epochsLater % 3));
        if (epochsLater % 3 == 0) assertEq(s.openPrice(), close);
        assertGe(s.openPrice(), 50_000 ether);
    }
}
