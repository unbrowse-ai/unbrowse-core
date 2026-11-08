// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Checks} from "../../src/lean/Checks.sol";
import {booksFor} from "../utils/Stakes.sol";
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

    /// The route stakes Settlement is made with, as the deployer's next contract but one.
    function _books() internal virtual returns (RouteStakes, Domains) {
        return booksFor(address(this), EPOCH, TestZone.anchors(), 14);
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
        return _batchBy(entryId, amount, new address[](0));
    }

    /// `_batch`, its line naming `holders` as its servers.
    function _batchBy(bytes32 entryId, uint256 amount, address[] memory holders) internal returns (Batch memory b) {
        b.lines = new LeanSettlement.Line[](1);
        b.lines[0] = LeanSettlement.Line(nextIndex++, entryId, amount, true, holders, 0);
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

    /// The payer pays one line of `amount` on `entryId` and submits it through `Checks.check`, carrying listing
    /// `l` signed by `signerPk` and `terms` (R6.29); reverts with `err` when it isn't zero.
    function _courtCheck(bytes32 entryId, uint256 amount, Listings.Listing memory l, uint256 signerPk, bytes memory terms, bytes4 err)
        internal
    {
        Batch memory b = _batch(entryId, amount);
        Checks court_ = s.stakes().checks();
        bytes memory stakerSig = _sig(PAYER_PK, s.stakes().checks().payerDigest(payer, payer));
        bytes memory lsig = _sig(signerPk, ls.digest(l));
        vm.prank(payer);
        if (err != bytes4(0)) vm.expectRevert(err);
        court_.check(b.vs[0], b.sigs[0], b.lines[0], b.proofs[0], payer, stakerSig, l, lsig, terms);
    }

    /// What claims and pool earnings have paid `w`, in full (`earnedOf`).
    function earned(address w) internal view returns (uint256) {
        return s.earnedOf(w);
    }

    /// USDC the pool of `entryId`'s route holds: the whole contributor share of its lines (docs/STAKE-ROUTES.md rule 1).
    /// Credit names who listed an entry, which a bounty pays, and pays nothing itself.
    function _pooledOf(bytes32 entryId) internal view returns (uint256 held) {
        (,,, held) = s.stakes().routePool(s.entryRoute(entryId));
    }

    /// Claims a line of `amount` on `entryId` that `server` served: its 5% serving share is a claim of `server`'s.
    function _claimServedBy(bytes32 entryId, uint256 amount, address server) internal {
        address[] memory hs = new address[](1);
        hs[0] = server;
        Batch memory b = _batchBy(entryId, amount, hs);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
    }

    /// `w`'s stake on routes, cooling included.
    function _own(address w) internal view returns (uint256) {
        return s.stakes().assigned(w);
    }

    function _id(string memory content) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", content));
    }
}

contract ListingsTest is ListingsBase {
    // ─────────────────────────────────────────── first claim

    /// A listing nobody wrote to the chain is learned at its first claim: the claim carries it, its signature and its
    /// place in a posted root, the entry is credited to its contributor, and the line pays its route's pool, the escrow
    /// of the site it names and the rest. Credit pays nothing (docs/STAKE-ROUTES.md rule 1).
    function test_firstClaim_creditsTheSignedListing_andPaysItsRoutesPool() public {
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
        assertEq(earned(alice), 0, "the credit pays nothing");
        assertEq(_pooledOf(id), 5.5 ether, "the contributor share is the route's pool's");
        assertEq(s.escrow(keccak256("shop.example")), 3 ether);
        assertEq(usdc.balanceOf(platform), 0.5 ether);
    }

    /// Later claims need no listing: the entry is known.
    function test_laterClaims_needNoListing() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        _claimWith(_one(a), _id(CONTENT), 10 ether);
        _claimWith(_none(), _id(CONTENT), 10 ether);
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        assertEq(_pooledOf(_id(CONTENT)), 16.5 ether);
        (address c,,,) = s.entry(_id(CONTENT));
        assertEq(c, alice);
    }

    /// A line on a content nobody has shown a listing for is refused, as an unknown entry always was.
    function test_aClaimWithoutAListing_isRefused() public {
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        ls.showAndClaim(_none(), new bytes[](0), b.vs, b.sigs, b.lines, b.proofs);
    }

    // ─────────────────────────────────────────── earliest root wins

    /// A copy posted later and claimed first takes the credit only until anyone shows the original's earlier root;
    /// the entry is then the original's. Neither is paid for the lines: their contributor share is the route's pool's.
    function test_correctCredit_movesLaterClaimsToTheEarliestRoot() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);

        _claimWith(_one(copy), id, 10 ether);
        (address held,,,) = s.entry(id);
        assertEq(held, copier, "the copy holds the credit first");

        vm.expectEmit(address(ls));
        emit Listings.Credited(id, alice, original.root, s.rootBlock(original.root), 1, copier);
        vm.prank(makeAddr("anyone"));
        ls.correctCredit(original);

        (address c,,,) = s.entry(id);
        assertEq(c, alice);
        _claimWith(_none(), id, 10 ether);
        assertEq(_pooledOf(id), 11 ether, "both lines paid the route's pool");
        assertEq(earned(alice) + earned(copier), 0, "and neither lister");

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
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the original's listing corrected the credit");
        _claimWith(_one(copy), id, 10 ether);
        (c,,,) = s.entry(id);
        assertEq(c, alice, "the later copy changed nothing");
        assertEq(_pooledOf(id), 16.5 ether, "and every line claimed");
    }

    /// A later listing isn't checked at all: a claim that carries one with a bad signature still claims.
    function test_aLaterListing_isNotChecked() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory forged = _postOne(COPIER_PK, CONTENT);
        forged.sig = _sig(MALLORY_PK, ls.digest(forged.listing));
        _claimWith(_one(original), _id(CONTENT), 10 ether);
        _claimWith(_one(forged), _id(CONTENT), 10 ether);
        assertEq(_pooledOf(_id(CONTENT)), 11 ether, "both lines claimed");
        (address c,,,) = s.entry(_id(CONTENT));
        assertEq(c, alice);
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
    /// (their stake, weighing early, R6.38), from any entry's lines (R6.26, R6.27, `UnbPool.pool_payouts_within_pool`).
    /// Neither entry is paid for its lines (docs/STAKE-ROUTES.md rule 1).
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
        vm.warp(block.timestamp + EPOCH);

        // Each holds what it staked, weighing early (R6.38).
        (uint256 aliceStake,,) = s.stakes().weightOf(route, alice);
        (uint256 copierStake,,) = s.stakes().weightOf(route, copier);
        uint256 aliceBefore = earned(alice);
        uint256 copierBefore = earned(copier);
        // c = 55, all to the pool; the 2.2 of the four lines before any stake counted stays the route bounty's.
        _claimN(_id(CONTENT), 1, 100 ether);
        assertEq(earned(alice), aliceBefore, "alice's entry is paid nothing: she earns as a staker");
        assertEq(earned(copier), copierBefore);
        (,, uint256 aliceOwed) = s.stakes().stakeOf(route, alice);
        (,, uint256 copierOwed) = s.stakes().stakeOf(route, copier);
        assertApproxEqAbs(aliceOwed, 55 ether * aliceStake / (aliceStake + copierStake), 3, "pro rata to alice's weight");
        assertApproxEqAbs(copierOwed, 55 ether * copierStake / (aliceStake + copierStake), 3, "and the copier's");
        (,,, uint256 held) = s.stakes().routePool(route);
        assertLe(aliceOwed + copierOwed, held);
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
        vm.warp(block.timestamp + EPOCH);
        // Its weight there: the 2 it staked, weighing early (R6.38).
        (uint256 copierStake,,) = stc2.weightOf(route, copier);
        (uint256 counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake);

        ls.correctCredit(original);
        (counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake, "the stake is the copier's, and its check still holds");
        // Alice's entry serves from now on; the copier no longer checks the route, and its stake keeps counting: a
        // check is not a timer (spec §91).
        vm.warp(block.timestamp + 3 * EPOCH);
        (counted,,,) = s.stakes().routePool(route);
        assertEq(counted, copierStake, "checked once, its stake still counts");
        uint256 before = earned(alice);
        (,, uint256 owedBefore) = s.stakes().stakeOf(route, copier);
        _claimN(id, 1, 10 ether);
        assertEq(earned(alice), before, "the entry is paid nothing");
        (,, uint256 owed) = s.stakes().stakeOf(route, copier);
        assertApproxEqAbs(owed - owedBefore, 5.5 ether, 1, "the copier's stake, the only one counting, takes c");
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
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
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
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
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
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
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
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        ls.correctCredit(original);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
    }

    /// `creditPaid` is Settlement's: nobody else starts a content's clock.
    function test_onlySettlementOpensACreditsWindow() public {
        vm.expectRevert(Listings.NotCredited.selector);
        ls.creditPaid(_id(CONTENT));
    }

    /// Every listing names a site (Lewis, 8 November 2026: there are no skills): one that names none is refused, so no
    /// entry's lines can skip a site's escrow.
    function test_aListingNamingNoSiteIsRefused() public {
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(alice, CONTENT);
        one[0].site = "";
        uint256[] memory pks = new uint256[](1);
        pks[0] = ALICE_PK;
        Listings.Shown memory none = _post(one, pks)[0];
        vm.expectRevert(Listings.NoSite.selector);
        ls.show(_one(none));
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
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        _claimWith(_none(), id, 10 ether); // the first paid use, for the copier, with no listing carried: the clock starts
        (address c,,,) = s.entry(id);
        assertEq(c, copier, "the copy holds the credit");

        ls.correctCredit(original);
        (c,,,) = s.entry(id);
        assertEq(c, alice, "the original takes its content back");
        _claimWith(_none(), id, 10 ether);
        (c,,,) = s.entry(id);
        assertEq(c, alice, "and keeps it");

        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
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

/// Checks at the listed price (R6.27, R6.29, §73.5 items 2 and 5): a payer's line carrying the entry's signed listing.
contract ListingsCheckTest is ListingsBase {
    bytes32 route;
    RouteStakes st;
    Checks court;

    function setUp() public override {
        super.setUp();
        route = ls.routeKeyOf("a1b2c3");
        st = s.stakes();
        court = st.checks();
        // Alice's listing of the route is credited and serves lines.
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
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
        vm.warp(block.timestamp + uint256(epochs) * EPOCH);
    }

    /// `w` stakes `amount` on `r`: its free UNB first, the rest a top-up it is given here (R6.23, R6.24).
    function _stake(address w, bytes32 r, uint256 amount) internal {
        unb.faucet(w, amount);
        vm.prank(w);
        st.stakeOn(r, amount);
    }

    function _filled(address w) internal view returns (uint256) {
        return s.unbOf(w);
    }

    /// A copy whose terms list a dust price never sets the price a check is held to: only the entry's own signed
    /// listing does, and a line under its price is no check (R6.29, §73.5 item 2).
    function test_check_aDustPricedCopyDoesntCountAgainstTheListedPrice() public {
        bytes memory real = bytes(
            '{"description":"a route","price":{"amount":"1000000000000000000","currency":"USDC","kind":"detail_fee"},"response":null}'
        );
        bytes memory dust =
            '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';
        bytes32 id = _id("sha256:dusty-body");
        bytes32 dusty = ls.routeKeyOf("dusty");
        // Alice lists a route at 1 USDC; her entry is credited.
        _claimWith(_one(_dustyListing(alice, ALICE_PK, real)), id, 1 ether);
        _stake(payer, dusty, 4 ether); // beside its 6 on Alice's route
        // The copier signs the same body and route with a dust price, under a later root.
        Listings.Shown memory cp = _dustyListing(copier, COPIER_PK, dust);
        // A dust line on Alice's entry, carrying the copy and its terms: claimed and paid, but no check.
        (uint256 deposit,,) = s.account(payer);
        _claimCarrying(cp, id, 1, dust);
        (uint256 left,,) = s.account(payer);
        assertEq(deposit - left, 1, "the line is claimed");
        assertEq(st.checkedAtOf(dusty, payer, id), 0, "not a check");
        Listings.Listing memory hers = _listing(alice, "sha256:dusty-body");
        hers.routeId = "dusty";
        hers.terms = keccak256(real);
        this.dustChecks(id, dusty, cp.listing, hers, real, dust);
    }

    /// Claims a line of `amount` on `id`, carrying listing `x` and `terms` (`Listings.showAndClaim`).
    function _claimCarrying(Listings.Shown memory x, bytes32 id, uint256 amount, bytes memory terms_) internal {
        Batch memory b = _batch(id, amount);
        bytes[] memory terms = new bytes[](1);
        terms[0] = terms_;
        ls.showAndClaim(_one(x), terms, b.vs, b.sigs, b.lines, b.proofs);
    }

    /// `who`'s listing of the dusty body for route "dusty" with `terms`, under a root of its own, posted.
    function _dustyListing(address who, uint256 pk, bytes memory terms) internal returns (Listings.Shown memory) {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(who, "sha256:dusty-body");
        l[0].routeId = "dusty";
        l[0].terms = keccak256(terms);
        pks[0] = pk;
        return _post(l, pks)[0];
    }

    /// Through `Checks.check`: the copy's listing isn't the entry's, Alice's listing with the dust terms isn't what she
    /// signed, and her own terms hold the line to 1 USDC.
    ///      An external call of the test's own, so the compiler gives it a frame of its own (stack depth under via-IR).
    function dustChecks(
        bytes32 id,
        bytes32 dusty,
        Listings.Listing memory copyListing,
        Listings.Listing memory hers,
        bytes memory real,
        bytes memory dust
    ) external {
        require(msg.sender == address(this));
        _courtCheck(id, 1, copyListing, COPIER_PK, dust, Checks.BadSignature.selector);
        _courtCheck(id, 1, hers, ALICE_PK, dust, Checks.BadTerms.selector);
        _courtCheck(id, 0.5 ether, hers, ALICE_PK, real, Checks.NotACheck.selector);
        _warp(1);
        (, bool counts,) = st.stakeOf(dusty, payer);
        assertFalse(counts, "nothing under the listed price counted");
        _courtCheck(id, 1 ether, hers, ALICE_PK, real, bytes4(0));
        assertEq(st.checkedAtOf(dusty, payer, id), s.epoch() + 1, "at the listed price: a check");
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
                assertEq(bytes4(why), Checks.BadTerms.selector);
            }
        }
    }

    // ── checks (R6.27, R6.29; §73.5 items 2 and 5)

    /// A staker checks from a fresh payer wallet: the payer claims its own line through `Checks.check`, carrying the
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
        bytes memory stakerSig = _sig(COPIER_PK, st.checks().payerDigest(copier, fresh));
        uint256 before = _pooledOf(_id(CONTENT));
        Listings.Listing memory al = _listing(alice, CONTENT);
        bytes memory alSig = _sig(ALICE_PK, ls.digest(al));
        vm.prank(copier);
        vm.expectRevert(Checks.NotThePayer.selector);
        court.check(v, agentSig, l, new bytes32[](0), copier, stakerSig, al, alSig, TERMS);
        vm.prank(fresh);
        court.check(v, agentSig, l, new bytes32[](0), copier, stakerSig, al, alSig, TERMS);
        assertGt(_pooledOf(_id(CONTENT)), before, "the line paid the payees: the route's pool");
        (uint64 last,,) = st.checkOf(route, copier);
        assertEq(last, e);
        assertEq(st.checkedAtOf(route, copier, _id(CONTENT)), e + 1, "kept for the entry it went through");
        _warp(1);
        (, bool counts,) = st.stakeOf(route, copier);
        assertTrue(counts);
        // A staker can't check its own entry from a fresh wallet either.
        bytes memory aliceSig = _sig(ALICE_PK, st.checks().payerDigest(alice, fresh));
        vm.prank(fresh);
        vm.expectRevert(Checks.NotACheck.selector);
        court.check(v, agentSig, l, new bytes32[](0), alice, aliceSig, al, alSig, TERMS);
    }
}

