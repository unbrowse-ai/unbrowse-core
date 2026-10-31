// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {stakesFor} from "../utils/Stakes.sol";
import {Listings, IIdentityRegistry} from "../../src/lean/Listings.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {Merkle} from "../utils/Merkle.sol";
import {PosMerkle} from "../utils/PosMerkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// An ERC-8004 IdentityRegistry as far as listings read one: who owns an identity, and moving it.
contract MockIdentityRegistry is IIdentityRegistry {
    mapping(uint256 => address) public owners;

    function mint(uint256 id, address to) external {
        owners[id] = to;
    }

    function ownerOf(uint256 id) external view returns (address o) {
        o = owners[id];
        require(o != address(0), "ERC721NonexistentToken");
    }
}

/// What the listing tests share: a Settlement on a seeded pool, a funded payer with an agent key, contributors' keys,
/// and the means to sign listings, post roots and claim lines on what they list.
abstract contract ListingsBase is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant BOND_FLOOR = 2 ether;
    uint256 constant BOND_OPEN = 10 ether;
    uint64 constant UNBOND = 30;
    uint256 constant SEED = 1_000_000 ether;
    uint256 constant AGENT_PK = 0xA11CE;
    uint256 constant ALICE_PK = 0xA71CE;
    uint256 constant COPIER_PK = 0xC0C0;
    uint256 constant MALLORY_PK = 0x3A11;

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    Listings ls;
    address payer = makeAddr("payer");
    address platform = makeAddr("platform");
    address agent;
    address alice;
    address copier;
    address mallory;

    string constant CONTENT = "sha256:abababababababababababababababababababababababababababababababab";
    string constant SITE = "Shop.Example.";

    /// Lines claimed so far this epoch, so each claim's voucher runs on from the last.
    uint256 nextIndex;

    function _registry() internal virtual returns (IIdentityRegistry) {
        return IIdentityRegistry(address(0));
    }

    function setUp() public virtual {
        vm.warp(TestZone.T);
        vm.roll(100);
        unb = new UNB();
        usdc = new USDC(18);
        pool = new UnbPool(usdc, unb);
        usdc.faucet(address(this), SEED);
        unb.faucet(address(this), SEED);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(SEED, SEED, 0, address(this));
        s = new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, TestZone.anchors(), 14, _registry(), stakesFor(address(this), EPOCH));
        ls = s.listings();
        agent = vm.addr(AGENT_PK);
        alice = vm.addr(ALICE_PK);
        copier = vm.addr(COPIER_PK);
        mallory = vm.addr(MALLORY_PK);
        usdc.faucet(payer, 1_000 ether);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(1_000 ether);
        s.authorizeAgent(agent, 1_000 ether, 0);
        vm.stopPrank();
        // Bonds filled to the opening price, so nothing is withheld and a claim's 55% vests whole.
        for (uint256 i; i < 3; ++i) {
            address w = [alice, copier, mallory][i];
            unb.faucet(w, BOND_OPEN);
            vm.startPrank(w);
            unb.approve(address(s), type(uint256).max);
            s.postBond(BOND_OPEN);
            vm.stopPrank();
        }
    }

    // ── listings

    /// The identity a wallet lists under: on a chain with no registry, the wallet itself.
    function _agentId(address w) internal view virtual returns (string memory) {
        return vm.toLowercase(vm.toString(w));
    }

    function _listing(address w, string memory content) internal view returns (Listings.Listing memory) {
        return Listings.Listing({
            routeId: "a1b2c3",
            site: SITE,
            contentId: content,
            agentId: _agentId(w),
            version: 1,
            supersedes: "",
            terms: keccak256("terms")
        });
    }

    function _sig(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        return abi.encodePacked(r, ss, v);
    }

    /// Posts one root over `listings`, signed by `pks`, and returns each shown at its place in it. The root is posted in
    /// the current block, and the chain then moves on a block.
    function _post(Listings.Listing[] memory listings, uint256[] memory pks)
        internal
        returns (Listings.Shown[] memory out)
    {
        bytes32[] memory leaves = new bytes32[](listings.length);
        for (uint256 i; i < listings.length; ++i) {
            leaves[i] = ls.leafOf(ls.digest(listings[i]));
        }
        bytes32 root = PosMerkle.root(leaves);
        s.postRoot(root);
        vm.roll(block.number + 1);
        out = new Listings.Shown[](listings.length);
        for (uint256 i; i < listings.length; ++i) {
            out[i] = Listings.Shown(listings[i], _sig(pks[i], ls.digest(listings[i])), root, i, PosMerkle.proof(leaves, i));
        }
    }

    /// One listing of `content` by the wallet of `pk`, alone under a root of three (two other contents beside it).
    function _postOne(uint256 pk, string memory content) internal returns (Listings.Shown memory) {
        Listings.Listing[] memory l = new Listings.Listing[](3);
        uint256[] memory pks = new uint256[](3);
        l[0] = _listing(vm.addr(pk), "sha256:other-1");
        l[1] = _listing(vm.addr(pk), content);
        l[2] = _listing(vm.addr(pk), "sha256:other-2");
        (pks[0], pks[1], pks[2]) = (pk, pk, pk);
        return _post(l, pks)[1];
    }

    function _one(Listings.Shown memory x) internal pure returns (Listings.Shown[] memory a) {
        a = new Listings.Shown[](1);
        a[0] = x;
    }

    function _none() internal pure returns (Listings.Shown[] memory a) {
        a = new Listings.Shown[](0);
    }

    // ── claims

    struct Batch {
        LeanSettlement.Voucher[] vs;
        bytes[] sigs;
        LeanSettlement.Line[] lines;
        bytes32[][] proofs;
    }

    /// A batch of one passed line of `amount` on `entryId`, under a voucher running on from the epoch's last.
    function _batch(bytes32 entryId, uint256 amount) internal returns (Batch memory b) {
        b.lines = new LeanSettlement.Line[](1);
        b.lines[0] = LeanSettlement.Line(nextIndex++, entryId, amount, true, new address[](0));
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = s.lineLeaf(b.lines[0]);
        uint64 e = s.epoch();
        LeanSettlement.Voucher memory v =
            LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, Merkle.root(leaves));
        b.vs = new LeanSettlement.Voucher[](1);
        b.vs[0] = v;
        b.sigs = new bytes[](1);
        b.sigs[0] = _sig(AGENT_PK, s.voucherDigest(v));
        b.proofs = new bytes32[][](1);
        b.proofs[0] = Merkle.proof(leaves, 0);
    }

    function _claimWith(Listings.Shown[] memory shown, bytes32 entryId, uint256 amount) internal {
        Batch memory b = _batch(entryId, amount);
        ls.showAndClaim(shown, b.vs, b.sigs, b.lines, b.proofs);
    }

    function earned(address w) internal view returns (uint256) {
        return s.vestingOf(w) + s.vestedOf(w);
    }

    function _id(string memory content) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", content));
    }
}

contract ListingsTest is ListingsBase {
    // ─────────────────────────────────────────── first claim

    /// A listing nobody wrote to the chain is learned at its first claim: the claim carries it, its signature and its
    /// place in a posted root, and the line pays its contributor, the escrow of the site it names and the rest.
    function test_firstClaim_creditsTheSignedListing_andPaysItsContributor() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        assertEq(ls.entryIdOf(CONTENT), id);
        (address before,,,) = s.entry(id);
        assertEq(before, address(0), "nothing on chain before the claim");

        _claimWith(_one(a), id, 10 ether);

        (address c, bytes32 dh,, bool live) = s.entry(id);
        assertEq(c, alice);
        assertEq(dh, keccak256("shop.example"), "the site, in its canonical form");
        assertTrue(live);
        (address cc, uint64 at, uint24 leaf) = ls.placeOf(id);
        assertEq(cc, alice);
        assertEq(at, s.rootBlock(a.root));
        assertEq(leaf, 1);
        assertEq(earned(alice), 5.5 ether);
        assertEq(s.escrow(keccak256("shop.example")), 3 ether);
        assertEq(usdc.balanceOf(platform), 0.5 ether);
        (, uint256 base,,,,,) = s.bondOf(alice);
        assertEq(base, BOND_OPEN, "the first credit joins the contributor, fixing its base price (R6.10)");
    }

    /// Later claims need no listing: the entry is known.
    function test_laterClaims_needNoListing() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        _claimWith(_one(a), _id(CONTENT), 10 ether);
        _claimWith(_none(), _id(CONTENT), 10 ether);
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        assertEq(earned(alice), 16.5 ether);
    }

    /// A line on a content nobody has shown a listing for is refused, as an unknown entry always was.
    function test_aClaimWithoutAListing_isRefused() public {
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        ls.showAndClaim(_none(), b.vs, b.sigs, b.lines, b.proofs);
    }

    // ─────────────────────────────────────────── earliest root wins

    /// A copy posted later and claimed first takes the credit only until anyone shows the original's earlier root;
    /// later claims then pay the original's contributor, and claims already made stay paid.
    function test_correctCredit_movesLaterClaimsToTheEarliestRoot() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);

        _claimWith(_one(copy), id, 10 ether);
        assertEq(earned(copier), 5.5 ether);

        vm.expectEmit(address(ls));
        emit Listings.Credited(id, alice, original.root, s.rootBlock(original.root), 1, copier);
        vm.prank(makeAddr("anyone"));
        ls.correctCredit(original);

        (address c,,,) = s.entry(id);
        assertEq(c, alice);
        _claimWith(_none(), id, 10 ether);
        assertEq(earned(alice), 5.5 ether, "the next claim pays the original");
        assertEq(earned(copier), 5.5 ether, "what the copy was paid stays");

        // The copy can't take it back: its root is later.
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(copy);
        // Nor does the original's own listing move it again.
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(original);
    }

    /// A first claim that carries the original while a copy holds the credit corrects it in the same call; one that
    /// carries a later copy while the original holds it changes nothing and still claims.
    function test_aClaimCarryingAnEarlierListing_correctsTheCredit_aLaterOneIsIgnored() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 10 ether);
        _claimWith(_one(original), id, 10 ether);
        assertEq(earned(alice), 5.5 ether);
        _claimWith(_one(copy), id, 10 ether);
        assertEq(earned(alice), 11 ether);
        assertEq(earned(copier), 5.5 ether);
    }

    /// A later listing isn't checked at all: a claim that carries one with a bad signature still claims.
    function test_aLaterListing_isNotChecked() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory forged = _postOne(COPIER_PK, CONTENT);
        forged.sig = _sig(MALLORY_PK, ls.digest(forged.listing));
        _claimWith(_one(original), _id(CONTENT), 10 ether);
        _claimWith(_one(forged), _id(CONTENT), 10 ether);
        assertEq(earned(alice), 11 ether);
    }

    /// In one root, the lower leaf index is the earlier listing (R2.18's tie-break).
    function test_inOneRoot_theLowerLeafIsEarlier() public {
        Listings.Listing[] memory l = new Listings.Listing[](3);
        uint256[] memory pks = new uint256[](3);
        l[0] = _listing(alice, CONTENT);
        l[1] = _listing(alice, "sha256:other");
        l[2] = _listing(copier, CONTENT);
        (pks[0], pks[1], pks[2]) = (ALICE_PK, ALICE_PK, COPIER_PK);
        Listings.Shown[] memory shown = _post(l, pks);
        ls.show(_one(shown[2]));
        (address c,,) = ls.placeOf(_id(CONTENT));
        assertEq(c, copier);
        ls.correctCredit(shown[0]);
        (c,,) = ls.placeOf(_id(CONTENT));
        assertEq(c, alice);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(shown[2]);
    }

    /// A root posted again keeps its first block, so re-posting can't make a copy earlier.
    function test_repostingARoot_neverMovesItsBlock() public {
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        uint64 first = s.rootBlock(copy.root);
        vm.roll(block.number + 50);
        s.postRoot(copy.root);
        assertEq(s.rootBlock(copy.root), first);
    }

    function test_correctCredit_needsACredit() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        vm.expectRevert(Listings.NotCredited.selector);
        ls.correctCredit(a);
    }

    // ─────────────────────────────────────────── forgeries and bad proofs

    /// A listing naming Alice's identity but signed by another key credits nobody: the signer must be the identity's
    /// wallet. One signed under another deployment's domain fails the same way.
    function test_aForgedSignature_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        a.sig = _sig(MALLORY_PK, ls.digest(a.listing));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a));

        // Signed by Alice, over another listing's digest.
        Listings.Listing memory other = _listing(alice, CONTENT);
        other.routeId = "elsewhere";
        a.sig = _sig(ALICE_PK, ls.digest(other));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a));

        // A signature that doesn't parse.
        a.sig = hex"1234";
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a));
    }

    /// Mallory signs a listing of Alice's content under her own identity: that is a copy, credited to Mallory and only
    /// while it is the earliest; changing the identity it names after signing breaks the signature.
    function test_aListingIsCreditedOnlyToItsSigner() public {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(mallory, CONTENT);
        pks[0] = MALLORY_PK;
        Listings.Shown memory m = _post(l, pks)[0];
        m.listing.agentId = _agentId(alice);
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(m));
    }

    function test_aWrongProof_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory w = a;

        w.index = 0; // the right siblings, the wrong place
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w));

        w = _postOne(ALICE_PK, CONTENT);
        w.proof[0] = keccak256("not the sibling");
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w));

        w = _postOne(ALICE_PK, CONTENT);
        w.index = 1 + (1 << w.proof.length); // past the tree's depth, aliasing leaf 1
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w));

        w = _postOne(ALICE_PK, CONTENT);
        w.root = keccak256("never posted");
        vm.expectRevert(Listings.NotPosted.selector);
        ls.show(_one(w));

        // The listing changed after it was proven: its leaf is no longer under the root.
        w = _postOne(ALICE_PK, CONTENT);
        w.listing.site = "evil.example";
        w.sig = _sig(ALICE_PK, ls.digest(w.listing));
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w));
    }

    function test_aMalformedIdentity_isRejected() public {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, CONTENT);
        l[0].agentId = "42";
        pks[0] = ALICE_PK;
        Listings.Shown memory a = _post(l, pks)[0];
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.show(_one(a));
        assertEq(ls.walletOf(vm.toString(alice)), alice, "checksummed hex reads too");
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf("0x00000000000000000000000000000000000000zz");
    }

    function test_aBadSite_isRejected() public {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, CONTENT);
        l[0].site = "not a host/";
        pks[0] = ALICE_PK;
        Listings.Shown memory a = _post(l, pks)[0];
        vm.expectRevert(LeanSettlement.BadDomain.selector);
        ls.show(_one(a));
    }

    // ─────────────────────────────────────────── the route pools (R6.24 to R6.27)

    function _claimN(bytes32 id, uint256 n, uint256 amount) internal {
        for (uint256 i; i < n; ++i) {
            Batch memory b = _batch(id, amount);
            s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        }
    }

    /// A listing's entry feeds the pool of the route it names, under the key the node lists and holds the route by.
    function test_aListingsEntryServesTheRouteItNames() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        _claimWith(_one(a), _id(CONTENT), 10 ether);
        (bytes32 route, uint256 passed) = s.entryRoute(_id(CONTENT));
        assertEq(route, ls.routeKeyOf("a1b2c3"));
        assertEq(route, keccak256("unbrowse/entry/a1b2c3"), "chain::entry_id(route_id)");
        assertEq(passed, 1);
    }

    /// Two wallets with entries on one route, both past the gate, share its pool in proportion to their stake, from any
    /// entry's lines (R6.26, `UnbPool.pool_payouts_within_pool`).
    function test_twoStakersShareTheRoutesPoolProRata() public {
        bytes32 route = ls.routeKeyOf("a1b2c3");
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory c = _postOne(COPIER_PK, "sha256:a-copy-with-other-bytes");
        _claimWith(_one(a), _id(CONTENT), 1 ether);
        _claimWith(_one(c), _id("sha256:a-copy-with-other-bytes"), 1 ether);
        _claimN(_id(CONTENT), 19, 1 ether);
        _claimN(_id("sha256:a-copy-with-other-bytes"), 19, 1 ether);
        RouteStakes sta3 = s.stakes();
        vm.prank(alice);
        sta3.stakeOn(route, 3 ether);
        RouteStakes stc1 = s.stakes();
        vm.prank(copier);
        stc1.stakeOn(route, 1 ether);
        vm.warp(block.timestamp + EPOCH);
        nextIndex = 0;

        uint256 aliceBefore = earned(alice);
        uint256 copierBefore = earned(copier);
        _claimN(_id(CONTENT), 1, 100 ether); // c = 55: 38.5 to alice's entry, 16.5 to the pool
        assertEq(earned(alice) - aliceBefore, 38.5 ether);
        assertEq(earned(copier), copierBefore, "the copier's entry served nothing");
        (,, uint256 aliceOwed) = s.stakes().stakeOf(route, alice);
        (,, uint256 copierOwed) = s.stakes().stakeOf(route, copier);
        assertApproxEqAbs(aliceOwed, 12.375 ether, 1, "three quarters of the pool");
        assertApproxEqAbs(copierOwed, 4.125 ether, 1, "one quarter");
        (,,, uint256 held) = s.stakes().routePool(route);
        assertLe(aliceOwed + copierOwed, held);
        // R6.28: alice took at most c on the line, as server and staker together.
        assertLe(38.5 ether + aliceOwed, 55 ether);
    }

    /// When a credit moves an entry past the gate to an earlier listing, the wallet it leaves has no entry past the gate
    /// there any more, so its stake stops counting; the original starts the gate again from zero (R6.27).
    function test_aCreditMovedAwayTakesTheGateWithIt() public {
        bytes32 route = ls.routeKeyOf("a1b2c3");
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 1 ether);
        _claimN(id, 19, 1 ether);
        assertEq(s.stakes().gatesOf(route, copier), 1, "the copy passed the gate");
        RouteStakes stc2 = s.stakes();
        vm.prank(copier);
        stc2.stakeOn(route, 2 ether);
        vm.warp(block.timestamp + EPOCH);
        nextIndex = 0;
        (uint256 counted,,,) = s.stakes().routePool(route);
        assertEq(counted, 2 ether);

        ls.correctCredit(original);
        assertEq(s.stakes().gatesOf(route, copier), 0);
        (counted,,,) = s.stakes().routePool(route);
        assertEq(counted, 0, "the copier's stake stops counting");
        (, uint256 passed) = s.entryRoute(id);
        assertEq(passed, 0, "the original's count starts again");
        uint256 before = earned(alice);
        _claimN(id, 1, 10 ether);
        assertEq(earned(alice) - before, 5.5 ether, "no counted stake: the entry takes all of c");
    }

    /// Only Listings credits entries on Settlement.
    function test_creditEntry_isListingsAlone() public {
        vm.prank(mallory);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.creditEntry(_id(CONTENT), mallory, keccak256("shop.example"), keccak256("unbrowse/entry/r"));
    }

    // ─────────────────────────────────────────── the legacy path

    /// listEntry still lists, and a claim on a listed entry still pays, with no listing shown.
    function test_legacyListEntry_stillLists_andClaims() public {
        bytes32 id = keccak256("unbrowse/entry/a1b2c3");
        vm.prank(alice);
        s.listEntry(id, "shop.example", "a route");
        _claimWith(_none(), id, 10 ether);
        assertEq(earned(alice), 5.5 ether);
        vm.prank(alice);
        s.delistEntry(id);
        (,,, bool live) = s.entry(id);
        assertFalse(live);
    }

    /// A copier who writes a gossiped content's id with listEntry before its first claim holds it only until a listing
    /// is shown: a credit shown by listing outranks a listEntry.
    function test_aListingShown_outranksAListEntryOnTheSameId() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        vm.prank(copier);
        s.listEntry(id, "copy.example", "a copy");
        _claimWith(_one(a), id, 10 ether);
        (address c, bytes32 dh,,) = s.entry(id);
        assertEq(c, alice);
        assertEq(dh, keccak256("shop.example"));
        assertEq(earned(alice), 5.5 ether);
        assertEq(earned(copier), 0);
        // And the copier can't listEntry over it.
        vm.prank(copier);
        vm.expectRevert(LeanSettlement.EntryTaken.selector);
        s.listEntry(id, "copy.example", "a copy");
    }

    // ─────────────────────────────────────────── gas

    /// What listing costs each way, for docs/LISTINGS.md, as the gas each call used (`vm.lastCallGas`, the callee's own,
    /// without the 21,000 a transaction starts at or its calldata): before, a listEntry per listing; after, one root for
    /// any number of listings and a first claim that carries the listing.
    function test_gas_listingBeforeAndAfter() public {
        // Before: listEntry, the first (joins the network) and a later one.
        vm.prank(alice);
        s.listEntry(keccak256("unbrowse/entry/first"), "shop.example", "a route that finds products");
        emit log_named_uint("listEntry, first route (joins)", vm.lastCallGas().gasTotalUsed);
        vm.prank(alice);
        s.listEntry(keccak256("unbrowse/entry/later"), "shop.example", "a route that finds products");
        emit log_named_uint("listEntry, a later route", vm.lastCallGas().gasTotalUsed);

        // After: a root, then the first claim on a listing of an identity that has joined, and of one that hasn't.
        s.postRoot(keccak256("a root"));
        emit log_named_uint("postRoot", vm.lastCallGas().gasTotalUsed);
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory c = _postOne(COPIER_PK, "sha256:another");

        // A claim on a listed entry, once to warm what every claim of the epoch writes (the earner's vesting bucket,
        // the site's escrow, the pool), then measured.
        vm.prank(alice);
        s.listEntry(_id("sha256:plain"), "shop.example", "x");
        Batch memory b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        uint256 plain = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("claimBatch, one line on a known entry", plain);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), b.vs, b.sigs, b.lines, b.proofs);
        uint256 first = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("showAndClaim, first claim carrying the listing (joined)", first);
        emit log_named_uint("  of which the listing", first - plain);

        b = _batch(_id("sha256:another"), 10 ether);
        ls.showAndClaim(_one(c), b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("showAndClaim, first claim carrying the listing (joins)", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("claimBatch, a later line on the credited content", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("showAndClaim, carrying a listing already credited", vm.lastCallGas().gasTotalUsed);

        Listings.Shown memory o = _postOne(ALICE_PK, "sha256:third");
        ls.show(_one(o));
        emit log_named_uint("show alone (joined)", vm.lastCallGas().gasTotalUsed);
        emit log_named_uint("calldata bytes of one listing shown", abi.encode(_one(a)).length);
    }

    // ─────────────────────────────────────────── the earliest wins, whatever the order shown

    /// However many listings of one content are posted, in whatever roots and order, and shown in whatever order, the
    /// credit ends on the earliest shown: lowest root block, then lowest leaf.
    function testFuzz_theCreditEndsOnTheEarliestShown(uint256 seed) public {
        uint256 n = 2 + seed % 5;
        Listings.Shown[] memory shown = new Listings.Shown[](n);
        address[] memory by = new address[](n);
        uint256[3] memory keys = [ALICE_PK, COPIER_PK, MALLORY_PK];
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            uint256 pk = keys[r % 3];
            // Each listing sits at a random place among a few others in its own root.
            uint256 width = 1 + (r >> 8) % 6;
            uint256 at = (r >> 16) % width;
            Listings.Listing[] memory l = new Listings.Listing[](width);
            uint256[] memory pks = new uint256[](width);
            for (uint256 j; j < width; ++j) {
                l[j] = _listing(vm.addr(pk), j == at ? CONTENT : string.concat("sha256:filler-", vm.toString(i * 8 + j)));
                pks[j] = pk;
            }
            // Some roots share a block.
            if ((r >> 24) % 3 == 0 && i > 0) vm.roll(block.number - 1);
            shown[i] = _post(l, pks)[at];
            by[i] = vm.addr(pk);
        }
        uint256 best;
        for (uint256 i = 1; i < n; ++i) {
            if (_before(shown[i], shown[best])) best = i;
        }
        // Show them in a shuffled order, each by show (which never fails for a later one).
        for (uint256 k; k < n; ++k) {
            uint256 i = (k * 7 + seed % n) % n;
            ls.show(_one(shown[i]));
            for (uint256 j; j < n; ++j) {
                ls.show(_one(shown[(i + j) % n]));
            }
        }
        (address c, uint64 blk, uint24 leaf) = ls.placeOf(_id(CONTENT));
        assertEq(blk, s.rootBlock(shown[best].root));
        assertEq(leaf, shown[best].index);
        // Two roots posted in one block can hold the content at the same index: a tie the spec doesn't break, kept by
        // whichever was shown first. The credit is one of the tied.
        bool tied;
        for (uint256 i; i < n; ++i) {
            if (!_before(shown[i], shown[best]) && !_before(shown[best], shown[i]) && by[i] == c) tied = true;
        }
        assertTrue(tied, "credited to a listing at the earliest place");
        (address e,,,) = s.entry(_id(CONTENT));
        assertEq(e, c, "Settlement pays whom Listings credits");
    }

    function _before(Listings.Shown memory a, Listings.Shown memory b) internal view returns (bool) {
        uint64 x = s.rootBlock(a.root);
        uint64 y = s.rootBlock(b.root);
        return x < y || (x == y && a.index < b.index);
    }
}

/// The same, on a chain with an ERC-8004 registry: a listing names its contributor by `agentId`, and its signer must be
/// that identity's owner now.
contract ListingsErc8004Test is ListingsBase {
    MockIdentityRegistry reg;

    function _registry() internal override returns (IIdentityRegistry) {
        reg = new MockIdentityRegistry();
        return reg;
    }

    function setUp() public override {
        super.setUp();
        reg.mint(42, alice);
        reg.mint(7, copier);
        reg.mint(1000, mallory);
    }

    function _agentId(address w) internal view override returns (string memory) {
        return w == alice ? "42" : w == copier ? "7" : w == mallory ? "1000" : "0";
    }

    function test_theIdentitysOwner_isCredited() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        _claimWith(_one(a), _id(CONTENT), 10 ether);
        (address c,,,) = s.entry(_id(CONTENT));
        assertEq(c, alice);
        assertEq(address(ls.identity()), address(reg));
    }

    /// A listing that names Alice's identity but is signed by Mallory's key is refused.
    function test_anotherKeyForTheIdentity_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        a.sig = _sig(MALLORY_PK, ls.digest(a.listing));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a));
    }

    /// The signer is checked against the identity's owner at the time it is shown: a moved identity's old key no longer
    /// speaks for it (R6.21).
    function test_aMovedIdentity_isReadAsItsNewOwner() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        reg.mint(42, mallory);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a));
    }

    function test_anUnknownOrMiswrittenIdentity_isRejected() public {
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf("99");
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf("042");
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf("4x2");
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf("");
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.walletOf(vm.toString(alice));
        assertEq(ls.walletOf("42"), alice);
    }
}
