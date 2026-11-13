// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {PricedTerms} from "../utils/PricedTerms.sol";
import {Test} from "forge-std/Test.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {LeanStack} from "../utils/LeanStack.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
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

/// A minimal ERC-1271 smart account (the shape of Safe, Kernel, SimpleAccount): a signature is valid while it is by the
/// current owner, in the 65-byte form, so rotating the owner voids every signature the old owner made.
contract RotatingAccount {
    address public owner;

    constructor(address o) {
        owner = o;
    }

    function isValidSignature(bytes32 h, bytes calldata sig) external view returns (bytes4) {
        (address r, ECDSA.RecoverError e,) = ECDSA.tryRecover(h, sig);
        return e == ECDSA.RecoverError.NoError && r == owner ? bytes4(0x1626ba7e) : bytes4(0xffffffff);
    }

    function rotate(address o) external {
        require(msg.sender == owner);
        owner = o;
    }
}

/// An ERC-1271 account that takes its owner's signature in the 64-byte ERC-2098 form (`r`, `vs`) only.
contract CompactAccount {
    address public immutable owner;

    constructor(address o) {
        owner = o;
    }

    function isValidSignature(bytes32 h, bytes calldata sig) external view returns (bytes4) {
        if (sig.length != 64) return bytes4(0xffffffff);
        (address r, ECDSA.RecoverError e,) = ECDSA.tryRecover(h, bytes32(sig[:32]), bytes32(sig[32:]));
        return e == ECDSA.RecoverError.NoError && r == owner ? bytes4(0x1626ba7e) : bytes4(0xffffffff);
    }
}

/// The retired fraud court's terms parser, copied verbatim from its `_price` at commit a41172163: the reference
/// `Listings.priceOf` must agree with on every input, since the node's terms were priced by it.
contract OldCourtPrice {
    function price(bytes calldata t) external pure returns (bool, uint256 p) {
        uint256 n = t.length;
        if (n < 16 || bytes16(t[:16]) != bytes16('{"description":"')) return (false, 0);
        // The description's closing quote: inside a string every quote and backslash is escaped by a backslash.
        uint256 i = 16;
        while (true) {
            if (i >= n) return (false, 0);
            bytes1 c = t[i];
            if (c == '"') break;
            i += c == "\\" ? 2 : 1;
        }
        if (i + 21 > n || bytes21(t[i:i + 21]) != bytes21('","price":{"amount":"')) return (false, 0);
        i += 21;
        uint256 j = i;
        while (j < n && t[j] >= "0" && t[j] <= "9" && j - i < 39) {
            p = p * 10 + (uint8(t[j]) - 48);
            ++j;
        }
        // One written form: digits only, no leading zero, small enough not to overflow.
        if (j == i || j - i > 38 || (t[i] == "0" && j - i > 1)) return (false, 0);
        if (j + 19 > n || bytes19(t[j:j + 19]) != bytes19('","currency":"USDC"')) return (false, 0);
        return (true, p);
    }
}

/// What the listing tests share: the whole set (`LeanStack`) on a seeded pool, a funded payer with an agent key,
/// contributors' keys, and the means to sign listings, post roots and claim lines on what they list.
abstract contract ListingsBase is LeanStack {
    uint64 constant EPOCH = 1 days;
    uint256 constant SEED = 1_000_000 ether;
    uint256 constant AGENT_PK = 0xA11CE;
    uint256 constant ALICE_PK = 0xA71CE;
    uint256 constant COPIER_PK = 0xC0C0;
    uint256 constant MALLORY_PK = 0x3A11;

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    Domains dm;
    Listings ls;
    address payer = makeAddr("payer");
    address agent;
    address alice;
    address copier;
    address mallory;

    string constant CONTENT = "sha256:abababababababababababababababababababababababababababababababab";
    /// A listing's terms in full, as the node writes them (`listing.rs`, canonical JSON): a price of one unit.
    bytes constant TERMS =
        '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';
    /// entry id => the first listing posted of its content.
    mapping(bytes32 => Listings.Shown) internal _shownFor;
    string constant SITE = "Shop.Example.";

    /// Lines claimed so far this epoch, so each claim's voucher runs on from the last.
    uint256 nextIndex;

    function _registry() internal virtual returns (IIdentityRegistry) {
        return IIdentityRegistry(address(0));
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
        (s, dm) = _deployLean(usdc, unb, pool, EPOCH, TestZone.anchors(), 14, registry);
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
            out[i] =
                Listings.Shown(listings[i], _sig(pks[i], ls.digest(listings[i])), root, i, PosMerkle.proof(leaves, i));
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
        Listings.Shown[] memory posted = _post(one, pks);
        ls.show(posted, _t(posted));
        return _id(content);
    }

    function _one(Listings.Shown memory x) internal pure returns (Listings.Shown[] memory a) {
        a = new Listings.Shown[](1);
        a[0] = x;
    }

    function _none() internal pure returns (Listings.Shown[] memory a) {
        a = new Listings.Shown[](0);
    }

    /// `TERMS` for each listing shown, as `Listings.show` takes them.
    function _t(Listings.Shown[] memory a) internal pure returns (bytes[] memory) {
        return PricedTerms.each(a, TERMS);
    }

    // ── claims

    struct Batch {
        LeanSettlement.Voucher[] vs;
        bytes[] sigs;
        LeanSettlement.Line[] lines;
        bytes32[][] proofs;
    }

    /// A batch of one passed line of `amount` on `entryId`, served by no other node, under a voucher running on from
    /// the epoch's last.
    function _batch(bytes32 entryId, uint256 amount) internal returns (Batch memory b) {
        return _batchServed(entryId, amount, address(0));
    }

    /// The same, with the line served by `server` (its first holder), none when zero.
    function _batchServed(bytes32 entryId, uint256 amount, address server) internal returns (Batch memory b) {
        address[] memory holders = new address[](server == address(0) ? 0 : 1);
        if (server != address(0)) holders[0] = server;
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

    /// Claims `n` plain lines of `amount` on `id`, carrying no listing.
    function _claimN(bytes32 id, uint256 n, uint256 amount) internal {
        for (uint256 i; i < n; ++i) {
            Batch memory b = _batch(id, amount);
            s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        }
    }

    /// Claims one plain line of `amount` on `id`, served by `server`.
    function _claimServed(bytes32 id, uint256 amount, address server) internal {
        Batch memory b = _batchServed(id, amount, server);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
    }

    /// What claims credit `w` as an entry's contributor: the route share, 65% of each line, which `CoinFetch` owes the
    /// credited contributor while the entry has no coin (`coin.split`). No entry here launches one.
    function earned(address w) internal view returns (uint256) {
        return coinFetch.owedOf(w);
    }

    function _id(string memory content) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", content));
    }
}

contract ListingsTest is ListingsBase {
    // ─────────────────────────────────────────── first claim

    /// A listing nobody wrote to the chain is learned at its first claim: the claim carries it, its signature and its
    /// place in a posted root, and the line pays its contributor, the escrow of the site it names and the burn.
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
        assertEq(earned(alice), 6.5 ether, "the route share, owed to the contributor while no coin is launched");
        assertEq(s.escrow(keccak256("shop.example")), 3 ether);
        assertEq(s.burnBuffer(), 0.5 ether, "the remainder joins the burn buffer");
        assertFalse(ls.pinned(ls.pinKey(alice, ls.digest(a.listing), a.sig)), "an EOA's listing isn't pinned");
    }

    /// Later claims need no listing: the entry is known.
    function test_laterClaims_needNoListing() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        _claimWith(_one(a), _id(CONTENT), 10 ether);
        _claimWith(_none(), _id(CONTENT), 10 ether);
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        assertEq(earned(alice), 19.5 ether);
    }

    /// A line on a content nobody has shown a listing for is refused, as an unknown entry always was.
    function test_aClaimWithoutAListing_isRefused() public {
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        ls.showAndClaim(_none(), new bytes[](0), b.vs, b.sigs, b.lines, b.proofs);
    }

    /// `showAndClaim` takes one terms entry per listing shown, as the node sends them: the listing's own terms in full,
    /// whose price the entry takes as it is credited. Terms that aren't the ones signed are refused.
    function test_showAndClaim_takesOneTermsPerListing() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        vm.expectRevert(Listings.LengthMismatch.selector);
        ls.showAndClaim(_one(a), new bytes[](0), b.vs, b.sigs, b.lines, b.proofs);
        vm.expectRevert(Listings.LengthMismatch.selector);
        ls.showAndClaim(_none(), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.showAndClaim(_one(a), new bytes[](1), b.vs, b.sigs, b.lines, b.proofs);
        ls.showAndClaim(_one(a), _t(_one(a)), b.vs, b.sigs, b.lines, b.proofs);
        assertEq(earned(alice), 6.5 ether, "credited at its own terms, and paid");
        assertEq(s.priceAt(_id(CONTENT), s.epoch()), 1, "the price those terms list");
    }

    // ─────────────────────────────────────────── earliest root wins

    /// A copy posted later and claimed first takes the credit only until anyone shows the original's earlier root;
    /// later claims then pay the original's contributor, and claims already made stay paid.
    function test_correctCredit_movesLaterClaimsToTheEarliestRoot() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);

        _claimWith(_one(copy), id, 10 ether);
        assertEq(earned(copier), 6.5 ether);

        vm.expectEmit(address(ls));
        emit Listings.Credited(id, alice, original.root, s.rootBlock(original.root), 1, copier);
        vm.prank(makeAddr("anyone"));
        ls.correctCredit(original, TERMS);

        (address c,,,) = s.entry(id);
        assertEq(c, alice);
        _claimWith(_none(), id, 10 ether);
        assertEq(earned(alice), 6.5 ether, "the next claim pays the original");
        assertEq(earned(copier), 6.5 ether, "what the copy was paid stays");

        // The copy can't take it back: its root is later.
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(copy, TERMS);
        // Nor does the original's own listing move it again.
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(original, TERMS);
    }

    /// A first claim that carries the original while a copy holds the credit corrects it in the same call; one that
    /// carries a later copy while the original holds it changes nothing and still claims.
    function test_aClaimCarryingAnEarlierListing_correctsTheCredit_aLaterOneIsIgnored() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 10 ether);
        _claimWith(_one(original), id, 10 ether);
        assertEq(earned(alice), 6.5 ether);
        _claimWith(_one(copy), id, 10 ether);
        assertEq(earned(alice), 13 ether);
        assertEq(earned(copier), 6.5 ether);
    }

    /// A later listing isn't checked at all: a claim that carries one with a bad signature still claims.
    function test_aLaterListing_isNotChecked() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory forged = _postOne(COPIER_PK, CONTENT);
        forged.sig = _sig(MALLORY_PK, ls.digest(forged.listing));
        _claimWith(_one(original), _id(CONTENT), 10 ether);
        _claimWith(_one(forged), _id(CONTENT), 10 ether);
        assertEq(earned(alice), 13 ether);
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
        ls.show(_one(shown[2]), _t(_one(shown[2])));
        (address c,,) = ls.placeOf(_id(CONTENT));
        assertEq(c, copier);
        ls.correctCredit(shown[0], TERMS);
        (c,,) = ls.placeOf(_id(CONTENT));
        assertEq(c, alice);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(shown[2], TERMS);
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
        ls.correctCredit(a, TERMS);
    }

    // ─────────────────────────────────────────── forgeries and bad proofs

    /// A listing naming Alice's identity but signed by another key credits nobody: the signer must be the identity's
    /// wallet. One signed under another deployment's domain fails the same way.
    function test_aForgedSignature_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        a.sig = _sig(MALLORY_PK, ls.digest(a.listing));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a), _t(_one(a)));

        // Signed by Alice, over another listing's digest.
        Listings.Listing memory other = _listing(alice, CONTENT);
        other.routeId = "elsewhere";
        a.sig = _sig(ALICE_PK, ls.digest(other));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a), _t(_one(a)));

        // A signature that doesn't parse.
        a.sig = hex"1234";
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a), _t(_one(a)));
    }

    /// Alice's own signature in its malleable twin form (`s` replaced by `n - s`, `v` flipped) recovers to her through
    /// the precompile, and is still refused: a signature has one form (`ListingTerms.signedFor`, low `s`).
    function test_aHighSTwinOfTheContributorsSignature_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        bytes32 d = ls.digest(a.listing);
        (uint8 v, bytes32 r, bytes32 low) = vm.sign(ALICE_PK, d);
        bytes32 high = bytes32(SECP256K1_N - uint256(low));
        uint8 flipped = v == 27 ? 28 : 27;
        assertEq(ecrecover(d, flipped, r, high), alice, "the twin is Alice's to the precompile");
        a.sig = abi.encodePacked(r, high, flipped);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a), _t(_one(a)));
        a.sig = abi.encodePacked(r, low, v);
        ls.show(_one(a), _t(_one(a)));
        (address c,,,) = s.entry(_id(CONTENT));
        assertEq(c, alice, "the one low-s form is taken");
    }

    uint256 constant SECP256K1_N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;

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
        ls.show(_one(m), _t(_one(m)));
    }

    function test_aWrongProof_isRejected() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory w = a;

        w.index = 0; // the right siblings, the wrong place
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w), _t(_one(w)));

        w = _postOne(ALICE_PK, CONTENT);
        w.proof[0] = keccak256("not the sibling");
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w), _t(_one(w)));

        w = _postOne(ALICE_PK, CONTENT);
        w.index = 1 + (1 << w.proof.length); // past the tree's depth, aliasing leaf 1
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w), _t(_one(w)));

        w = _postOne(ALICE_PK, CONTENT);
        w.root = keccak256("never posted");
        vm.expectRevert(Listings.NotPosted.selector);
        ls.show(_one(w), _t(_one(w)));

        // The listing changed after it was proven: its leaf is no longer under the root.
        w = _postOne(ALICE_PK, CONTENT);
        w.listing.site = "evil.example";
        w.sig = _sig(ALICE_PK, ls.digest(w.listing));
        vm.expectRevert(Listings.BadProof.selector);
        ls.show(_one(w), _t(_one(w)));
    }

    function test_aMalformedIdentity_isRejected() public {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, CONTENT);
        l[0].agentId = "42";
        pks[0] = ALICE_PK;
        Listings.Shown memory a = _post(l, pks)[0];
        vm.expectRevert(Listings.BadIdentity.selector);
        ls.show(_one(a), _t(_one(a)));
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
        ls.show(_one(a), _t(_one(a)));
    }

    /// Every listing names the site its route calls (`skills.none`): one that names none is refused (`NoSite`), shown
    /// alone or carried by a first claim, and nothing is credited.
    function test_aListingNamingNoSite_isRejected() public {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, CONTENT);
        l[0].site = "";
        pks[0] = ALICE_PK;
        Listings.Shown memory a = _post(l, pks)[0];
        vm.expectRevert(Listings.NoSite.selector);
        ls.show(_one(a), _t(_one(a)));
        Batch memory b = _batch(_id(CONTENT), 10 ether);
        bytes[] memory terms = new bytes[](1);
        terms[0] = TERMS;
        vm.expectRevert(Listings.NoSite.selector);
        ls.showAndClaim(_one(a), terms, b.vs, b.sigs, b.lines, b.proofs);
        (address c,,,) = s.entry(_id(CONTENT));
        assertEq(c, address(0), "nothing is credited");
    }

    /// The digest a listing is signed over is EIP-712 under Settlement's own voucher domain, read from Settlement itself
    /// (EIP-5267): "Unbrowse Settlement", "1", this chain, Settlement's address. So the node signs both under one
    /// domain, and a listing's signature holds for this deployment on this chain only.
    function test_aListingIsSignedUnderSettlementsOwnDomain() public view {
        (, string memory name, string memory version, uint256 chainId, address at,,) = s.eip712Domain();
        assertEq(name, "Unbrowse Settlement");
        assertEq(version, "1");
        assertEq(chainId, block.chainid);
        assertEq(at, address(s));
        bytes32 separator = keccak256(
            abi.encode(
                keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256(bytes(name)),
                keccak256(bytes(version)),
                chainId,
                at
            )
        );
        // The separator is the one Settlement's vouchers are signed under.
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(payer, agent, 7, 22, 3, 2, keccak256("root"));
        bytes32 voucherStruct = keccak256(
            abi.encode(
                s.VOUCHER_TYPEHASH(), v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptsRoot
            )
        );
        assertEq(s.voucherDigest(v), keccak256(abi.encodePacked(hex"1901", separator, voucherStruct)));
        // And a listing's.
        Listings.Listing memory l = _listing(alice, CONTENT);
        bytes32 listingStruct = keccak256(
            abi.encode(
                keccak256(
                    "Listing(string routeId,string site,string contentId,string agentId,uint64 version,string supersedes,bytes32 terms)"
                ),
                keccak256(bytes(l.routeId)),
                keccak256(bytes(l.site)),
                keccak256(bytes(l.contentId)),
                keccak256(bytes(l.agentId)),
                l.version,
                keccak256(bytes(l.supersedes)),
                l.terms
            )
        );
        assertEq(ls.LISTING_TYPEHASH(), 0xca56d3e7dac17e3cbe507c268d882b6e51b1001db696a71314333635c5b39a15);
        assertEq(ls.digest(l), keccak256(abi.encodePacked(hex"1901", separator, listingStruct)));
    }

    // ─────────────────────────────────────────── smart accounts (ERC-1271)

    /// A smart account's listing is checked by ERC-1271, credited, and pinned as it is credited (`Pinned`,
    /// `pinned(pinKey(...))`). When the account later rotates its owner key, the old signature is no longer valid for it
    /// now, and the pin, the credit and the payments stay the account's.
    function test_aSmartAccountsListingIsPinnedAndOutlivesItsKey() public {
        RotatingAccount w = new RotatingAccount(alice);
        string memory content = "sha256:0101010101010101010101010101010101010101010101010101010101010101";
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(address(w), content);
        uint256[] memory pks = new uint256[](1);
        pks[0] = ALICE_PK;
        Listings.Shown memory x = _post(one, pks)[0];
        bytes32 d = ls.digest(x.listing);
        bytes32 key = ls.pinKey(address(w), d, x.sig);
        assertEq(key, keccak256(abi.encode(address(w), d, keccak256(x.sig))), "the court's pin key, unchanged");
        assertFalse(ls.pinned(key));

        Batch memory b = _batch(_id(content), 10 ether);
        bytes[] memory terms = new bytes[](1);
        terms[0] = TERMS;
        vm.expectEmit(address(ls));
        emit Listings.Pinned(address(w), d);
        ls.showAndClaim(_one(x), terms, b.vs, b.sigs, b.lines, b.proofs);
        (address c,,,) = s.entry(_id(content));
        assertEq(c, address(w), "credited to the account");
        assertTrue(ls.pinned(key), "credited, so pinned");
        assertEq(earned(address(w)), 6.5 ether);

        vm.prank(alice);
        w.rotate(makeAddr("new owner key"));
        assertFalse(ls.signedFor(address(w), d, x.sig), "not the account's signature now");
        assertTrue(ls.pinned(key), "still pinned");
        // Pinned now, a signature the account no longer answers for can't be pinned anew.
        vm.expectRevert(Listings.BadSignature.selector);
        ls.pin(address(w), d, x.sig);
        // Showing it again changes nothing and isn't checked; the account keeps its entry and is paid for it.
        ls.show(_one(x), _t(_one(x)));
        _claimN(_id(content), 1, 10 ether);
        (c,,,) = s.entry(_id(content));
        assertEq(c, address(w));
        assertEq(earned(address(w)), 13 ether);
    }

    /// Anyone may pin a signature the wallet answers for now, an EOA's included; nothing it doesn't answer for.
    function test_aPinNeedsASignatureValidNow() public {
        Listings.Listing memory b = _listing(alice, "sha256:other");
        bytes32 d = ls.digest(b);
        bytes memory bad = _sig(MALLORY_PK, d);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.pin(alice, d, bad);
        bytes memory good = _sig(ALICE_PK, d);
        vm.prank(makeAddr("anyone"));
        ls.pin(alice, d, good);
        assertTrue(ls.pinned(ls.pinKey(alice, d, good)));
    }

    // ─────────────────────────────────────────── checks follow the credit (`coin.check`)

    /// A credit moved to an earlier listing moves the entry's lines to the original's wallet, and with them the checks
    /// a credited contributor's serving makes (`CoinStakes.noteLine`): a line served by the entry's contributor checks
    /// that server. The copier's check, made while it held the credit, is its own and never lapses.
    function test_aCreditMovedAwayChecksTheOriginalsServingFromThenOn() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        _claimWith(_one(copy), id, 1 ether);
        assertFalse(coinStakes.checked(id, payer), "a line served by nobody else checks nothing");
        _claimServed(id, 1 ether, copier);
        assertTrue(coinStakes.checked(id, copier), "the credited contributor's serving checks it");
        assertTrue(coinStakes.checked(id, payer), "and the payer");

        ls.correctCredit(original, TERMS);
        assertFalse(coinStakes.checked(id, alice));
        uint256 before = earned(alice);
        uint256 copierBefore = earned(copier);
        _claimServed(id, 10 ether, alice);
        assertTrue(coinStakes.checked(id, alice), "the original's serving checks it from now on");
        assertTrue(coinStakes.checked(id, copier), "a check never lapses");
        assertEq(earned(alice) - before, 6.5 ether, "the entry's lines pay the original");
        assertEq(earned(copier), copierBefore, "and nothing more to the copier");
    }

    /// Only Listings credits entries on Settlement.
    function test_creditEntry_isListingsAlone() public {
        vm.prank(mallory);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.creditEntry(_id(CONTENT), mallory, keccak256("shop.example"), 1);
    }

    // ─────────────────────────────────────────── gas

    /// What listing costs each way, for docs/LISTINGS.md, as the gas each call used (`vm.lastCallGas`, the callee's own,
    /// without the 21,000 a transaction starts at or its calldata): one root for any number of listings and a first
    /// claim that carries the listing.
    function test_gas_listingBeforeAndAfter() public {
        s.postRoot(keccak256("a root"));
        emit log_named_uint("postRoot", vm.lastCallGas().gasTotalUsed);
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        Listings.Shown memory c = _postOne(COPIER_PK, "sha256:another");

        // A claim on a listed entry, once to warm what every claim of the epoch writes (the site's escrow, the burn
        // buffer, the coin contracts' books), then measured.
        _listAs(ALICE_PK, "plain-route", SITE, "sha256:plain");
        Batch memory b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        b = _batch(_id("sha256:plain"), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        uint256 plain = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("claimBatch, one line on a known entry", plain);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), _t(_one(a)), b.vs, b.sigs, b.lines, b.proofs);
        uint256 first = vm.lastCallGas().gasTotalUsed;
        emit log_named_uint("showAndClaim, first claim carrying the listing", first);
        emit log_named_uint("  of which the listing", first - plain);

        b = _batch(_id("sha256:another"), 10 ether);
        ls.showAndClaim(_one(c), _t(_one(c)), b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("showAndClaim, first claim carrying another listing", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("claimBatch, a later line on the credited content", vm.lastCallGas().gasTotalUsed);

        b = _batch(_id(CONTENT), 10 ether);
        ls.showAndClaim(_one(a), _t(_one(a)), b.vs, b.sigs, b.lines, b.proofs);
        emit log_named_uint("showAndClaim, carrying a listing already credited", vm.lastCallGas().gasTotalUsed);

        Listings.Shown memory o = _postOne(ALICE_PK, "sha256:third");
        ls.show(_one(o), _t(_one(o)));
        emit log_named_uint("show alone", vm.lastCallGas().gasTotalUsed);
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
                l[j] =
                    _listing(vm.addr(pk), j == at ? CONTENT : string.concat("sha256:filler-", vm.toString(i * 8 + j)));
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
            ls.show(_one(shown[i]), _t(_one(shown[i])));
            for (uint256 j; j < n; ++j) {
                ls.show(_one(shown[(i + j) % n]), _t(_one(shown[(i + j) % n])));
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
        ls.correctCredit(squat, TERMS);
        ls.show(_one(squat), _t(_one(squat)));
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
        ls.correctCredit(original, TERMS);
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
        ls.show(_one(real), _t(_one(real)));
        _claimWith(_none(), id, 10 ether); // a plain claim: no listing carried
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(squat, TERMS);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the builder keeps its entry");
    }

    /// The rule is the use, not the way it was claimed: a plain claim of a line of nothing starts no clock.
    function test_aPlainLineOfNothingOpensNoWindow() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        ls.show(_one(copy), _t(_one(copy)));
        _claimWith(_none(), id, 0);
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        ls.correctCredit(original, TERMS);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
    }

    /// Argus M21: a copier that lists its copy at one unit and pays one line of it from a second wallet, one the chain
    /// can't link to it, starts no clock: the window opens only once others' paid use reaches the protocol's
    /// `CREDIT_OPEN_USDC`, a sum the copier doesn't set. Long after a window would have closed, the original's earlier
    /// listing still takes its content back; and once paid use reaches the sum, the credit goes final as before.
    function test_aCopiersOwnFeeFloorNeverStartsItsCreditClock() public {
        Listings.Shown memory original = _postOne(ALICE_PK, CONTENT);
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory copy = _postOne(COPIER_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        // `payer` is a wallet the chain can't link to the copier: its second wallet, paying the floor.
        _claimWith(_one(copy), id, 1);
        uint256 open = ls.CREDIT_OPEN_USDC() * 10 ** usdc.decimals();
        assertEq(ls.paidUse(id), 1, "counted, short of the protocol's sum");
        _claimWith(_none(), id, open - 2); // still one unit short
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        uint256 snap = vm.snapshotState();
        ls.correctCredit(original, TERMS);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "no clock started: the original takes its content back");
        // Paid use reaching the protocol's sum opens the window, and seven epochs on the credit is final.
        vm.revertToState(snap);
        _claimWith(_none(), id, 1);
        assertEq(ls.paidUse(id), open);
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(original, TERMS);
    }

    /// `creditPaid` is Settlement's: nobody else starts a content's clock.
    function test_onlySettlementOpensACreditsWindow() public {
        vm.expectRevert(Listings.NotCredited.selector);
        ls.creditPaid(_id(CONTENT), 1e30);
    }

    /// An earlier listing of the contributor's own that names no site can't turn its route's entry into a skill's,
    /// whose lines would pay the site's share to nobody's escrow (R4.9, R4.13): every listing names its site
    /// (`skills.none`), so the correction is refused (`NoSite`) and the entry keeps its site.
    function test_anEarlierListingNamingNoSiteIsRefused_theEntryKeepsItsSite() public {
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(alice, CONTENT);
        one[0].site = "";
        uint256[] memory pks = new uint256[](1);
        pks[0] = ALICE_PK;
        Listings.Shown memory skill = _post(one, pks)[0];
        vm.roll(vm.getBlockNumber() + 5); // block.number is cached under via-IR
        Listings.Shown memory route = _postOne(ALICE_PK, CONTENT);
        bytes32 id = _id(CONTENT);
        ls.show(_one(route), _t(_one(route)));
        (, bytes32 before,,) = s.entry(id);
        assertTrue(before != 0, "a route's entry");
        vm.expectRevert(Listings.NoSite.selector);
        ls.correctCredit(skill, TERMS);
        vm.expectRevert(Listings.NoSite.selector);
        ls.show(_one(skill), _t(_one(skill)));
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
        ls.show(_one(copy), _t(_one(copy))); // free, and nothing paid
        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        _claimWith(_none(), id, 10 ether); // the first paid use, for the copier, with no listing carried: the clock starts
        assertEq(earned(copier), 6.5 ether);

        ls.correctCredit(original, TERMS);
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the original takes its content back");
        _claimWith(_none(), id, 10 ether);
        assertEq(earned(alice), 6.5 ether, "and is paid from then on");

        vm.roll(vm.getBlockNumber() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
        vm.expectRevert(Listings.NotEarlier.selector);
        ls.correctCredit(squat, TERMS);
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
        ls.show(_one(a), _t(_one(a)));
    }

    /// The signer is checked against the identity's owner at the time it is shown: a moved identity's old key no longer
    /// speaks for it (R6.21).
    function test_aMovedIdentity_isReadAsItsNewOwner() public {
        Listings.Shown memory a = _postOne(ALICE_PK, CONTENT);
        reg.mint(42, mallory);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.show(_one(a), _t(_one(a)));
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

/// A listing's price, read from its terms in full (`Listings.priceOf`, `listedPrice`, moved unchanged from the retired
/// fraud court), and what makes a line count as a check now: its contributor's fee (R4.33, `CoinStakes.noteLine`).
contract ListingsPriceTest is ListingsBase {
    bytes constant REAL =
        '{"description":"a route","price":{"amount":"1000000000000000000","currency":"USDC","kind":"detail_fee"},"response":null}';
    bytes constant DUST =
        '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';

    /// Alice lists "sha256:dusty-body" at 1 USDC, credited; the copier signs the same body with a dust price, under a
    /// later root.
    function _dusty()
        internal
        returns (bytes32 id, Listings.Listing memory hers, Listings.Shown memory own, Listings.Shown memory cp)
    {
        Listings.Listing[] memory l = new Listings.Listing[](1);
        uint256[] memory pks = new uint256[](1);
        l[0] = _listing(alice, "sha256:dusty-body");
        l[0].routeId = "dusty";
        l[0].terms = keccak256(REAL);
        pks[0] = ALICE_PK;
        own = _post(l, pks)[0];
        hers = l[0];
        id = _id("sha256:dusty-body");
        ls.show(_one(own), PricedTerms.each(_one(own), REAL));
        Listings.Listing[] memory c = new Listings.Listing[](1);
        c[0] = _listing(copier, "sha256:dusty-body");
        c[0].routeId = "dusty";
        c[0].terms = keccak256(DUST);
        pks[0] = COPIER_PK;
        cp = _post(c, pks)[0];
    }

    /// A line counts, and checks, when it pays at least the price the entry's credited listing lists (R4.33), never a
    /// copy's: a dust line on Alice's entry, carrying a dust-priced copy and its terms, is claimed and paid but checks
    /// nobody; a line at her listed price, served by her, checks the payer and her.
    function test_check_aLineUnderTheContributorsFeeIsNoCheck() public {
        (bytes32 id,,, Listings.Shown memory cp) = _dusty();
        (uint256 deposit,,) = s.account(payer);
        Batch memory b = _batchServed(id, 1, alice);
        bytes[] memory terms = new bytes[](1);
        terms[0] = DUST;
        ls.showAndClaim(_one(cp), terms, b.vs, b.sigs, b.lines, b.proofs);
        (uint256 left,,) = s.account(payer);
        assertEq(deposit - left, 1, "the line is claimed");
        (address c,,,) = s.entry(id);
        assertEq(c, alice, "the later copy changed nothing");
        assertFalse(coinStakes.checked(id, payer), "not a check");
        assertFalse(coinStakes.checked(id, alice));
        _claimServed(id, 0.5 ether, alice);
        assertFalse(coinStakes.checked(id, payer), "under her listed price: not a check");
        _claimServed(id, 1 ether, alice);
        assertTrue(coinStakes.checked(id, payer), "at her listed price: a check");
        assertTrue(coinStakes.checked(id, alice), "and the contributor that served it");
    }

    /// `listedPrice` reads only the entry's own signed listing (§73.5 item 2): the copy's listing isn't the entry's
    /// contributor's, Alice's listing with the dust terms isn't what she signed, a listing of another content isn't this
    /// entry's, and her own terms list 1 USDC. The refusals come in the old court's order.
    function test_listedPrice_readsOnlyTheEntrysOwnSignedTerms() public {
        (bytes32 id, Listings.Listing memory hers,, Listings.Shown memory cp) = _dusty();
        bytes memory herSig = _sig(ALICE_PK, ls.digest(hers));
        assertEq(ls.listedPrice(id, hers, herSig, REAL), 1 ether);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(id, cp.listing, cp.sig, DUST);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.listedPrice(id, hers, herSig, DUST);
        vm.expectRevert(Listings.NotThisEntry.selector);
        ls.listedPrice(_id(CONTENT), hers, herSig, REAL);
        // The entry a route's key names is no listing's entry: `routeKeyOf` and `listEntry` are gone.
        vm.expectRevert(Listings.NotThisEntry.selector);
        ls.listedPrice(keccak256("unbrowse/entry/dusty"), hers, herSig, REAL);
        // A content nobody has shown is credited to nobody.
        Listings.Listing memory unknown = _listing(alice, "sha256:never-shown");
        bytes memory unknownSig = _sig(ALICE_PK, ls.digest(unknown));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(_id("sha256:never-shown"), unknown, unknownSig, TERMS);
        // Another entry and other terms: the entry is judged first; other terms and another signer: the terms first.
        bytes memory byMallory = _sig(MALLORY_PK, ls.digest(hers));
        vm.expectRevert(Listings.NotThisEntry.selector);
        ls.listedPrice(_id(CONTENT), hers, herSig, DUST);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.listedPrice(id, hers, byMallory, DUST);
        // Her signed terms, signed by a key that isn't hers.
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(id, hers, byMallory, REAL);
    }

    /// Terms are read as the node writes them: the description is skipped as a JSON string, escapes and all, so a
    /// description can't plant a price; the amount is a decimal string in one written form, in USDC.
    function test_check_theListedPriceIsReadFromCanonicalTerms() public view {
        bytes memory tricky = bytes(
            '{"description":"fake \\"price\\":{\\"amount\\":\\"1\\"} and a \\\\","price":{"amount":"42","currency":"USDC","kind":"detail_fee"},"response":{"price":{"amount":"0"}}}'
        );
        assertEq(ls.priceOf(tricky), 42);
        assertEq(ls.priceOf(TERMS), 1);
        assertEq(ls.priceOf(REAL), 1 ether);
        assertEq(ls.priceOf(DUST), 1);
        bytes[5] memory bad = [
            bytes('{"description":"a","price":{"amount":"042","currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"amount":"5","currency":"UNB","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a","price":{"amount":"","currency":"USDC","kind":"detail_fee"},"response":null}'),
            bytes('{"description":"a \\"')
        ];
        for (uint256 i; i < bad.length; ++i) {
            try ls.priceOf(bad[i]) returns (uint256) {
                revert("read a price from bad terms");
            } catch (bytes memory why) {
                assertEq(bytes4(why), Listings.BadTerms.selector);
            }
        }
    }
}

/// The node's signers build listing digests off chain and must keep matching the contract byte for byte: the EIP-712
/// domain binding (`"Unbrowse Settlement"`, `"1"`, the chain id, Settlement's address), the listing type, the leaf, and
/// the one-form signature check (low `s`, `v` of 27 or 28, OpenZeppelin `SignatureChecker`). These are fixed vectors,
/// checked against a `Listings` made for a fixed Settlement address on a fixed chain.
///
/// The listing is the node's own test fixture (`unbrowse-node/app/src/listing.rs`, `tests::listing(1)`: route
/// "a1b2c3", site "shop.example", content "sha256:" and "ab" 32 times, identity "42", version 1, no supersedes, terms
/// "Search the shop" with response `{"items":[{"id":"number"}]}`) under the node's test deployment there
/// (`domain(5042002, Address::repeat_byte(0x11))`). Its terms are written as `SignedListing::terms_bytes` writes them
/// (`recipe::canonical_json`: keys sorted, no space; `Price::default` has no amount, `Price::listed(1000)` has). The
/// node's own tests sign with random keys and pin no digest, so these vectors were built on its code path, outside the
/// contract, with Foundry's `cast` (alloy, the library the node signs with), and signed with the old suites' fixed key
/// 0xA71CE: `cast wallet sign --data` over the typed data the node's `typed_data` hands a wallet gives the same
/// signature as `cast wallet sign --no-hash` over the digest built by hand (`cast keccak`, `cast abi-encode`), so the
/// digest is alloy's EIP-712 hash of the node's listing; the signature is what `SignedListing::signed` (alloy's
/// `PrivateKeySigner`, RFC 6979) makes with that key.
contract ListingVectorsTest is Test {
    uint256 constant CHAIN_ID = 5042002;
    address constant SETTLEMENT_AT = 0x1111111111111111111111111111111111111111;
    uint256 constant ALICE_PK = 0xA71CE;
    address constant ALICE = 0x61A1D7fD8C9bbd82932D99DFD47bD2581C23b08c;
    uint256 constant NODE_PK = 0x90DE;
    uint256 constant N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;

    string constant CONTENT = "sha256:abababababababababababababababababababababababababababababababab";
    bytes32 constant CONTENT_ENTRY = 0xf79cd57e378c10098c9ff7227c4912d5bd1ef9ee37141576746281b636143de5;
    bytes32 constant TYPEHASH = 0xca56d3e7dac17e3cbe507c268d882b6e51b1001db696a71314333635c5b39a15;
    bytes32 constant SEPARATOR = 0x14c33c658efd2ec112e7e3b880df69ccc61db26c44e9d261cb2d573bfba4a1c5;

    bytes constant TERMS_UNPRICED =
        '{"description":"Search the shop","price":{"currency":"USDC","kind":"detail_fee"},"response":{"items":[{"id":"number"}]}}';
    bytes32 constant TERMS_UNPRICED_HASH = 0x46e41e9a47582870b375abdb34dd4799e623b94259760a5f474973a0ab5ef58e;
    bytes32 constant DIGEST_UNPRICED = 0x2516472c57d37b695a7f63f294101c86af7d5b8269c9fe700f3a7e2a37fc6e7a;
    bytes32 constant LEAF_UNPRICED = 0x1cb88186f9941c3e2c86cd6d2c692f93e2637882c6eb8c7c86780b5093516cd9;
    bytes constant SIG_UNPRICED =
        hex"58e1a76f66406fd49cd6f240e2679952ee844fbbd548e6704e97ac6aa8e55e5c549db8f93fba49e07d8428f963234c162021f906f8f357aab68e1d581cda86c31b";

    bytes constant TERMS_PRICED =
        '{"description":"Search the shop","price":{"amount":"1000","currency":"USDC","kind":"detail_fee"},"response":{"items":[{"id":"number"}]}}';
    bytes32 constant TERMS_PRICED_HASH = 0xb107d106bb7b9d417652fd59585a2317e0d0572121cef709493f03c1acadb582;
    bytes32 constant STRUCT_PRICED = 0xa35fc74c060cdb56e100772f92664dc4f852367cfac90ab4b9c5b2ff786bbc8b;
    bytes32 constant DIGEST_PRICED = 0x5d67a298138704fa29c229fd23b69e07b754ad6a71fc672fa67461d387021581;
    bytes32 constant LEAF_PRICED = 0x22d58095a245bf7e54f04101bfdc5cad38069c9089d8bd78cded4762cb7995f6;
    bytes constant SIG_PRICED =
        hex"87461c56a95a3625393bf2c8edf3ae68ac06dfd5ad8dafbab2272dc2cf8ef8ad65f9dedfe1a027551c5bd4297aefa5e56edae5e50bbde5781c2353e1cc622f8a1b";
    /// `pinKey(ALICE, DIGEST_PRICED, SIG_PRICED)`: `keccak256(abi.encode(wallet, digest, keccak256(sig)))`.
    bytes32 constant PIN_PRICED = 0x332236ec957720a84f41871404c7248a5a057da4eb48c424c4a1b37eb5a137b2;

    /// The priced listing on a devnet with no registry, naming its identity as Alice's wallet in lowercase hex.
    string constant ALICE_HEX = "0x61a1d7fd8c9bbd82932d99dfd47bd2581c23b08c";
    bytes32 constant DIGEST_DEVNET = 0xd7754b7938b92360543915f7d397b107cbf40d9e414f37445dee49d7087f24de;
    bytes32 constant LEAF_DEVNET = 0x6c7ba252a0e320e95437385b88a77c140098f314f427100ae9469335516ed180;
    bytes constant SIG_DEVNET =
        hex"919c09e4fe72531596e99ee54a9c971ffc80e70d1981163e296918c20c30fd186ba86d090b0d23bb31fb7093384b876bc0529c8c2e074f5b47ccd7e7786f38811c";

    /// The node's positional-root fixture (`tests::a_positional_proof_climbs_to_its_root_from_its_place`): five leaves,
    /// each a byte repeated (0 to 4), its root built by hand.
    bytes32 constant FIVE_ROOT = 0xcd6aa9b267d828576a16fa2d9d96db210570da52adb7433236c0cf20f8720a1d;

    MockIdentityRegistry reg;
    /// Listings on the node's test deployment, with an ERC-8004 registry in which identity 42 is Alice's.
    Listings ls;
    /// The same deployment on a devnet with no registry.
    Listings dev;
    OldCourtPrice court;

    function setUp() public {
        vm.chainId(CHAIN_ID);
        reg = new MockIdentityRegistry();
        reg.mint(42, ALICE);
        ls = new Listings(LeanSettlement(SETTLEMENT_AT), reg);
        dev = new Listings(LeanSettlement(SETTLEMENT_AT), IIdentityRegistry(address(0)));
        court = new OldCourtPrice();
        // Settlement is only read by `listedPrice` (`entry`), which tests mock.
        vm.etch(SETTLEMENT_AT, hex"00");
    }

    function _nodeListing(string memory agentId, bytes32 terms) internal pure returns (Listings.Listing memory) {
        return Listings.Listing({
            routeId: "a1b2c3",
            site: "shop.example",
            contentId: CONTENT,
            agentId: agentId,
            version: 1,
            supersedes: "",
            terms: terms
        });
    }

    function _split(bytes memory sig) internal pure returns (bytes32 r, bytes32 s, uint8 v) {
        assembly ("memory-safe") {
            r := mload(add(sig, 0x20))
            s := mload(add(sig, 0x40))
            v := byte(0, mload(add(sig, 0x60)))
        }
    }

    function _entryIs(bytes32 id, address contributor) internal {
        vm.mockCall(
            SETTLEMENT_AT,
            abi.encodeCall(LeanSettlement.entry, (id)),
            abi.encode(contributor, keccak256("shop.example"), uint256(0), contributor != address(0))
        );
    }

    // ─────────────────────────────────────────── the digest

    /// The type, the domain and the digest of each vector are the node's, byte for byte, and so are the terms hash, the
    /// leaf and the entry id.
    function test_vector_aListingsDigestIsTheNodes() public view {
        assertEq(vm.addr(ALICE_PK), ALICE, "the vectors' key");
        assertEq(ls.LISTING_TYPEHASH(), TYPEHASH);
        assertEq(
            TYPEHASH,
            keccak256(
                "Listing(string routeId,string site,string contentId,string agentId,uint64 version,string supersedes,bytes32 terms)"
            ),
            "the node's typed::Listing, field for field"
        );
        assertEq(
            SEPARATOR,
            keccak256(
                abi.encode(
                    keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                    keccak256("Unbrowse Settlement"),
                    keccak256("1"),
                    CHAIN_ID,
                    SETTLEMENT_AT
                )
            )
        );
        assertEq(DIGEST_PRICED, keccak256(abi.encodePacked(hex"1901", SEPARATOR, STRUCT_PRICED)));
        assertEq(keccak256(TERMS_UNPRICED), TERMS_UNPRICED_HASH, "terms_hash, unpriced");
        assertEq(keccak256(TERMS_PRICED), TERMS_PRICED_HASH, "terms_hash, priced");
        assertEq(ls.digest(_nodeListing("42", TERMS_UNPRICED_HASH)), DIGEST_UNPRICED);
        assertEq(ls.digest(_nodeListing("42", TERMS_PRICED_HASH)), DIGEST_PRICED);
        assertEq(dev.digest(_nodeListing(ALICE_HEX, TERMS_PRICED_HASH)), DIGEST_DEVNET);
        assertEq(ls.leafOf(DIGEST_UNPRICED), LEAF_UNPRICED);
        assertEq(ls.leafOf(DIGEST_PRICED), LEAF_PRICED);
        assertEq(dev.leafOf(DIGEST_DEVNET), LEAF_DEVNET);
        assertEq(ls.entryIdOf(CONTENT), CONTENT_ENTRY, "chain::content_entry_id");
        assertEq(ls.entryIdOf("sha256:ab"), keccak256("unbrowse/content/sha256:ab"), "tests::an_entry_is_its_bodys");
    }

    /// The domain binds the digest to one chain and one deployment, and every field of the listing is signed: any of
    /// them changed, or another chain or Settlement, and the vector's signature no longer speaks for Alice
    /// (`tests::a_listing_with_any_field_changed_fails_its_signature`).
    function test_vector_theDomainBindsChainAndDeployment() public {
        Listings.Listing memory l = _nodeListing("42", TERMS_PRICED_HASH);
        assertTrue(ls.signedFor(ALICE, ls.digest(l), SIG_PRICED));
        Listings.Listing[] memory changed = new Listings.Listing[](7);
        for (uint256 i; i < 7; ++i) {
            changed[i] = _nodeListing("42", TERMS_PRICED_HASH);
        }
        changed[0].routeId = "a1b2c3x";
        changed[1].site = "other.example";
        changed[2].contentId = "sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
        changed[3].agentId = "43";
        changed[4].version = 2;
        changed[5].supersedes = "sha256:00";
        changed[6].terms = TERMS_UNPRICED_HASH;
        for (uint256 i; i < 7; ++i) {
            bytes32 d = ls.digest(changed[i]);
            assertTrue(d != DIGEST_PRICED);
            assertFalse(ls.signedFor(ALICE, d, SIG_PRICED));
        }
        Listings other = new Listings(LeanSettlement(address(0x2222222222222222222222222222222222222222)), reg);
        assertTrue(other.digest(l) != DIGEST_PRICED, "another deployment");
        assertFalse(other.signedFor(ALICE, other.digest(l), SIG_PRICED));
        vm.chainId(1);
        assertTrue(ls.digest(l) != DIGEST_PRICED, "another chain");
        assertFalse(ls.signedFor(ALICE, ls.digest(l), SIG_PRICED));
    }

    /// Listing roots climb as the node builds them (`listing::positional`): the node's five-leaf fixture's root, and
    /// each leaf at its own place only.
    function test_vector_aPositionalRootIsTheNodes() public view {
        bytes32[] memory leaves = new bytes32[](5);
        for (uint256 i; i < 5; ++i) {
            leaves[i] = bytes32(uint256(0x0101010101010101010101010101010101010101010101010101010101010101) * i);
        }
        assertEq(PosMerkle.root(leaves), FIVE_ROOT);
        for (uint256 i; i < 5; ++i) {
            bytes32[] memory p = PosMerkle.proof(leaves, i);
            assertEq(ls.rootOf(leaves[i], i, p), FIVE_ROOT);
            assertTrue(ls.rootOf(leaves[i], (i + 1) % 5, p) != FIVE_ROOT, "at another place");
        }
    }

    // ─────────────────────────────────────────── the signature

    /// The vectors' signatures verify for Alice, and are exactly what `vm.sign` makes with her key: the signatures every
    /// other listing test makes are the node's.
    function test_vector_theSignaturesVerify() public view {
        assertTrue(ls.signedFor(ALICE, DIGEST_UNPRICED, SIG_UNPRICED));
        assertTrue(ls.signedFor(ALICE, DIGEST_PRICED, SIG_PRICED));
        assertTrue(dev.signedFor(ALICE, DIGEST_DEVNET, SIG_DEVNET));
        assertFalse(ls.signedFor(ALICE, DIGEST_UNPRICED, SIG_PRICED), "one listing's signature is no other's");
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(ALICE_PK, DIGEST_PRICED);
        assertEq(abi.encodePacked(r, s, v), SIG_PRICED, "RFC 6979, low s, v of 27 or 28");
        (v, r, s) = vm.sign(ALICE_PK, DIGEST_DEVNET);
        assertEq(abi.encodePacked(r, s, v), SIG_DEVNET);
    }

    /// The malleable twin of the vector's signature (`s` replaced by `n - s`, `v` flipped) recovers to Alice through
    /// the precompile, and is refused: OpenZeppelin's check takes the low-`s` form only.
    function test_vector_aHighSTwinIsRefused() public view {
        (bytes32 r, bytes32 s, uint8 v) = _split(SIG_PRICED);
        assertLe(uint256(s), N / 2, "the vector's s is low");
        bytes32 high = bytes32(N - uint256(s));
        uint8 flipped = v == 27 ? 28 : 27;
        assertEq(ecrecover(DIGEST_PRICED, flipped, r, high), ALICE, "the twin is a valid signature to the precompile");
        bytes memory twin = abi.encodePacked(r, high, flipped);
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, twin));
        (, ECDSA.RecoverError err,) = ECDSA.tryRecover(DIGEST_PRICED, twin);
        assertEq(uint8(err), uint8(ECDSA.RecoverError.InvalidSignatureS));
        // High s with the original v recovers to nobody's key here, and is refused too.
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, abi.encodePacked(r, high, v)));
    }

    /// A wrong `v` is refused: the other parity with the low `s`, a wallet's raw 0 or 1 (which the node turns into 27 or
    /// 28 before a listing carries it, `listing_sig`), and anything else.
    function test_vector_aWrongVIsRefused() public view {
        (bytes32 r, bytes32 s, uint8 v) = _split(SIG_PRICED);
        uint8[6] memory wrong = [v == 27 ? 28 : 27, v - 27, v == 27 ? 1 : 0, 26, 29, 0xff];
        for (uint256 i; i < wrong.length; ++i) {
            assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, abi.encodePacked(r, s, wrong[i])));
        }
        assertTrue(ls.signedFor(ALICE, DIGEST_PRICED, abi.encodePacked(r, s, v)));
    }

    /// The 64-byte form follows OpenZeppelin's rules (5.7): an EOA's signature must be the 65-byte `r`, `s`, `v`, so the
    /// ERC-2098 compact form of the vector, though it is Alice's to `ECDSA.recover(hash, r, vs)`, is refused, as is
    /// `r`, `s` with no `v`, or a byte too many. An ERC-1271 wallet is handed the bytes as they are and answers for
    /// itself: one that takes the compact form is accepted with it, one that doesn't is refused. Each form is pinned
    /// under its own key.
    function test_vector_aCompactSignatureFollowsOpenZeppelin() public {
        (bytes32 r, bytes32 s, uint8 v) = _split(SIG_PRICED);
        bytes32 vs = bytes32(uint256(s) | (uint256(v - 27) << 255));
        bytes memory compact = abi.encodePacked(r, vs);
        assertEq(compact.length, 64);
        assertEq(ECDSA.recover(DIGEST_PRICED, r, vs), ALICE, "the compact form is Alice's");
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, compact), "an EOA takes 65 bytes only");
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, abi.encodePacked(r, s)), "no v");
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, abi.encodePacked(SIG_PRICED, uint8(0))), "a byte too many");
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, ""), "none");

        CompactAccount ca = new CompactAccount(ALICE);
        RotatingAccount ra = new RotatingAccount(ALICE);
        assertTrue(ls.signedFor(address(ca), DIGEST_PRICED, compact), "a wallet that takes the compact form");
        assertFalse(ls.signedFor(address(ca), DIGEST_PRICED, SIG_PRICED));
        assertFalse(ls.signedFor(address(ra), DIGEST_PRICED, compact), "a wallet that doesn't");
        assertTrue(ls.signedFor(address(ra), DIGEST_PRICED, SIG_PRICED));
        ls.pin(address(ca), DIGEST_PRICED, compact);
        assertTrue(ls.pinned(ls.pinKey(address(ca), DIGEST_PRICED, compact)));
        assertFalse(ls.pinned(ls.pinKey(address(ca), DIGEST_PRICED, SIG_PRICED)), "pinned under its own form only");
    }

    /// An ERC-1271 wallet whose owner is Alice answers for the vector, is pinned under the court's key, and stays
    /// pinned when it rotates its owner key, though the signature is no longer valid for it now. An EOA's pin key is
    /// the vector's.
    function test_vector_anErc1271WalletIsPinnedAndStaysPinned() public {
        assertEq(ls.pinKey(ALICE, DIGEST_PRICED, SIG_PRICED), PIN_PRICED);
        RotatingAccount w = new RotatingAccount(ALICE);
        assertTrue(ls.signedFor(address(w), DIGEST_PRICED, SIG_PRICED));
        bytes32 key = ls.pinKey(address(w), DIGEST_PRICED, SIG_PRICED);
        assertEq(key, keccak256(abi.encode(address(w), DIGEST_PRICED, keccak256(SIG_PRICED))));
        vm.expectEmit(address(ls));
        emit Listings.Pinned(address(w), DIGEST_PRICED);
        ls.pin(address(w), DIGEST_PRICED, SIG_PRICED);
        assertTrue(ls.pinned(key));
        vm.prank(ALICE);
        w.rotate(vm.addr(NODE_PK));
        assertFalse(ls.signedFor(address(w), DIGEST_PRICED, SIG_PRICED), "not valid for it now");
        assertTrue(ls.pinned(key), "still pinned");
        vm.expectRevert(Listings.BadSignature.selector);
        ls.pin(address(w), DIGEST_PRICED, SIG_PRICED);
    }

    /// Only the wallet's own key speaks for it: the same digest signed by another key (the old suites' node key, which
    /// Alice grants as an agent key elsewhere) is refused, for her and for an account she owns.
    function test_vector_anotherKeyIsRefused() public {
        bytes memory byNode = _sig(NODE_PK, DIGEST_PRICED);
        assertFalse(ls.signedFor(ALICE, DIGEST_PRICED, byNode));
        RotatingAccount w = new RotatingAccount(ALICE);
        assertFalse(ls.signedFor(address(w), DIGEST_PRICED, byNode));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.pin(ALICE, DIGEST_PRICED, byNode);
    }

    function _sig(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    // ─────────────────────────────────────────── the price

    /// `priceOf` reads the node's terms as the old court did: the priced fixture lists 1000; the unpriced one, as every
    /// listing written before prices were, lists no amount and is refused.
    function test_vector_priceOfReadsTheNodesTerms() public {
        assertEq(ls.priceOf(TERMS_PRICED), 1000);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.priceOf(TERMS_UNPRICED);
        _same(TERMS_PRICED);
        _same(TERMS_UNPRICED);
    }

    /// `listedPrice` on the node's signed listing, its contributor Alice: the listed 1000. Refused, in the old court's
    /// order, for another entry (`NotThisEntry`), terms that aren't the ones signed (`BadTerms`, and the unpriced
    /// listing's own terms, which list no amount), a signer that isn't the entry's contributor or a contributor of none
    /// (`BadSignature`), and the vector's high-s twin.
    function test_vector_listedPriceOnTheNodesListing() public {
        Listings.Listing memory priced = _nodeListing("42", TERMS_PRICED_HASH);
        Listings.Listing memory unpriced = _nodeListing("42", TERMS_UNPRICED_HASH);
        _entryIs(CONTENT_ENTRY, ALICE);
        assertEq(ls.listedPrice(CONTENT_ENTRY, priced, SIG_PRICED, TERMS_PRICED), 1000);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.listedPrice(CONTENT_ENTRY, unpriced, SIG_UNPRICED, TERMS_UNPRICED);
        vm.expectRevert(Listings.BadTerms.selector);
        ls.listedPrice(CONTENT_ENTRY, priced, SIG_PRICED, TERMS_UNPRICED);
        vm.expectRevert(Listings.NotThisEntry.selector);
        ls.listedPrice(keccak256("unbrowse/content/sha256:ab"), priced, SIG_PRICED, TERMS_PRICED);
        vm.expectRevert(Listings.NotThisEntry.selector);
        ls.listedPrice(keccak256("unbrowse/entry/a1b2c3"), priced, SIG_PRICED, TERMS_PRICED);
        (bytes32 r, bytes32 s, uint8 v) = _split(SIG_PRICED);
        bytes memory twin = abi.encodePacked(r, bytes32(N - uint256(s)), v == 27 ? 28 : 27);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(CONTENT_ENTRY, priced, twin, TERMS_PRICED);
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(CONTENT_ENTRY, priced, _sig(NODE_PK, DIGEST_PRICED), TERMS_PRICED);
        _entryIs(CONTENT_ENTRY, vm.addr(NODE_PK));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(CONTENT_ENTRY, priced, SIG_PRICED, TERMS_PRICED);
        _entryIs(CONTENT_ENTRY, address(0));
        vm.expectRevert(Listings.BadSignature.selector);
        ls.listedPrice(CONTENT_ENTRY, priced, SIG_PRICED, TERMS_PRICED);
    }

    /// `priceOf` agrees with the old court's parser on any bytes at all.
    function testFuzz_priceOf_matchesTheOldCourt(bytes calldata t) public view {
        _same(t);
    }

    /// And on terms shaped as the node writes them, with a description of any bytes (quotes and backslashes included),
    /// any amount, and the mutations the parser must refuse: a leading zero, no digits, a non-digit, another currency,
    /// the price object's keys in another order, too many digits, or the bytes cut short anywhere.
    function testFuzz_priceOf_matchesTheOldCourtOnTermsShapes(
        bytes calldata description,
        uint256 amount,
        uint8 shape,
        uint256 cut
    ) public view {
        bytes memory a = bytes(vm.toString(amount));
        shape %= 8;
        if (shape == 1) a = bytes.concat("0", a);
        if (shape == 2) a = "";
        if (shape == 3) a = bytes.concat(a, "x");
        if (shape == 6) a = bytes.concat(a, a);
        bytes memory price = shape == 4
            ? bytes.concat('","price":{"amount":"', a, '","currency":"UNB","kind":"detail_fee"}')
            : shape == 5
                ? bytes.concat('","price":{"currency":"USDC","amount":"', a, '","kind":"detail_fee"}')
                : bytes.concat('","price":{"amount":"', a, '","currency":"USDC","kind":"detail_fee"}');
        bytes memory t = bytes.concat('{"description":"', description, price, ',"response":null}');
        if (shape == 7) {
            uint256 n = cut % (t.length + 1);
            assembly ("memory-safe") {
                mstore(t, n)
            }
        }
        _same(t);
    }

    /// `ls.priceOf(t)` returns what the old court read, or refuses `BadTerms` where it read nothing.
    function _same(bytes memory t) internal view {
        (bool ok, uint256 p) = court.price(t);
        try ls.priceOf(t) returns (uint256 q) {
            assertTrue(ok, "a price the old court didn't read");
            assertEq(q, p, "another price than the old court's");
        } catch (bytes memory why) {
            assertFalse(ok, "refused a price the old court read");
            assertEq(bytes4(why), Listings.BadTerms.selector);
        }
    }
}
