// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Checks} from "../../src/lean/Checks.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {ListingsBase} from "./Listings.t.sol";

/// Spec §76.2 items 1 and 2: keys a wallet granted sign listings for its one identity, and a line paid from a wallet's
/// deposit is the wallet's check whichever key signed it.
contract GrantedKeysTest is ListingsBase {
    /// A key Alice's wallet granted, as a node of hers holds one.
    uint256 constant NODE_PK = 0x90DE;
    address node;
    RouteStakes st;
    Checks court;

    function setUp() public override {
        super.setUp();
        node = vm.addr(NODE_PK);
        st = s.stakes();
        court = st.checks();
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
        (uint64 last,,) = st.checkOf(route, payer);
        assertEq(last, s.epoch(), "the wallet's check, at this epoch");
        // Naming another staker still takes the payer itself, with that staker's signature.
        Batch memory b2 = _batch(_id(CONTENT), 1 ether);
        vm.prank(someNode);
        vm.expectRevert(Checks.NotThePayer.selector);
        court.check(b2.vs[0], b2.sigs[0], b2.lines[0], b2.proofs[0], someNode, "", l, lsig, TERMS);
    }

    // ── item 7: a skill that calls a website


}
