// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {ListingsBase, RotatingAccount} from "./Listings.t.sol";

/// Issue #184, as the owner decided it (R1.20): a key a wallet granted spends within its cap and signs nothing else, no
/// listing. Spec §76.2 item 2: a line paid from a wallet's deposit is the wallet's check whichever key signed it
/// (`coin.check`, recorded by `CoinStakes.noteLine`). Every listing names its site (`skills.none`).
contract GrantedKeysTest is ListingsBase {
    /// A key Alice's wallet granted, as a node of hers holds one.
    uint256 constant NODE_PK = 0x90DE;
    address node;

    function setUp() public override {
        super.setUp();
        node = vm.addr(NODE_PK);
        vm.prank(alice);
        s.authorizeAgent(node, 1 ether, uint64(vm.getBlockNumber() + 30 * EPOCH));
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

    // ── issue #184: a payment key signs no listing

    /// A listing signed by a key the wallet granted, live, is refused, as is one by a key it never granted: only the
    /// wallet's own key speaks for its identity. A granted key that has signed a voucher of the wallet's that was claimed
    /// is the wallet's party (`linked`, one controller), and still signs no listing.
    function test_aPaymentKeySignsNoListing() public {
        _refused(_postBy(NODE_PK, "sha256:by-a-node", SITE));
        _refused(_postBy(0xBAD, "sha256:stranger", SITE));
        (address c,,,) = s.entry(_id("sha256:by-a-node"));
        assertEq(c, address(0), "nothing is credited");

        // The node key pays a line from Alice's deposit, on an entry of the copier's: it is now linked to her.
        bytes32 other = _listAs(COPIER_PK, "other-route", SITE, "sha256:copiers-body");
        usdc.faucet(alice, 10 ether);
        vm.startPrank(alice);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(10 ether);
        vm.stopPrank();
        LeanSettlement.Line[] memory l = new LeanSettlement.Line[](1);
        l[0] = LeanSettlement.Line(0, other, 0.5 ether, true, new address[](0), 0);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(alice, node, s.epoch(), 0.5 ether, 1, 1, s.lineLeaf(l[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _sig(NODE_PK, s.voucherDigest(vs[0]));
        s.claimBatch(vs, sigs, l, new bytes32[][](1));
        assertTrue(s.linked(alice, node), "the node key is Alice's party");
        assertEq(s.controllerOf(node), s.controllerOf(alice), "one controller");
        _refused(_postBy(NODE_PK, "sha256:by-a-linked-node", SITE));
    }

    /// A smart account's grant is no different: a key the account granted signs no listing for it, and the account's
    /// owner key, answering by ERC-1271, does.
    function test_aKeyASmartAccountGrantedSignsNoListing() public {
        RotatingAccount w = new RotatingAccount(alice);
        vm.prank(address(w));
        s.authorizeAgent(node, 1 ether, 0);
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(address(w), "sha256:the-accounts-body");
        uint256[] memory pks = new uint256[](1);
        pks[0] = NODE_PK;
        _refused(_post(one, pks)[0]);
        pks[0] = ALICE_PK;
        Listings.Shown[] memory posted = _post(one, pks);
        ls.show(posted, _t(posted));
        (address c,,,) = s.entry(_id("sha256:the-accounts-body"));
        assertEq(c, address(w));
    }

    // ── skills.none: every listing names its site

    /// A listing that names no site lists no route, and the chain lists nothing else (`skills.none`): refused
    /// (`NoSite`), whoever signed it, and nothing is credited.
    function test_aListingNamingNoSiteIsRefused() public {
        Listings.Shown memory x = _postBy(ALICE_PK, "sha256:a-skill", "");
        Batch memory b = _batch(_id("sha256:a-skill"), 1 ether);
        vm.expectRevert(Listings.NoSite.selector);
        ls.showAndClaim(_one(x), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
        vm.expectRevert(Listings.NoSite.selector);
        ls.show(_one(x), _t(_one(x)));
        (address c,,,) = s.entry(_id("sha256:a-skill"));
        assertEq(c, address(0), "nothing is credited");
        // Naming its site, the same body lists.
        Listings.Shown[] memory named = _one(_postBy(ALICE_PK, "sha256:a-skill", SITE));
        ls.show(named, _t(named));
        (c,,,) = s.entry(_id("sha256:a-skill"));
        assertEq(c, alice);
    }

    // ── item 2: a line paid from the wallet's deposit is the wallet's check

    /// A line the payer's granted key signed, paid from the payer's deposit and served by the entry's contributor, is
    /// the payer's check (`CoinStakes.noteLine`, `coin.check`), sent by anyone (a node with no key of the wallet's own).
    /// No staker signature is needed: it checks the wallet that paid, never the key that signed.
    function test_aLinePaidFromTheWalletsDepositIsItsCheck() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 1 ether);
        bytes32 id = _id(CONTENT);
        assertFalse(coinStakes.checked(id, payer), "a line nobody else served checks nothing");
        Batch memory bt = _batchServed(id, 1 ether, alice);
        address someNode = makeAddr("a node of the payer's wallet");
        vm.prank(someNode);
        s.claimBatch(bt.vs, bt.sigs, bt.lines, bt.proofs);
        assertTrue(coinStakes.checked(id, payer), "the wallet's check");
        assertFalse(coinStakes.checked(id, agent), "not the key's");
        assertFalse(coinStakes.checked(id, someNode), "nor the sender's");
        (bool passed, uint64 at) = coinStakes.latestPassed(id, payer);
        assertTrue(passed);
        assertEq(at, s.epoch());
    }
}
