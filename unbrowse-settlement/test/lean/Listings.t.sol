// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {booksFor, JUROR_STAKE} from "../utils/Stakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Listings, IIdentityRegistry} from "../../src/lean/Listings.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {Merkle} from "../utils/Merkle.sol";
import {PosMerkle} from "../utils/PosMerkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";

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
    /// The stake each lister tops up at the start, on a route of its own that nobody calls (`HOME`): its bond.
    uint256 constant OWN_STAKE = 10 ether;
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
    /// A route nobody calls, which the listers' own top-ups are staked on.
    bytes32 constant HOME = keccak256("unbrowse/entry/home");
    address payer = makeAddr("payer");
    uint256 constant PAYER_PK = uint256(keccak256("payer"));
    address platform = makeAddr("platform");
    address agent;
    address alice;
    address copier;
    address mallory;

    string constant CONTENT = "sha256:abababababababababababababababababababababababababababababababab";
    /// A listing's terms in full, as the node writes them (`listing.rs`, canonical JSON): a price of one unit, so every
    /// paid line carrying the listing is a check (R6.29).
    bytes constant TERMS =
        '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';
    /// entry id => the first listing posted of its content, which claims carry as the entry's (R6.29).
    mapping(bytes32 => Listings.Shown) internal _shownFor;
    string constant SITE = "Shop.Example.";

    /// Lines claimed so far this epoch, so each claim's voucher runs on from the last.
    uint256 nextIndex;

    function _registry() internal virtual returns (IIdentityRegistry) {
        return IIdentityRegistry(address(0));
    }

    /// The route stakes Settlement is made with, as the deployer's next contract but one; their court checks leak
    /// proofs with SP1's mock verifier unless a suite names another.
    function _books() internal virtual returns (RouteStakes, Domains) {
        return booksFor(address(this), EPOCH, TestZone.anchors(), 14);
    }

    function setUp() public virtual {
        vm.warp(TestZone.T);
        vm.roll(TestZone.T);
        unb = new UNB();
        usdc = new USDC(18);
        pool = new UnbPool(usdc, unb);
        usdc.faucet(address(this), SEED);
        unb.faucet(address(this), SEED);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(SEED, SEED, 0, address(this));
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
        IIdentityRegistry registry = _registry();
        (RouteStakes books, Domains dm) = _books();
        s = new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, registry, books, dm, address(0));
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
        // Each lister tops up a bond of its own, staked on `HOME` (R6.23). Half of every claim of a wallet that lists is
        // withheld and staked on its routes all the same (R6.8): `earned` counts it with what vests.
        RouteStakes st_ = s.stakes();
        for (uint256 i; i < 3; ++i) {
            address w = [alice, copier, mallory][i];
            unb.faucet(w, OWN_STAKE);
            vm.startPrank(w);
            unb.approve(address(s), type(uint256).max);
            st_.stakeOn(HOME, OWN_STAKE);
            vm.stopPrank();
        }
        vm.recordLogs();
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
            terms: keccak256(TERMS)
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
            bytes32 id = _id(listings[i].contentId);
            if (_shownFor[id].root == 0) _shownFor[id] = out[i];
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

    /// Lists `content` for the wallet of `pk` on route `routeId` of `site`: signed, under a root of its own, and shown,
    /// as every entry is listed. Returns its entry.
    function _listAs(uint256 pk, string memory routeId, string memory site, string memory content)
        internal
        returns (bytes32)
    {
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(vm.addr(pk), content);
        (one[0].routeId, one[0].site) = (routeId, site);
        uint256[] memory pks = new uint256[](1);
        pks[0] = pk;
        ls.show(_post(one, pks));
        return _id(content);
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
        b.lines[0] = LeanSettlement.Line(nextIndex++, entryId, amount, true, new address[](0), 0);
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = s.lineLeaf(b.lines[0]);
        uint64 e = s.epoch();
        LeanSettlement.Voucher memory v =
            LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, 0, 0, Merkle.root(leaves));
        b.vs = new LeanSettlement.Voucher[](1);
        b.vs[0] = v;
        b.sigs = new bytes[](1);
        b.sigs[0] = _sig(AGENT_PK, s.voucherDigest(v));
        b.proofs = new bytes32[][](1);
        b.proofs[0] = Merkle.proof(leaves, 0);
    }

    /// Claims a line, carrying `shown` with their terms in full.
    function _claimWith(Listings.Shown[] memory shown, bytes32 entryId, uint256 amount) internal {
        Batch memory b = _batch(entryId, amount);
        bytes[] memory terms = new bytes[](shown.length);
        for (uint256 i; i < shown.length; ++i) {
            terms[i] = TERMS;
        }
        ls.showAndClaim(shown, terms, b.vs, b.sigs, b.lines, b.proofs);
    }

    /// The payer pays one line of `amount` on `entryId` and submits it through the court's `check`, carrying listing
    /// `l` signed by `signerPk` and `terms` (R6.29); reverts with `err` when it isn't zero.
    function _courtCheck(bytes32 entryId, uint256 amount, Listings.Listing memory l, uint256 signerPk, bytes memory terms, bytes4 err)
        internal
    {
        Batch memory b = _batch(entryId, amount);
        FraudCourt court_ = s.stakes().court();
        bytes memory stakerSig = _sig(PAYER_PK, s.stakes().court().payerDigest(payer, payer));
        bytes memory lsig = _sig(signerPk, ls.digest(l));
        vm.prank(payer);
        if (err != bytes4(0)) vm.expectRevert(err);
        court_.check(b.vs[0], b.sigs[0], b.lines[0], b.proofs[0], payer, stakerSig, l, lsig, terms);
    }

    /// What claims credit `w`: what vests, plus the USDC withheld from them and staked on their routes as UNB (R6.9),
    /// read from Settlement's `BondWithheld` logs since the last read.
    function earned(address w) internal returns (uint256) {
        Vm.Log[] memory logs = vm.getRecordedLogs();
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter != address(s) || logs[i].topics[0] != LeanSettlement.BondWithheld.selector) continue;
            (uint256 usdcIn,,) = abi.decode(logs[i].data, (uint256, uint256, uint256));
            _withheldUsdc[address(uint160(uint256(logs[i].topics[1])))] += usdcIn;
        }
        return s.vestingOf(w) + s.vestedOf(w) + _withheldUsdc[w];
    }

    mapping(address => uint256) internal _withheldUsdc;

    /// `w`'s bond: its stake on routes, all its own (R6.16 forfeits it, R6.32 pays a quarter of it).
    function _own(address w) internal view returns (uint256 o) {
        (o,,,,) = s.bondOf(w);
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
        (,,, bool joined,) = s.bondOf(alice);
        assertTrue(joined, "the first credit joins the contributor, paying nothing (R6.8)");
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
        ls.showAndClaim(_none(), new bytes[](0), b.vs, b.sigs, b.lines, b.proofs);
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
        vm.expectRevert(FixedDNSSEC.BadDomain.selector);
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
        bytes32 route = s.entryRoute(_id(CONTENT));
        assertEq(route, ls.routeKeyOf("a1b2c3"));
        assertEq(route, keccak256("unbrowse/entry/a1b2c3"), "chain::entry_id(route_id)");
    }

    /// Two wallets with entries on one route, each verifying it by serving, share its pool in proportion to their weight
    /// (their stake, the withheld halves weighing early, R6.38), from any entry's lines (R6.26, R6.27,
    /// `UnbPool.pool_payouts_within_pool`).
    function test_twoStakersShareTheRoutesPoolProRata() public {
        bytes32 route = ls.routeKeyOf("a1b2c3");
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory c = _postOne(COPIER_PK, "sha256:a-copy-with-other-bytes");
        _claimWith(_one(a), _id(CONTENT), 1 ether);
        _claimWith(_one(c), _id("sha256:a-copy-with-other-bytes"), 1 ether);
        RouteStakes sta3 = s.stakes();
        unb.faucet(alice, 3 ether);
        vm.prank(alice);
        sta3.stakeOn(route, 3 ether);
        unb.faucet(copier, 1 ether);
        vm.prank(copier);
        sta3.stakeOn(route, 1 ether);
        // Each entry serving a claimed line is its wallet's check on the route.
        _claimN(_id(CONTENT), 1, 1 ether);
        _claimN(_id("sha256:a-copy-with-other-bytes"), 1, 1 ether);
        vm.roll(vm.getBlockNumber() + EPOCH);

        // Each holds what it staked and the withheld halves of its earlier claims, staked there too (R6.9).
        (uint256 aliceStake,,) = s.stakes().weightOf(route, alice);
        (uint256 copierStake,,) = s.stakes().weightOf(route, copier);
        uint256 aliceBefore = earned(alice);
        uint256 copierBefore = earned(copier);
        _claimN(_id(CONTENT), 1, 100 ether); // c = 55: 38.5 to alice's entry, 16.5 to the pool
        assertEq(earned(alice) - aliceBefore, 38.5 ether);
        assertEq(earned(copier), copierBefore, "the copier's entry served nothing");
        (,, uint256 aliceOwed) = s.stakes().stakeOf(route, alice);
        (,, uint256 copierOwed) = s.stakes().stakeOf(route, copier);
        assertApproxEqAbs(aliceOwed, 16.5 ether * aliceStake / (aliceStake + copierStake), 2, "pro rata to alice's weight");
        assertApproxEqAbs(copierOwed, 16.5 ether * copierStake / (aliceStake + copierStake), 2, "and the copier's");
        (,,, uint256 held) = s.stakes().routePool(route);
        assertLe(aliceOwed + copierOwed, held);
        // R6.28: alice took at most c on the line, as server and staker together.
        assertLe(38.5 ether + aliceOwed, 55 ether);
    }

    /// A credit moved to an earlier listing moves the entry's lines, and so the checks they make, to the original's
    /// wallet. The copier's stake is its own and stays; it counts until its last check lapses (R6.27).
    function test_aCreditMovedAwayEndsTheCopiersChecks() public {
        bytes32 route = ls.routeKeyOf("a1b2c3");
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 1 ether);
        RouteStakes stc2 = s.stakes();
        unb.faucet(copier, 2 ether);
        vm.prank(copier);
        stc2.stakeOn(route, 2 ether);
        _claimN(id, 1, 1 ether); // the copier's check
        vm.roll(vm.getBlockNumber() + EPOCH);
        // Its weight there: the 2 it staked and the withheld half of its first claim (R6.9), weighing early (R6.38).
        (uint256 copierStake,,) = stc2.weightOf(route, copier);
        (uint256 counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake);

        ls.correctCredit(original);
        (counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake, "the stake is the copier's, and its check still holds");
        // Alice's entry serves from now on; the copier no longer checks the route, and its stake keeps counting: a
        // check is not a timer (spec §91).
        vm.roll(vm.getBlockNumber() + 3 * EPOCH);
        (counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake, "checked once, its stake still counts");
        uint256 before = earned(alice);
        _claimN(id, 1, 10 ether);
        assertEq(earned(alice) - before, 5.5 ether * 7000 / 10_000, "the entry takes 70% of c, the pool the rest");
    }

    /// Only Listings credits entries on Settlement.
    function test_creditEntry_isListingsAlone() public {
        vm.prank(mallory);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.creditEntry(_id(CONTENT), mallory, keccak256("shop.example"), keccak256("unbrowse/entry/r"));
    }

    // ─────────────────────────────────────────── gas

    /// What listing costs each way, for docs/LISTINGS.md, as the gas each call used (`vm.lastCallGas`, the callee's own,
    /// without the 21,000 a transaction starts at or its calldata): before, a listEntry per listing; after, one root for
    /// any number of listings and a first claim that carries the listing.
    function test_gas_listingBeforeAndAfter() public {
        // After: a root, then the first claim on a listing of an identity that has joined, and of one that hasn't.
        s.postRoot(keccak256("a root"));
        emit log_named_uint("postRoot", vm.lastCallGas().gasTotalUsed);
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory c = _postOne(COPIER_PK, "sha256:another");

        // A claim on a listed entry, once to warm what every claim of the epoch writes (the earner's vesting bucket,
        // the site's escrow, the pool), then measured.
        _listAs(ALICE_PK, "plain-route", SITE, "sha256:plain");
        Batch memory b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        uint256 plain = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("claimBatch, one line on a known entry", plain);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
        uint256 first = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("showAndClaim, first claim carrying the listing (joined)", first);
        emit log_named_uint("  of which the listing", first - plain);

        b = _batch(_id("sha256:another"), 10 ether);
        ls.showAndClaim(_one(c), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("showAndClaim, first claim carrying the listing (joins)", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("claimBatch, a later line on the credited content", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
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

    /// D-3 (2026-11-02 audit): a squatter that pre-posted a root over a guessed body can't take the entry from its
    /// credited builder once the credit is final, through `correctCredit` or `show`.
    function test_aFinalCreditCantBeTakenByAnEarlierRoot() public {
        Listings.Shown memory squat = _postOne(COPIER_PK, CONTENT); // a guessed body, never served
        vm.roll(block.number + 1);
        Listings.Shown memory real = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(real), id, 10 ether);
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(squat);
        ls.show(_one(squat));
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the builder keeps its entry");
    }

    /// External security review round 3, 2026-11-04: the credit window opens only at a claim that pays the entry's
    /// use, as Settlement counts one (R6.27). A copier whose claim carries its copy with a line that pays nothing, or a
    /// line it pays itself, starts no clock: long after the window would have closed, the original's earlier listing
    /// still takes the credit back.
    function test_aZeroOrSelfPaidLineNeverMakesACopysCreditFinal() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 0); // a line of nothing, which costs the copier nothing
        // A line the copier pays its own entry, from its own deposit and agent key.
        uint256 copierAgentPk = 0xC0C1;
        usdc.faucet(copier, 100 ether);
        vm.startPrank(copier);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(100 ether);
        s.authorizeAgent(vm.addr(copierAgentPk), 100 ether, 0);
        vm.stopPrank();
        Batch memory b;
        b.lines = new LeanSettlement.Line[](1);
        b.lines[0] = LeanSettlement.Line(nextIndex++, id, 10 ether, true, new address[](0), 0);
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = s.lineLeaf(b.lines[0]);
        uint64 e = s.epoch();
        b.vs = new LeanSettlement.Voucher[](1);
        b.vs[0] = LeanSettlement.Voucher(copier, vm.addr(copierAgentPk), e, 10 ether, 0, 0, Merkle.root(leaves));
        b.sigs = new bytes[](1);
        b.sigs[0] = _sig(copierAgentPk, s.voucherDigest(b.vs[0]));
        b.proofs = new bytes32[][](1);
        b.proofs[0] = Merkle.proof(leaves, 0);
        bytes[] memory terms = new bytes[](1);
        terms[0] = TERMS;
        ls.showAndClaim(_one(copy), terms, b.vs, b.sigs, b.lines, b.proofs);
        (address c,,,) = s.entry(id);
        assertEq(c, copier, "the copy is credited for now");
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        ls.correctCredit(original);
        (c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
    }

    /// R2.18: a credit goes final once its entry has been used and paid for, however the claim reached the chain. The node
    /// shows a listing bare and claims plainly from then on, so a window only `showAndClaim` opened would never open, and
    /// a root posted earlier could take the entry from its established builder for good (audit D-3 again).
    function test_aCreditGoesFinalAfterAPaidPlainClaim() public {
        Listings.Shown memory squat = _postOne(MALLORY_PK, CONTENT); // a guessed body, never served
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory real = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        ls.show(_one(real));
        _claimWith(_none(), id, 10 ether); // a plain claim: no listing carried
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(squat);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the builder keeps its entry");
    }

    /// The rule is the use, not the way it was claimed: a plain claim of a line of nothing starts no clock.
    function test_aPlainLineOfNothingOpensNoWindow() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        ls.show(_one(copy));
        _claimWith(_none(), id, 0);
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        ls.correctCredit(original);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
    }

    /// Argus M21: a copier that sets its own fee to one unit and pays one line of it from a second wallet, one the chain
    /// can't link to it, starts no clock: the window opens only once others' paid use reaches the protocol's
    /// `CREDIT_OPEN_USDC`, a sum the copier doesn't set. Long after a window would have closed, the original's earlier
    /// listing still takes its content back; and once paid use reaches the sum, the credit goes final as before.
    function test_aCopiersOwnFeeFloorNeverStartsItsCreditClock() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        vm.prank(copier);
        s.setFee(1); // the copier's own fee floor: one unit
        // `payer` is a wallet the chain can't link to the copier: its second wallet, paying the floor.
        _claimWith(_one(copy), id, 1);
        uint256 open = ls.CREDIT_OPEN_USDC() * 10 ** usdc.decimals();
        assertEq(ls.paidUse(id), 1, "counted, short of the protocol's sum");
        _claimWith(_none(), id, open - 2); // still one unit short
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        uint256 snap = vm.snapshotState();
        ls.correctCredit(original);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
        // Paid use reaching the protocol's sum opens the window, and seven epochs on the credit is final.
        vm.revertToState(snap);
        _claimWith(_none(), id, 1);
        assertEq(ls.paidUse(id), open);
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(original);
    }

    /// `creditPaid` is Settlement's: nobody else starts a content's clock.
    function test_onlySettlementOpensACreditsWindow() public {
        vm.expectRevert(Listings.NotCredited.selector);
        ls.creditPaid(_id(CONTENT), 1e30);
    }

    /// An earlier listing of the contributor's own, naming no site, doesn't turn its route's entry into a skill's: the
    /// site's share of every later line would go to the author (R4.9, R4.13).
    function test_anEarlierListingOfItsOwnNeverChangesAnEntrysKind() public {
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(alice, CONTENT);
        one[0].site = "";
        uint256[] memory pks = new uint256[](1);
        pks[0] = ALICE_PK;
        Listings.Shown memory skill = _post(one, pks)[0];
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory route = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        ls.show(_one(route));
        (, bytes32 before,,) = s.entry(id);
        assertTrue(before != 0, "a route's entry");
        ls.correctCredit(skill);
        (, bytes32 dh,,) = s.entry(id);
        assertEq(dh, before, "still the route's, for its site");
    }

    /// Finding 7b (2026-11-04 review): a copier that shows its later copy before the original's first claim, with no
    /// line paid on it, starts no clock: waiting makes nothing final, and the original's earlier root still takes the
    /// credit however long it is left. The first paid use opens the window, and a squatter can't take the entry once
    /// that is final.
    function test_aCopyShownBeforeTheFirstClaimNeverBecomesFinal() public {
        Listings.Shown memory squat = _postOne(MALLORY_PK, CONTENT); // a guessed body, earlier still
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT); // learned from the original's gossip
        bytes32 id = _id(CONTENT);
        ls.show(_one(copy)); // free, and nothing paid
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        _claimWith(_none(), id, 10 ether); // the first paid use, for the copier, with no listing carried: the clock starts
        assertEq(earned(copier), 5.5 ether);

        ls.correctCredit(original);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the original takes its content back");
        _claimWith(_none(), id, 10 ether);
        assertEq(earned(alice), 5.5 ether, "and is paid from then on");

        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(squat);
        (c,,,) = s.entry(id);
        assertEq(c, alice, "a contested credit is final after the window");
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

    /// R6.16, R6.21: a wallet can't sell or burn its way out of a proof. Moving the identity token between the fraud and
    /// the reveal changes whose key speaks for the identity, not who signed: the wallet the entry is credited to answers.
    function test_anIdentityMovedBeforeTheRevealDoesntEscapeTheProof() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        (uint256 before,,,,) = s.bondOf(alice);
        assertGt(before, 0);
        (uint256 theirs,,,,) = s.bondOf(mallory);
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, "sha256:another-body");
        bytes memory sa = _sig(ALICE_PK, ls.digest(a));
        bytes memory sb = _sig(ALICE_PK, ls.digest(b));
        reg.mint(42, mallory);
        s.stakes().court().reveal(a, sa, b, sb);
        (, uint256 filled,,,) = s.bondOf(alice);
        assertEq(filled, 0, "her bond is forfeited");
        (uint256 kept,,,,) = s.bondOf(mallory);
        assertEq(kept, theirs, "and nothing falls on the identity's new owner");
    }

    /// The other side of it: a key that holds neither the identity nor the credit proves nothing against anyone.
    function test_aMovedIdentityFramesNobody() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, "sha256:another-body");
        bytes memory sa = _sig(MALLORY_PK, ls.digest(a));
        bytes memory sb = _sig(MALLORY_PK, ls.digest(b));
        FraudCourt court = s.stakes().court();
        vm.expectRevert(FraudCourt.BadSignature.selector);
        court.reveal(a, sa, b, sb);
        reg.mint(42, mallory); // now the identity's owner, of an entry credited to Alice
        vm.expectRevert(FraudCourt.NotTheirEntry.selector);
        court.reveal(a, sa, b, sb);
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

/// Fraud proofs (R6.15 (a), R6.16, R6.31 to R6.34, spec §73.1 items 6 to 9 and §73.5): two listings one key signed for
/// one route and one version with different bodies, committed and then revealed to the court.
contract ListingsFraudTest is ListingsBase {
    string constant OTHER = "sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
    uint256 constant FRESH_PK = 0xF2E5;
    bytes32 route;
    RouteStakes st;
    FraudCourt court;
    address reporter = makeAddr("reporter");

    function setUp() public override {
        super.setUp();
        route = ls.routeKeyOf("a1b2c3");
        st = s.stakes();
        court = st.court();
        // Alice's listing of the route is credited and serves lines, so she has claims vesting.
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        // And a bond that opens a proof against the route's backers (`MIN_BACKING_BOND`), staked where nobody calls.
        unb.faucet(alice, 1_000 ether);
        vm.startPrank(alice);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(HOME, 1_000 ether);
        vm.stopPrank();
        // The payer is also a verifier: it stakes on the route, and its lines are its checks.
        unb.faucet(payer, 10 ether);
        vm.startPrank(payer);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(route, 6 ether);
        st.stakeOn(HOME, 4 ether); // the rest of its 10, on a route nobody calls
        vm.stopPrank();
    }

    // ── helpers

    /// Claims `n` lines on `id`, carrying the entry's listing and terms where it has one, so each is the payer's check.
    function _claimN(bytes32 id, uint256 n, uint256 amount) internal {
        for (uint256 i; i < n; ++i) {
            if (_shownFor[id].root != 0) {
                _claimWith(_one(_shownFor[id]), id, amount);
            } else {
                Batch memory b = _batch(id, amount);
                s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
            }
        }
    }

    function _warp(uint64 epochs) internal {
        vm.roll(vm.getBlockNumber() + uint256(epochs) * EPOCH);
    }

    function _conflict(uint256 pk, string memory content)
        internal
        view
        returns (Listings.Listing memory a, bytes memory sa, Listings.Listing memory b, bytes memory sb)
    {
        a = _listing(vm.addr(pk), content);
        b = _listing(vm.addr(pk), OTHER);
        sa = _sig(pk, ls.digest(a));
        sb = _sig(pk, ls.digest(b));
    }

    function _pair(uint256 pk, string memory content) internal view returns (bytes32) {
        (Listings.Listing memory a,, Listings.Listing memory b,) = _conflict(pk, content);
        return court.pairOf(ls.digest(a), ls.digest(b));
    }

    function _commit(uint256 pk, string memory content, address by) internal {
        (,bytes memory sa,, bytes memory sb) = _conflict(pk, content);
        bytes32 c = court.commitment(_pair(pk, content), by, court.evidenceOf(sa, sb));
        vm.prank(by);
        court.commit(c);
    }

    function _reveal(uint256 pk, string memory content, address by) internal {
        (Listings.Listing memory a, bytes memory sa, Listings.Listing memory b, bytes memory sb) = _conflict(pk, content);
        vm.prank(by);
        court.reveal(a, sa, b, sb);
    }

    /// Commits, waits the reveal delay, and reveals: Alice's equivocation, by `by`.
    function _prove(address by) internal {
        _commit(ALICE_PK, CONTENT, by);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, by);
    }

    function _revealExpecting(Listings.Listing memory a, uint256 pa, Listings.Listing memory b, uint256 pb, bytes4 err)
        internal
    {
        bytes memory sa = _sig(pa, ls.digest(a));
        bytes memory sb = _sig(pb, ls.digest(b));
        vm.expectRevert(err);
        court.reveal(a, sa, b, sb);
    }

    /// Closes a case once its vote is over and no earlier commitment can still be revealed: both steps at once.
    function _close(bytes32 pair) internal {
        _warp(court.VEST_EPOCHS() + 1);
        court.close(pair);
    }

    /// `w` stakes `amount` on `r`: its free UNB first, the rest a top-up it is given here (R6.23, R6.24).
    function _stake(address w, bytes32 r, uint256 amount) internal {
        unb.faucet(w, amount);
        vm.prank(w);
        st.stakeOn(r, amount);
    }

    function _filled(address w) internal view returns (uint256 f) {
        (, f,,,) = s.bondOf(w);
    }

    // ── the fraudster (R6.16, R6.32; §73.5 item 3)

    /// The fraudster loses its whole bond and every claim still vesting; its entries stop being live. The reporter's
    /// share is a quarter of that whole bond, all of it the fraudster's own (R6.16, R6.32): it waits in the court and
    /// goes to the earliest commitment revealed when the case closes; everything else is burned.
    function test_fraud_forfeitsTheWholeBondAndPaysTheCommittedReporter() public {
        _stake(alice, route, 30 ether);
        uint256 vesting = s.vestingOf(alice);
        assertGt(vesting, 0);
        uint256 supply = unb.totalSupply();
        uint256 buffer = s.burnBuffer();
        uint256 bond = st.assigned(alice);
        assertGe(bond, 30 ether, "the top-up and the withheld stake, every route");
        _prove(reporter);
        assertEq(unb.balanceOf(address(court)), bond / 4, "a quarter of her whole bond, held for the reporter");
        assertEq(supply - unb.totalSupply(), bond - bond / 4, "the rest of it burned");
        (uint256 f,,,, bool left) = s.bondOf(alice);
        assertEq(f, 0);
        assertTrue(left);
        assertEq(s.vestingOf(alice), 0, "claims still vesting are forfeited");
        assertGe(s.burnBuffer() - buffer, vesting, "and burned through the buffer");
        (,,, bool live) = s.entry(_id(CONTENT));
        assertFalse(live, "her entries stop being live");
        assertEq(st.frauds(alice), 1);
        _close(_pair(ALICE_PK, CONTENT));
        assertEq(unb.balanceOf(reporter), bond / 4);
    }

    /// A proof revealed with no commitment still convicts, and its share is burned (§73.5 item 3).
    function test_fraud_aRevealWithNoCommitmentConvictsAndBurnsTheShare() public {
        uint256 own = _own(alice);
        _reveal(ALICE_PK, CONTENT, reporter);
        assertEq(_filled(alice), 0, "convicted");
        uint256 supply = unb.totalSupply();
        _close(_pair(ALICE_PK, CONTENT));
        assertEq(unb.balanceOf(reporter), 0);
        assertEq(supply - unb.totalSupply(), own / 4, "the share is burned");
    }

    /// The first valid commitment wins the share: a bot that copies a revealed proof, or commits after the reporter,
    /// takes nothing, even if it reveals first; and a reveal before the delay is refused.
    function test_fraud_theFirstValidCommitmentWinsTheShare() public {
        address bot = makeAddr("bot");
        uint256 own = _own(alice);
        _commit(ALICE_PK, CONTENT, reporter);
        vm.roll(block.number + 1);
        _commit(ALICE_PK, CONTENT, bot);
        (Listings.Listing memory a, bytes memory sa, Listings.Listing memory b, bytes memory sb) = _conflict(ALICE_PK, CONTENT);
        vm.prank(bot);
        vm.expectRevert(FraudCourt.TooEarly.selector);
        court.reveal(a, sa, b, sb);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, bot); // the bot reveals first
        _reveal(ALICE_PK, CONTENT, reporter); // the earlier commitment, revealed later
        _close(_pair(ALICE_PK, CONTENT));
        assertEq(unb.balanceOf(reporter), own / 4);
        assertEq(unb.balanceOf(bot), 0);
    }

    /// A commitment made after the case opened names nobody: once a reveal with no commitment has convicted, anyone can
    /// read the evidence from it, and a commitment made then must not take the share (burned) or move the case's
    /// `since`, the block a mark must beat.
    function test_fraud_a_commitment_made_after_the_case_opened_takes_no_share() public {
        address bot = makeAddr("late committer");
        uint256 own = _own(alice);
        _reveal(ALICE_PK, CONTENT, reporter); // no commitment: the case opens, its share to burn
        (,,,,, uint64 since,,,,,,) = court.cases(_pair(ALICE_PK, CONTENT));
        vm.roll(block.number + 1);
        _commit(ALICE_PK, CONTENT, bot);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, bot);
        (,,,, address rep, uint64 sinceAfter,,,,,,) = court.cases(_pair(ALICE_PK, CONTENT));
        assertEq(rep, address(0), "the late commitment names nobody");
        assertEq(sinceAfter, since, "and doesn't move since");
        uint256 supply = unb.totalSupply();
        _close(_pair(ALICE_PK, CONTENT));
        assertEq(unb.balanceOf(bot), 0);
        assertEq(supply - unb.totalSupply(), own / 4, "the share is burned");
    }

    /// R6.16: a commitment not revealed within `claims.vest` of committing is void: its reveal convicts as one with no
    /// commitment, and the share is burned. The court's window is Settlement's vesting.
    function test_fraud_aCommitmentNotRevealedWithinTheVestIsVoid() public {
        assertEq(court.VEST_EPOCHS(), s.VEST_EPOCHS(), "claims.vest, as Settlement vests");
        uint256 own = _own(alice);
        _commit(ALICE_PK, CONTENT, reporter);
        _warp(court.VEST_EPOCHS() + 1);
        uint256 supply = unb.totalSupply();
        _reveal(ALICE_PK, CONTENT, reporter);
        assertEq(st.frauds(alice), 1, "the proof still convicts");
        (,,,, address rep,,,,,,,) = court.cases(_pair(ALICE_PK, CONTENT));
        assertEq(rep, address(0), "the stale commitment names nobody");
        _close(_pair(ALICE_PK, CONTENT));
        assertEq(unb.balanceOf(reporter), 0);
        assertEq(supply - unb.totalSupply(), own, "the whole own bond burned, the share with it");
    }

    /// R6.16: the share is paid once no earlier commitment can still be revealed. The vote's end decides the backers,
    /// but an earlier commitment revealed after it, within its window, still takes the share.
    function test_fraud_anEarlierCommitmentRevealedAfterTheVoteStillTakesTheShare() public {
        address bot = makeAddr("late bot");
        uint256 own = _own(alice);
        _commit(ALICE_PK, CONTENT, reporter);
        vm.roll(block.number + 1);
        _commit(ALICE_PK, CONTENT, bot);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, bot); // the later commitment, revealed first
        bytes32 pair = _pair(ALICE_PK, CONTENT);
        _warp(court.VOTE_EPOCHS());
        court.close(pair); // the vote is over: the backers are decided, the share waits
        (,,,,,,,,, bool decided, bool closed,) = court.cases(pair);
        assertTrue(decided);
        assertFalse(closed, "an earlier commitment may still be revealed");
        assertEq(unb.balanceOf(bot), 0);
        _reveal(ALICE_PK, CONTENT, reporter); // inside its window
        _warp(court.VEST_EPOCHS() - court.VOTE_EPOCHS());
        court.close(pair);
        assertEq(unb.balanceOf(bot), 0, "not paid before the window ends");
        _warp(1);
        court.close(pair);
        assertEq(unb.balanceOf(reporter), own / 4, "the earliest commitment revealed takes it");
        assertEq(unb.balanceOf(bot), 0);
        vm.expectRevert(FraudCourt.Closed_.selector);
        court.close(pair);
    }

    // ── the backers (R6.31, R6.33; §73.5 items 1 and 4)

    /// The proof reaches only stake whose last check in the window went through the fraudulent entry, as of the fraud,
    /// cooling included; the submitter isn't exempt; the backers' total is at most 75% of the fraudster's own bond,
    /// pro rata; and only backers whose stake is taken are marked, from the vote's end.
    function test_fraud_burnsOnlyStakeThatCheckedThroughTheEntryUpToTheCap() public {
        // The copier serves a copy on the route and stakes there: its checks go through its own entry.
        Listings.Shown memory cp = _postOne(COPIER_PK, "sha256:a-copy");
        _stake(copier, route, 4 ether);
        _claimWith(_one(cp), _id("sha256:a-copy"), 1 ether); // the copier's check; the payer's, through the copy
        // Mallory stakes on the route and never checks it.
        _stake(mallory, route, 3 ether);
        // The payer's last check goes through Alice's entry; then it takes 2 off, which cools.
        _claimN(_id(CONTENT), 1, 1 ether);
        vm.prank(payer);
        st.unstakeFrom(route, 2 ether);
        uint256 own = _own(alice);
        (uint256 copierOn,,) = st.stakeOf(route, copier); // its 4 and its claim's withheld half
        _prove(payer); // a backer that reports is not exempt
        (uint32 count, uint32 k) = st.proofsOn(route, _id(CONTENT));
        assertEq(count, 1);
        (,,,,, uint256 cap) = st.proofOf(route, k);
        assertEq(cap, own * 7_500 / 10_000, "her bond less the reporter's share");
        st.register(route, payer, k);
        st.register(route, copier, k);
        st.register(route, mallory, k);
        (uint256 fp,,) = st.frozenOf(route, k, payer);
        (uint256 fc,,) = st.frozenOf(route, k, copier);
        (uint256 fm,,) = st.frozenOf(route, k, mallory);
        assertEq(fp, 6 ether, "4 staked and 2 still cooling at the fraud");
        assertEq(fc, 0, "its checks went through another entry");
        assertEq(fm, 0, "a backer that never checked loses nothing");
        _close(_pair(ALICE_PK, CONTENT));
        uint256 supply = unb.totalSupply();
        st.unfreeze(route, k, payer);
        assertEq(supply - unb.totalSupply(), 6 ether, "under the cap, all of it");
        assertEq(_filled(payer), 4 ether);
        assertTrue(st.marked(payer));
        (uint64 until,) = st.markOf(payer);
        // `_close` closed it once the reporter's share was due, `VEST_EPOCHS + 1` after the reveal; the vote ended at
        // `VOTE_EPOCHS`.
        assertEq(until, s.epoch() - court.VEST_EPOCHS() - 1 + court.VOTE_EPOCHS() + 90, "from the vote's end");
        assertFalse(st.marked(copier));
        assertFalse(st.marked(mallory));
        (uint256 onRoute,,) = st.stakeOf(route, copier);
        assertEq(onRoute, copierOn, "untouched");
    }

    /// A reveal with no commitment, copied from a reporter's, convicts at once and sets the fraud's epoch to its own,
    /// reaching backers that checked after the reporter knew. When the reporter's earlier commitment is revealed, the
    /// proof's epoch moves back to it, and a backer whose only check came after it is spared at the settling, though
    /// it was frozen.
    function test_fraud_anEarlierCommitmentMovesAFrontRunProofsEpochBack() public {
        _commit(ALICE_PK, CONTENT, reporter);
        uint64 committedAt = s.epoch();
        _warp(2);
        _claimN(_id(CONTENT), 1, 1 ether); // the payer's first check through Alice's entry, after the commitment
        address bot = makeAddr("front-runner");
        _reveal(ALICE_PK, CONTENT, bot);
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        (uint64 fraudAt,,,,,) = st.proofOf(route, k);
        assertEq(fraudAt, s.epoch(), "uncommitted: the reveal's own epoch");
        st.register(route, payer, k);
        (uint256 frozen,,) = st.frozenOf(route, k, payer);
        assertEq(frozen, 6 ether, "reached and frozen");
        _reveal(ALICE_PK, CONTENT, reporter);
        (fraudAt,,,,,) = st.proofOf(route, k);
        assertEq(fraudAt, committedAt, "moved back to the commitment's epoch");
        _close(_pair(ALICE_PK, CONTENT));
        uint256 supply = unb.totalSupply();
        st.unfreeze(route, k, payer);
        assertEq(supply, unb.totalSupply(), "its check came after the fraud was known: nothing burns");
        assertFalse(st.marked(payer));
        (uint256 back,,) = st.stakeOf(route, payer);
        assertEq(back, 6 ether, "its stake comes back on the route, as it stood");
    }

    /// A commitment not revealed in time is void (R6.16), and it may be made again: the same hash, renewed from now.
    function test_fraud_anExpiredCommitmentCanBeMadeAgain() public {
        _commit(ALICE_PK, CONTENT, reporter);
        (bytes32 c,) = _commitmentOf(ALICE_PK, CONTENT, reporter);
        (, uint64 first) = court.commits(c);
        _warp(court.VEST_EPOCHS() + 1);
        _commit(ALICE_PK, CONTENT, reporter);
        (, uint64 again) = court.commits(c);
        assertEq(again, s.epoch(), "renewed");
        assertGt(again, first);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, reporter);
        (,,,, address rep,,,,,,,) = court.cases(_pair(ALICE_PK, CONTENT));
        assertEq(rep, reporter, "the renewed commitment names its reporter");
    }

    function _commitmentOf(uint256 pk, string memory content, address by) internal view returns (bytes32 c, bytes32 pair) {
        (, bytes memory sa,, bytes memory sb) = _conflict(pk, content);
        pair = _pair(pk, content);
        c = court.commitment(pair, by, court.evidenceOf(sa, sb));
    }

    /// A fraudster with almost nothing filled convicts itself through a sybil (§73.5 item 1). A check must pay at least
    /// `MIN_CHECK_CENTS` (R-8), so the fresh entry a payer checks through always fills its contributor's bond a little;
    /// the self-report takes back at most a quarter of that. Under `MIN_BACKING_BOND` it opens no proof against the
    /// route's backers: nobody is frozen, burned or marked, so a dust bond can't be spent to freeze them again and again.
    function test_fraud_aDustBondSelfConvictionReachesNoBacker() public {
        address fresh = vm.addr(FRESH_PK);
        Listings.Shown memory f = _postOne(FRESH_PK, CONTENT);
        ls.show(_one(f)); // credited without a line: nothing withheld into a bond
        // Wait: Alice's listing is earlier, so the fresh wallet lists its own content on the route instead.
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(fresh, "sha256:fresh-body");
        pks[0] = FRESH_PK;
        ls.show(_post(l, pks));
        (address c,,,) = s.entry(_id("sha256:fresh-body"));
        assertEq(c, fresh);
        assertEq(_filled(fresh), 0);
        // The payer checks the route through the fresh entry with the smallest line that is a check.
        _claimN(_id("sha256:fresh-body"), 1, court.MIN_CHECK_CENTS() * 10 ** (usdc.decimals() - 2));
        uint256 dust = _filled(fresh);
        assertLt(dust, 0.01 ether, "a dust bond");
        address sybil = makeAddr("fresh's sybil");
        Listings.Listing memory a = _listing(fresh, "sha256:fresh-body");
        Listings.Listing memory b = _listing(fresh, OTHER);
        bytes32 pair = court.pairOf(ls.digest(a), ls.digest(b));
        bytes memory sa = _sig(FRESH_PK, ls.digest(a));
        bytes memory sb = _sig(FRESH_PK, ls.digest(b));
        vm.prank(sybil);
        court.commit(court.commitment(pair, sybil, court.evidenceOf(sa, sb)));
        _warp(1);
        vm.prank(sybil);
        court.reveal(a, sa, b, sb);
        assertEq(_filled(fresh), 0, "the fraudster loses its whole bond");
        (, uint32 k) = st.proofsOn(route, _id("sha256:fresh-body"));
        assertEq(k, 0, "no proof against the backers");
        (uint256 staked,,) = st.stakeOf(route, payer);
        assertEq(staked, 6 ether, "nothing frozen");
        _warp(court.VEST_EPOCHS() + 1);
        court.close(pair);
        assertEq(_filled(payer), 10 ether + _withheldOf(payer), "nothing burned");
        assertFalse(st.marked(payer));
        assertLe(unb.balanceOf(sybil), dust / 4, "and the sybil takes back at most a quarter of its own bond");
    }

    /// What the payer holds of its own beyond the 10 UNB it staked: withheld stake from its own entries' lines, if any.
    function _withheldOf(address w) internal view returns (uint256) {
        return _filled(w) - 10 ether;
    }

    /// An equivocation spares its backers when the contributor marked the version broken before any commitment, and
    /// not when it marked it after (§73.5 item 4). The fraudster's bond is forfeited either way.
    function test_fraud_aVersionMarkedBrokenFirstSparesTheBackers() public {
        _claimN(_id(CONTENT), 1, 1 ether); // the payer's check through Alice's entry
        vm.prank(alice);
        court.markBroken("a1b2c3", 1);
        vm.roll(block.number + 1);
        _prove(reporter);
        assertEq(_filled(alice), 0, "her bond is forfeited either way");
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
        _close(_pair(ALICE_PK, CONTENT));
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 2, "spared");
        st.unfreeze(route, k, payer);
        assertEq(_filled(payer), 10 ether);
        assertFalse(st.marked(payer));
    }

    /// A mark spares against the earliest commitment revealed, and one earlier than the first reveal may still come after
    /// the vote: a decision resting on the mark waits for it, so a fraudster that marks once a proof is committed and has
    /// a friend reveal without a commitment spares no backer.
    function test_fraud_aMarkBeatenByALateRevealedCommitmentSparesNobody() public {
        _claimN(_id(CONTENT), 1, 1 ether);
        _commit(ALICE_PK, CONTENT, reporter);
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(alice);
        court.markBroken("a1b2c3", 1);
        vm.roll(vm.getBlockNumber() + 1);
        _warp(1);
        address friend = makeAddr("friend");
        _reveal(ALICE_PK, CONTENT, friend); // no commitment: the case's earliest stands after the mark for now
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
        bytes32 pair = _pair(ALICE_PK, CONTENT);
        _warp(court.VOTE_EPOCHS());
        court.close(pair);
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 0, "the mark alone decides nothing yet");
        _reveal(ALICE_PK, CONTENT, reporter); // inside its window: the earliest commitment
        _warp(court.VEST_EPOCHS());
        court.close(pair);
        (,, state,,,) = st.proofOf(route, k);
        assertEq(state, 1, "the burn stands");
    }

    /// With nothing earlier revealed the mark spares them, once nothing earlier can be.
    function test_fraud_aMarkDecidesOnceNoEarlierCommitmentCanCome() public {
        _claimN(_id(CONTENT), 1, 1 ether);
        vm.prank(alice);
        court.markBroken("a1b2c3", 1);
        vm.roll(vm.getBlockNumber() + 1);
        _prove(reporter);
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
        bytes32 pair = _pair(ALICE_PK, CONTENT);
        _warp(court.VOTE_EPOCHS());
        court.close(pair);
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 0);
        _warp(court.VEST_EPOCHS());
        court.close(pair);
        (,, state,,,) = st.proofOf(route, k);
        assertEq(state, 2, "spared");
    }

    function test_fraud_aVersionMarkedBrokenAfterTheCommitmentSparesNobody() public {
        _claimN(_id(CONTENT), 1, 1 ether);
        _commit(ALICE_PK, CONTENT, reporter);
        vm.roll(block.number + 1);
        vm.prank(alice);
        court.markBroken("a1b2c3", 1);
        _warp(1);
        _reveal(ALICE_PK, CONTENT, reporter);
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
        _close(_pair(ALICE_PK, CONTENT));
        st.unfreeze(route, k, payer);
        assertEq(_filled(payer), 4 ether);
        assertTrue(st.marked(payer));
    }

    /// While marked, a backer's pool earnings on any route are burned when collected, all of them, until the mark ends.
    function test_fraud_aMarkedBackersEarningsAreBurned() public {
        // The payer also verifies an honest route of the copier's.
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(copier, "sha256:honest");
        l[0].routeId = "honest";
        pks[0] = COPIER_PK;
        Listings.Shown memory h = _post(l, pks)[0];
        bytes32 honest = ls.routeKeyOf("honest");
        _stake(payer, honest, 10 ether);
        _claimWith(_one(h), _id("sha256:honest"), 1 ether); // its check on the honest route
        _claimN(_id(CONTENT), 1, 1 ether); // and its last check on Alice's route
        _prove(reporter);
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
        _close(_pair(ALICE_PK, CONTENT));
        st.unfreeze(route, k, payer);
        assertTrue(st.marked(payer));
        // The honest route's stake is still counted (spec §91), so its pool earnings keep coming.
        _claimN(_id("sha256:honest"), 1, 1 ether);
        _warp(1);
        _claimN(_id("sha256:honest"), 2, 10 ether);
        (,, uint256 owed) = st.stakeOf(honest, payer);
        assertGt(owed, 0);
        uint256 vesting = s.vestingOf(payer);
        uint256 buffer = s.burnBuffer();
        vm.prank(payer);
        assertEq(s.collectPool(honest), 0);
        assertEq(s.vestingOf(payer), vesting, "nothing paid");
        assertGe(s.burnBuffer() - buffer, owed, "burned");
        _warp(90);
        assertFalse(st.marked(payer));
    }

    /// Self-reporting never pays (R6.32, `UnbVerify.self_report_loses`): the reporter's share is a quarter of the
    /// fraudster's bond, all of it its own, so a fraudster that proves its own fraud from another wallet loses at least
    /// three quarters of it, however much it staked.
    function testFuzz_fraud_selfReportNeverProfits(uint96 own) public {
        uint256 o = bound(own, 1, 10_000_000 ether);
        address sybil = makeAddr("alice's sybil");
        _stake(alice, route, o);
        uint256 bond = st.assigned(alice);
        uint256 groupBefore = unb.balanceOf(alice) + unb.balanceOf(sybil) + _filled(alice);
        _prove(sybil);
        _close(_pair(ALICE_PK, CONTENT));
        uint256 groupAfter = unb.balanceOf(alice) + unb.balanceOf(sybil);
        assertEq(unb.balanceOf(sybil), bond * 2500 / 10_000, "the share is of her whole bond");
        assertLt(groupAfter, groupBefore, "never profits");
        assertLe(groupAfter + bond - bond * 2500 / 10_000, groupBefore);
    }

    // ── what proves (R6.15 (a))

    function test_fraud_needsAnEntryOfTheSignersOnTheRoute() public {
        (Listings.Listing memory a,, Listings.Listing memory b,) = _conflict(MALLORY_PK, CONTENT);
        _revealExpecting(a, MALLORY_PK, b, MALLORY_PK, FraudCourt.NotTheirEntry.selector);
    }

    function test_fraud_onlyConflictingListingsProve() public {
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, CONTENT);
        b.terms = keccak256("other terms");
        _revealExpecting(a, ALICE_PK, b, ALICE_PK, FraudCourt.NotConflicting.selector);
        b = _listing(alice, OTHER);
        b.version = 2;
        _revealExpecting(a, ALICE_PK, b, ALICE_PK, FraudCourt.NotConflicting.selector);
        b.version = 1;
        _revealExpecting(a, ALICE_PK, b, MALLORY_PK, FraudCourt.BadSignature.selector);
    }

    /// A closed case takes no reveal, and a wallet already convicted can't be convicted again on entries of its old
    /// tenure, so no replay freezes the route's new backers.
    function test_fraud_aProofCantBeReplayed() public {
        _prove(reporter);
        _close(_pair(ALICE_PK, CONTENT));
        (Listings.Listing memory a,, Listings.Listing memory b,) = _conflict(ALICE_PK, CONTENT);
        _revealExpecting(a, ALICE_PK, b, ALICE_PK, FraudCourt.Closed_.selector);
        Listings.Listing memory c = _listing(alice, "sha256:a-third-body");
        _revealExpecting(a, ALICE_PK, c, ALICE_PK, FraudCourt.NotTheirEntry.selector);
    }

    // ── per-entry checks and the listed price (R6.29, R6.31; fixes to core #116)

    /// The evasion case: the payer checks Alice's entry, Alice equivocates, and the payer's next check goes through
    /// another entry on the route before the proof is revealed. The proof still reaches it: its check through Alice's
    /// entry fell in the window before the fraud, and is kept for that entry whatever came after.
    function test_fraud_aBackerThatThenChecksAnotherEntryIsStillReached() public {
        Listings.Shown memory y = _postOne(COPIER_PK, "sha256:entry-y");
        _claimWith(_one(y), _id("sha256:entry-y"), 1 ether); // the copier's entry Y, on the same route
        _claimN(_id(CONTENT), 1, 1 ether); // the payer checks X, Alice's entry
        uint64 checkedX = s.epoch();
        _commit(ALICE_PK, CONTENT, reporter); // the fraud's epoch
        _warp(1);
        _claimN(_id("sha256:entry-y"), 1, 1 ether); // and then Y
        (, uint64 lastX,,) = st.seenOf(route, payer, _id(CONTENT));
        (, uint64 lastY,,) = st.seenOf(route, payer, _id("sha256:entry-y"));
        assertEq(lastX, checkedX, "its check through X is kept");
        assertEq(lastY, checkedX, "its check through Y, kept per entry as X's is");
        (, uint64 lastOnRoute,,) = st.checkOf(route, payer);
        assertEq(lastOnRoute, s.epoch(), "its last check on the route went through Y");
        _reveal(ALICE_PK, CONTENT, reporter);
        (, uint32 k) = st.proofsOn(route, _id(CONTENT));
        (,, bool pending) = st.frozenOf(route, k, payer);
        assertTrue(pending, "the proof reaches it");
        st.register(route, payer, k);
        (uint256 fp,,) = st.frozenOf(route, k, payer);
        assertEq(fp, 6 ether, "frozen");
        _close(_pair(ALICE_PK, CONTENT));
        st.unfreeze(route, k, payer);
        assertEq(_filled(payer), 4 ether, "and burned: the vote didn't spare it");
    }

    /// A copy whose terms list a dust price never sets the price a check is held to: only the entry's own signed
    /// listing does, and a line under its price is no check (R6.29, §73.5 item 2).
    function test_check_aDustPricedCopyDoesntCountAgainstTheListedPrice() public {
        bytes memory real = bytes(
            '{"description":"a route","price":{"amount":"1000000000000000000","currency":"USDC","kind":"detail_fee"},"response":null}'
        );
        bytes memory dust =
            '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';
        // Alice lists a route at 1 USDC; her entry is credited.
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, "sha256:dusty-body");
        l[0].routeId = "dusty";
        l[0].terms = keccak256(real);
        pks[0] = ALICE_PK;
        Listings.Shown memory own = _post(l, pks)[0];
        bytes32 id = _id("sha256:dusty-body");
        bytes32 dusty = ls.routeKeyOf("dusty");
        _claimWith(_one(own), id, 1 ether);
        _stake(payer, dusty, 4 ether); // beside its 6 on Alice's route
        Listings.Listing memory hers = _listing(alice, "sha256:dusty-body");
        hers.routeId = "dusty";
        hers.terms = keccak256(real);
        // The copier signs the same body and route with a dust price, under a later root.
        Listings.Listing[] memory c = new Listings.Listing[](1);
        c[0] = _listing(copier, "sha256:dusty-body");
        c[0].routeId = "dusty";
        c[0].terms = keccak256(dust);
        pks[0] = COPIER_PK;
        Listings.Shown memory cp = _post(c, pks)[0];
        // A dust line on Alice's entry, carrying the copy and its terms: claimed and paid, but no check.
        (uint256 deposit,,) = s.account(payer);
        Batch memory b = _batch(id, 1);
        bytes[] memory terms = new bytes[](1);
        terms[0] = dust;
        ls.showAndClaim(_one(cp), terms, b.vs, b.sigs, b.lines, b.proofs);
        (uint256 left,,) = s.account(payer);
        assertEq(deposit - left, 1, "the line is claimed");
        (, uint64 seen,,) = st.seenOf(dusty, payer, id);
        assertEq(seen, 0, "not a check");
        // Through the court: the copy's listing isn't the entry's, Alice's listing with the dust terms isn't what she
        // signed, and her own terms hold the line to 1 USDC.
        Listings.Listing memory copyListing = c[0];
        _courtCheck(id, 1, copyListing, COPIER_PK, dust, FraudCourt.BadSignature.selector);
        _courtCheck(id, 1, hers, ALICE_PK, dust, FraudCourt.BadTerms.selector);
        _courtCheck(id, 0.5 ether, hers, ALICE_PK, real, FraudCourt.NotACheck.selector);
        _warp(1);
        (, bool counts,) = st.stakeOf(dusty, payer);
        assertFalse(counts, "nothing under the listed price counted");
        _courtCheck(id, 1 ether, hers, ALICE_PK, real, bytes4(0));
        (, seen,,) = st.seenOf(dusty, payer, id);
        assertEq(seen, s.epoch(), "at the listed price: a check");
        assertEq(court.listedPrice(id, hers, _sig(ALICE_PK, ls.digest(hers)), real), 1 ether);
    }

    /// Terms are read as the node writes them: the description is skipped as a JSON string, escapes and all, so a
    /// description can't plant a price; the amount is a decimal string in one written form, in USDC.
    function test_check_theListedPriceIsReadFromCanonicalTerms() public view {
        bytes memory tricky = bytes(
            '{"description":"fake \\"price\\":{\\"amount\\":\\"1\\"} and a \\\\","price":{"amount":"42","currency":"USDC","kind":"detail_fee"},"response":{"price":{"amount":"0"}}}'
        );
        assertEq(court.priceOf(tricky), 42);
        assertEq(court.priceOf(TERMS), 1);
        bytes[5] memory bad = [
            bytes('{"description":"a","price":{"amount":"042","currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"amount":"5","currency":"UNB","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"amount":"","currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a \\"')
        ];
        for (uint256 i; i < bad.length; ++i) {
            try court.priceOf(bad[i]) returns (uint256) {
                revert("read a price from bad terms");
            } catch (bytes memory why) {
                assertEq(bytes4(why), FraudCourt.BadTerms.selector);
            }
        }
    }

    // ── checks (R6.27, R6.29; §73.5 items 2 and 5)

    /// A staker checks from a fresh payer wallet: the payer claims its own line through the court, carrying the
    /// staker's signature over it, and the line checks the route for the staker.
    function test_check_fromAFreshPayerWallet() public {
        uint256 freshPk = 0xFEE5;
        address fresh = vm.addr(freshPk);
        uint256 freshAgentPk = 0xFEE6;
        usdc.faucet(fresh, 10 ether);
        vm.startPrank(fresh);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(10 ether);
        s.authorizeAgent(vm.addr(freshAgentPk), 10 ether, 0);
        vm.stopPrank();
        _stake(copier, route, 5 ether);
        LeanSettlement.Line memory l = LeanSettlement.Line(0, _id(CONTENT), 1 ether, true, new address[](0), 0);
        uint64 e = s.epoch();
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(fresh, vm.addr(freshAgentPk), e, 1 ether, 0, 0, s.lineLeaf(l));
        bytes memory agentSig = _sig(freshAgentPk, s.voucherDigest(v));
        bytes memory stakerSig = _sig(COPIER_PK, st.court().payerDigest(copier, fresh));
        uint256 before = s.vestingOf(alice);
        Listings.Listing memory al = _listing(alice, CONTENT);
        bytes memory alSig = _sig(ALICE_PK, ls.digest(al));
        vm.prank(copier);
        vm.expectRevert(FraudCourt.NotThePayer.selector);
        court.check(v, agentSig, l, new bytes32[](0), copier, stakerSig, al, alSig, TERMS);
        vm.prank(fresh);
        court.check(v, agentSig, l, new bytes32[](0), copier, stakerSig, al, alSig, TERMS);
        assertGt(s.vestingOf(alice), before, "the line paid the payees");
        (, uint64 last,,) = st.checkOf(route, copier);
        assertEq(last, e);
        (, uint64 through,,) = st.seenOf(route, copier, _id(CONTENT));
        assertEq(through, e, "kept for the entry it went through");
        _warp(1);
        (, bool counts,) = st.stakeOf(route, copier);
        assertTrue(counts);
        // A staker can't check its own entry from a fresh wallet either.
        bytes memory aliceSig = _sig(ALICE_PK, st.court().payerDigest(alice, fresh));
        vm.prank(fresh);
        vm.expectRevert(FraudCourt.NotACheck.selector);
        court.check(v, agentSig, l, new bytes32[](0), alice, aliceSig, al, alSig, TERMS);
    }
}

/// The accident vote (R6.34, §73.5 item 6): twenty eligible jurors, each bonded for ninety epochs with lines from ten
/// distinct payers and nothing on the route.
contract ListingsVoteTest is ListingsBase {
    string constant OTHER = "sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
    RouteStakes st;
    FraudCourt court;
    bytes32 route;
    address[20] jurors;
    bytes32[20] jurorIds;
    bytes32 pair;
    uint32 k;

    function setUp() public override {
        super.setUp();
        st = s.stakes();
        court = st.court();
        route = ls.routeKeyOf("a1b2c3");
        // Ten payers, each with a deposit and a key.
        address[10] memory payers;
        uint256[10] memory keys;
        for (uint256 p; p < 10; ++p) {
            keys[p] = 0x5000 + p;
            payers[p] = makeAddr(string.concat("payer-", vm.toString(p)));
            usdc.faucet(payers[p], 100 ether);
            vm.startPrank(payers[p]);
            usdc.approve(address(s), type(uint256).max);
            s.deposit(100 ether);
            s.authorizeAgent(vm.addr(keys[p]), 100 ether, 0);
            vm.stopPrank();
        }
        // Twenty jurors, each with an entry of its own served by all ten payers, and a full bond.
        for (uint256 j; j < 20; ++j) {
            jurors[j] = makeAddr(string.concat("juror-", vm.toString(j)));
            string memory name = string.concat("juror-", vm.toString(j));
            bytes32 id = _listAs(uint256(keccak256(bytes(name))), name, "juror.example", string.concat("juror-body-", vm.toString(j)));
            unb.faucet(jurors[j], JUROR_STAKE);
            vm.startPrank(jurors[j]);
            unb.approve(address(s), type(uint256).max);
            st.stakeOn(ls.routeKeyOf(name), JUROR_STAKE);
            vm.stopPrank();
            for (uint256 p; p < 10; ++p) {
                _pay(payers[p], keys[p], id, 0.01 ether, j * 10 + p);
            }
            jurorIds[j] = id;
        }
        // Each juror's stake counts in every epoch of the next 93: a payer's line served by its entry every third epoch
        // is its check, renewed before the stake would lapse (R6.27).
        // The clock is kept here, not read back: under via-IR a loop may reuse one read of `block.number`.
        uint256 clock = vm.getBlockNumber();
        for (uint256 t; t < 31; ++t) {
            clock += 3 * EPOCH;
            vm.roll(clock);
            for (uint256 j; j < 20; ++j) {
                _pay(payers[t % 10], keys[t % 10], jurorIds[j], 0.01 ether, 1_000 + t * 20 + j);
            }
        }
        // Alice's entry on the route; the payer stakes, checks through it, and the equivocation is proven. Alice holds a
        // bond that opens a proof against the route's backers (`MIN_BACKING_BOND`).
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 1 ether);
        unb.faucet(alice, 1_000 ether);
        vm.startPrank(alice);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(HOME, 1_000 ether);
        vm.stopPrank();
        unb.faucet(payer, 10 ether);
        vm.startPrank(payer);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(route, 6 ether);
        st.stakeOn(HOME, 4 ether); // the rest of its 10, on a route nobody calls
        vm.stopPrank();
        _claimWith(_one(_shownFor[_id(CONTENT)]), _id(CONTENT), 1 ether); // the payer's check through Alice's entry
        // A claim once its stake counts: the route's pool pays it, and the proof holds what it earned.
        vm.roll(vm.getBlockNumber() + EPOCH);
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        Listings.Listing memory la = _listing(alice, CONTENT);
        Listings.Listing memory lb = _listing(alice, OTHER);
        pair = court.pairOf(ls.digest(la), ls.digest(lb));
        bytes memory sa = _sig(ALICE_PK, ls.digest(la));
        bytes memory sb = _sig(ALICE_PK, ls.digest(lb));
        court.reveal(la, sa, lb, sb);
        (, k) = st.proofsOn(route, _id(CONTENT));
        st.register(route, payer, k);
    }

    function _pay(address p, uint256 pk, bytes32 id, uint256 amount, uint256 index) internal {
        LeanSettlement.Line[] memory l = new LeanSettlement.Line[](1);
        l[0] = LeanSettlement.Line(index, id, amount, true, new address[](0), 0);
        uint64 e = s.epoch();
        address a = vm.addr(pk);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(p, a, e, s.claimedOf(p, a, e) + amount, 0, 0, s.lineLeaf(l[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _sig(pk, s.voucherDigest(vs[0]));
        s.claimBatch(vs, sigs, l, new bytes32[][](1));
    }

    /// R6.34: a juror has no stake on the route when its vote counts. One that stakes there after it committed has taken
    /// a side, and its vote is refused at the reveal.
    function test_aJurorThatTookASideSinceItCommittedCantReveal() public {
        bytes32 c = court.voteCommitment(pair, true, bytes32(0), jurors[0]);
        bytes32[] memory rs = _routesOf(0);
        vm.prank(jurors[0]);
        court.commitVote(pair, c, rs);
        unb.faucet(jurors[0], 1 ether);
        vm.prank(jurors[0]);
        st.stakeOn(route, 1 ether);
        vm.roll(vm.getBlockNumber() + (court.VOTE_EPOCHS() - 1) * EPOCH);
        vm.prank(jurors[0]);
        vm.expectRevert(FraudCourt.NotAJuror.selector);
        court.revealVote(pair, true, bytes32(0));
    }

    function _vote(uint256 n, uint256 accidental) internal {
        for (uint256 j; j < n; ++j) {
            bytes32 c = court.voteCommitment(pair, j < accidental, bytes32(j), jurors[j]);
            bytes32[] memory rsj = _routesOf(j);
            vm.prank(jurors[j]);
            court.commitVote(pair, c, rsj);
        }
        uint64 ve = court.VOTE_EPOCHS();
        vm.roll(vm.getBlockNumber() + (ve - 1) * EPOCH);
        for (uint256 j; j < n; ++j) {
            vm.prank(jurors[j]);
            court.revealVote(pair, j < accidental, bytes32(j));
        }
        vm.roll(vm.getBlockNumber() + EPOCH);
        court.close(pair);
    }

    /// The route juror `j`'s own stake has counted on: its entry's.
    function _routesOf(uint256 j) internal view returns (bytes32[] memory rs) {
        rs = new bytes32[](1);
        rs[0] = st_routeOf(j);
    }

    function st_routeOf(uint256 j) internal view returns (bytes32) {
        return s.entryRoute(jurorIds[j]);
    }

    function _filled(address w) internal view returns (uint256 f) {
        (, f,,,) = s.bondOf(w);
    }

    function test_vote_jurorsAreEligibleAndOthersAreNot() public view {
        for (uint256 j; j < 20; ++j) {
            assertTrue(court.isJuror(pair, jurors[j], _routesOf(j)));
        }
        bytes32[] memory onRoute = new bytes32[](1);
        onRoute[0] = route;
        assertFalse(court.isJuror(pair, payer, onRoute), "a backer of the route");
        assertFalse(court.isJuror(pair, alice, onRoute), "the fraudster");
        assertFalse(court.isJuror(pair, copier, onRoute), "too few payers");
    }

    /// A quorum finding it accidental releases the backers, and nobody is marked; the fraudster's bond is gone either way.
    /// The backer's earnings on the route are held while the vote runs, and paid to it when the vote spares it
    /// (R6.34, §73.5 item 6).
    function test_vote_aQuorumFindingItAccidentalReleasesTheBackers() public {
        (uint256 frozen, uint256 held,) = st.frozenOf(route, k, payer);
        assertEq(frozen, 6 ether);
        assertGt(held, 0, "what it had earned on the route is held");
        (,, uint256 takeable) = st.stakeOf(route, payer);
        assertEq(takeable, 0, "and can't be taken while the vote runs");
        _vote(20, 11);
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 2);
        st.unfreeze(route, k, payer);
        assertEq(_filled(payer), 10 ether);
        assertFalse(st.marked(payer));
        assertEq(_filled(alice), 0);
        (,, uint256 earned) = st.stakeOf(route, payer);
        assertEq(earned, held, "spared: its held earnings are its own again");
        uint256 vesting = s.vestingOf(payer);
        vm.prank(payer);
        assertEq(s.collectPool(route), held);
        assertEq(s.vestingOf(payer) - vesting, held, "and paid as a claim");
    }

    /// Without a majority, or without a quorum, the burn stands: a vote can only lower a penalty.
    function test_vote_noMajorityTheBurnStands() public {
        (, uint256 held,) = st.frozenOf(route, k, payer);
        _vote(20, 10);
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 1);
        st.unfreeze(route, k, payer);
        assertEq(_filled(payer), 4 ether);
        assertTrue(st.marked(payer));
        (,, uint256 earned) = st.stakeOf(route, payer);
        assertEq(earned, 0, "its held earnings burn with its stake");
        uint256 buffer = s.burnBuffer();
        vm.prank(payer);
        assertEq(s.collectPool(route), 0);
        assertGe(s.burnBuffer() - buffer, held, "handed to the burn");
    }

    /// The juror rule is exact (R6.34): a wallet with a live entry on the route can't vote while the entry is live,
    /// whether or not it stakes there, and can once it is delisted.
    function test_vote_aWalletWithAnEntryOnTheRouteIsNoJuror() public {
        bytes32 own = _listAs(uint256(keccak256("juror-0")), "a1b2c3", SITE, "sha256:a-juror's-own-body");
        assertEq(s.entriesOn(jurors[0], route), 1);
        assertFalse(court.isJuror(pair, jurors[0], _routesOf(0)), "an entry on the route");
        vm.prank(jurors[0]);
        s.delistEntry(own);
        assertEq(s.entriesOn(jurors[0], route), 0);
        assertTrue(court.isJuror(pair, jurors[0], _routesOf(0)));
    }

    function test_vote_belowQuorumTheBurnStands() public {
        _vote(19, 19);
        (,, uint8 state,,,) = st.proofOf(route, k);
        assertEq(state, 1);
    }

    /// Votes are committed first and revealed in the vote's last epoch; one per juror.
    function test_vote_commitThenReveal() public {
        bytes32 c = court.voteCommitment(pair, true, bytes32(0), jurors[0]);
        bytes32[] memory rs0 = _routesOf(0);
        vm.prank(jurors[0]);
        court.commitVote(pair, c, rs0);
        vm.prank(jurors[0]);
        vm.expectRevert(FraudCourt.NotAJuror.selector);
        court.commitVote(pair, bytes32(uint256(1)), rs0);
        vm.prank(jurors[0]);
        vm.expectRevert(FraudCourt.TooEarly.selector);
        court.revealVote(pair, true, bytes32(0));
        uint64 ve = court.VOTE_EPOCHS();
        vm.roll(vm.getBlockNumber() + (ve - 1) * EPOCH);
        vm.prank(jurors[0]);
        vm.expectRevert(FraudCourt.BadVote.selector);
        court.revealVote(pair, false, bytes32(0));
        bytes32[] memory rs1 = _routesOf(1);
        vm.prank(jurors[1]);
        vm.expectRevert(FraudCourt.Closed_.selector);
        court.commitVote(pair, bytes32(uint256(2)), rs1);
    }
}
