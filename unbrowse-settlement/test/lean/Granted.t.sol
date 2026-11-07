// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {ListingsBase} from "./Listings.t.sol";

/// Spec §76.2 items 1, 2 and 7: keys a wallet granted sign listings for its one identity, a line paid from a wallet's
/// deposit is the wallet's check whichever key signed it, and a skill whose body calls a website is fraud.
contract GrantedKeysTest is ListingsBase {
    /// A key Alice's wallet granted, as a node of hers holds one.
    uint256 constant NODE_PK = 0x90DE;
    address node;
    RouteStakes st;
    FraudCourt court;
    address reporter = makeAddr("reporter");

    function setUp() public override {
        super.setUp();
        node = vm.addr(NODE_PK);
        st = s.stakes();
        court = st.court();
        vm.prank(alice);
        s.authorizeAgent(node, 1 ether, uint64(block.timestamp + 30 days));
    }

    /// One listing of `content` for Alice's identity, signed by the key of `pk`, alone under its own root.
    function _postBy(uint256 pk, string memory content, string memory site) internal returns (Listings.Shown memory x) {
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(alice, content);
        one[0].site = site;
        uint256[] memory pks = new uint256[](1);
        pks[0] = pk;
        x = _post(one, pks)[0];
    }

    function _refused(Listings.Shown memory x) internal {
        Batch memory b = _batch(_id(x.listing.contentId), 1 ether);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.showAndClaim(_one(x), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
    }

    // ── item 1: granted keys sign listings

    /// A listing signed by a key the wallet granted, live, is the wallet's: its entry, its earnings, its bond.
    function test_aGrantedKeySignsForTheWalletsIdentity() public {
        Listings.Shown memory x = _postBy(NODE_PK, "sha256:by-a-node", SITE);
        _claimWith(_one(x), _id("sha256:by-a-node"), 10 ether);
        (address c,,, bool live) = s.entry(_id("sha256:by-a-node"));
        assertEq(c, alice, "credited to the wallet, under its one identity");
        assertTrue(live);
        assertEq(_pooledOf(_id("sha256:by-a-node")), 5.5 ether, "the line paid the route's pool");
        assertEq(earned(alice), 0, "credit pays nothing (docs/STAKE-ROUTES.md rule 1)");
        assertEq(earned(node), 0, "the key earns nothing of its own");
    }

    /// A key the wallet never granted, one it revoked, and one whose grant expired don't sign for it.
    function test_aKeyNotGrantedNowDoesntSign() public {
        _refused(_postBy(0xBAD, "sha256:stranger", SITE));
        vm.prank(alice);
        s.revokeAgent(node);
        _refused(_postBy(NODE_PK, "sha256:revoked", SITE));
        uint256 later = 0x1A7E;
        vm.prank(alice);
        s.authorizeAgent(vm.addr(later), 1 ether, uint64(block.timestamp + 1 days));
        vm.warp(block.timestamp + 2 days);
        nextIndex = 0;
        _refused(_postBy(later, "sha256:expired", SITE));
    }

    /// A fraud a granted key signed is the wallet's (R6.15): two bodies under one version convict Alice, even after she
    /// revokes the key.
    function test_anEquivocationSignedByAGrantedKeyConvictsTheWallet() public {
        _claimWith(_one(_postBy(NODE_PK, CONTENT, SITE)), _id(CONTENT), 10 ether);
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, "sha256:another-body");
        vm.prank(alice);
        s.revokeAgent(node);
        (uint256 before,,,,) = s.bondOf(alice);
        assertGt(before, 0);
        court.reveal(a, _sig(NODE_PK, ls.digest(a)), b, _sig(NODE_PK, ls.digest(b)));
        (, uint256 filled,,, bool left) = s.bondOf(alice);
        assertEq(filled, 0, "the wallet's bond is forfeited");
        assertTrue(left);
    }

    // ── item 2: a line paid from the wallet's deposit is the wallet's check

    /// The payer's wallet stakes; a line its granted key signed, paid from its deposit, is its check, sent by anyone
    /// (a node with no key of the wallet's own). No staker signature is needed: nothing links it to another staker.
    function test_aLinePaidFromTheWalletsDepositIsItsCheck() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 1 ether);
        bytes32 route = ls.routeKeyOf("a1b2c3");
        unb.faucet(payer, 10 ether);
        vm.startPrank(payer);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(route, 5 ether);
        vm.stopPrank();
        Batch memory bt = _batch(_id(CONTENT), 1 ether);
        Listings.Listing memory l = _listing(alice, CONTENT);
        bytes memory lsig = _sig(ALICE_PK, ls.digest(l));
        address someNode = makeAddr("a node of the payer's wallet");
        vm.prank(someNode);
        court.check(bt.vs[0], bt.sigs[0], bt.lines[0], bt.proofs[0], payer, "", l, lsig, TERMS);
        (uint64 lapse,,,) = st.checkOf(route, payer);
        assertEq(lapse, s.epoch(), "the wallet's check: stake began counting at this epoch");
        // Naming another staker still takes the payer itself, with that staker's signature.
        Batch memory b2 = _batch(_id(CONTENT), 1 ether);
        vm.prank(someNode);
        vm.expectRevert(FraudCourt.NotThePayer.selector);
        court.check(b2.vs[0], b2.sigs[0], b2.lines[0], b2.proofs[0], someNode, "", l, lsig, TERMS);
    }

    // ── item 7: a skill that calls a website

    string constant SKILL_BODY =
        '{"endpoint":"https://shop.example/api/items?q={q}","format":"unbrowse.recipe/1","method":"GET","site":"shop.example"}';

    function _skillId() internal pure returns (string memory) {
        return string.concat("sha256:", vm.toLowercase(_hexOf(sha256(bytes(SKILL_BODY)))));
    }

    function _hexOf(bytes32 h) internal pure returns (string memory) {
        string memory s0 = vm.toString(h);
        return vm.replace(s0, "0x", "");
    }

    /// Alice lists a body that calls shop.example as a skill (naming no site), and it is paid: the site's share goes to
    /// her. A proof that the body calls the site forfeits her bond and takes her entries on the route down, so no later
    /// line of the skill is paid; the reporter that committed first is paid a quarter at the case's close; her backers
    /// aren't touched. The commitment, the reveal and the penalty are a leak proof's.
    function test_aSkillThatCallsASiteForfeitsItsAuthorsBond() public {
        string memory cid = _skillId();
        bytes32 id = _id(cid);
        Listings.Shown memory x = _postBy(ALICE_PK, cid, "");
        _claimWith(_one(x), id, 10 ether);
        (, bytes32 dh,,) = s.entry(id);
        assertEq(dh, bytes32(0), "listed as a skill");
        assertEq(earned(alice), 9 ether, "90% to the author, nothing to the site");
        // A backer staked on the route of the skill's listing keeps its stake.
        bytes32 route = ls.routeKeyOf("a1b2c3");
        unb.faucet(payer, 10 ether);
        vm.startPrank(payer);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(route, 5 ether);
        vm.stopPrank();
        (uint256 bond,,,,) = s.bondOf(alice);
        bytes memory body = bytes(SKILL_BODY);
        bytes32 key = court.skillOf(sha256(body));
        vm.prank(reporter);
        court.commit(court.commitment(key, reporter, court.skillEvidenceOf(1)));
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.TooEarly.selector);
        court.revealSkill(x.listing, x.sig, body, 1);
        vm.warp(block.timestamp + EPOCH);
        // The locator must point at a request's address; the body must be the one the listing's content id names; the
        // listing must be the author's.
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.NotConflicting.selector);
        court.revealSkill(x.listing, x.sig, body, 0);
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.NotThisEntry.selector);
        court.revealSkill(x.listing, x.sig, bytes.concat(body, " "), 1);
        bytes memory stranger = _sig(0xBAD, ls.digest(x.listing));
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.BadSignature.selector);
        court.revealSkill(x.listing, stranger, body, 1);
        vm.prank(reporter);
        court.revealSkill(x.listing, x.sig, body, 1);
        (, uint256 filled,,,) = s.bondOf(alice);
        assertEq(filled, 0, "the author's bond is forfeited");
        assertTrue(st.takenDown(keccak256(abi.encode(alice, route))), "her entries on the route are taken down");
        (uint256 staked,,) = st.stakeOf(route, payer);
        assertEq(staked, 5 ether, "backers are spared");
        assertFalse(st.marked(payer));
        // No later line of the skill is paid, and its payer is charged nothing.
        (uint256 balance,,) = s.account(payer);
        Batch memory b = _batch(id, 1 ether);
        vm.expectRevert(RouteStakes.TakenDown.selector);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        (uint256 after_,,) = s.account(payer);
        assertEq(after_, balance, "the payer is charged nothing");
        // The reporter's quarter is paid at the close.
        assertEq(unb.balanceOf(reporter), 0);
        vm.warp(block.timestamp + (court.VEST_EPOCHS() + 1) * EPOCH);
        court.close(key);
        assertEq(unb.balanceOf(reporter), bond * 2500 / 10_000, "the reporter's quarter");
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.Closed_.selector);
        court.revealSkill(x.listing, x.sig, body, 1);
    }

    /// A key Alice's wallet granted signed the skill's listing: the proof is against her, as any fraud a granted key
    /// signed is (R6.15).
    function test_aSkillListedByAGrantedKeyIsTheWallets() public {
        string memory cid = _skillId();
        Listings.Shown memory x = _postBy(NODE_PK, cid, "");
        _claimWith(_one(x), _id(cid), 10 ether);
        court.revealSkill(x.listing, x.sig, bytes(SKILL_BODY), 1);
        (, uint256 filled,,,) = s.bondOf(alice);
        assertEq(filled, 0, "the wallet's bond is forfeited");
        assertTrue(st.takenDown(keccak256(abi.encode(alice, ls.routeKeyOf("a1b2c3")))));
    }

    /// A route, which names its site, is no skill: the proof doesn't reach it.
    function test_aRouteIsNoSkill() public {
        string memory cid = _skillId();
        Listings.Shown memory x = _postBy(ALICE_PK, cid, SITE);
        _claimWith(_one(x), _id(cid), 10 ether);
        vm.expectRevert(FraudCourt.NotThisEntry.selector);
        court.revealSkill(x.listing, x.sig, bytes(SKILL_BODY), 1);
    }
}
