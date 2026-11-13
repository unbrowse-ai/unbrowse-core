// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {PricedTerms} from "../utils/PricedTerms.sol";
import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {Merkle} from "../utils/Merkle.sol";
import {PosMerkle} from "../utils/PosMerkle.sol";
import {ListingsBase} from "./Listings.t.sol";

/// Drives listings the ways the network does: three contributors post roots holding listings of two contents (copies
/// among them), in blocks some roots share; anyone shows them, in any order, alone or with a claim; and anyone corrects
/// a credit. The handler keeps the earliest place shown for each content and who signed it, and what each wallet was
/// owed by the claims it was credited for.
contract ListingsHandler is Test {
    uint256 constant AGENT_PK = 0xA11CE;

    LeanSettlement public s;
    Listings public ls;
    address public payer;
    address public agent;
    uint256[3] public pks;
    address[3] public wallets;
    string[2] public contents = ["sha256:inv-content-a", "sha256:inv-content-b"];

    Listings.Shown[] internal _posted;
    /// The earliest place shown so far for each content, and the signer of the first listing shown there.
    uint64[2] public bestBlock;
    uint256[2] public bestIndex;
    address[2] public bestSigner;
    /// What each wallet was owed as contributor: the route share, 65% of every line claimed while it held the credit,
    /// which `CoinFetch` owes it while the entry has no coin (`coin.split`).
    mapping(address => uint256) public owed;
    uint256 public claims;
    /// Claims that carried a posted listing, and how many of those landed. A carried claim names the content its listing
    /// lists, so each must land: a run of random calls may hold none at all, and that says nothing about the contract.
    uint256 public carriedChances;
    uint256 public carriedClaims;
    uint256 public corrections;
    /// Set when the contract did what it must not: a correction it should have refused went through, or one it should
    /// have taken was refused. A handler's own revert is dropped by the fuzzer, so breaches are recorded.
    string public breach;
    uint256 nextIndex;
    uint256 nonce;

    constructor(LeanSettlement s_, address payer_, uint256[3] memory pks_) {
        s = s_;
        ls = s_.listings();
        payer = payer_;
        agent = vm.addr(AGENT_PK);
        pks = pks_;
        for (uint256 i; i < 3; ++i) {
            wallets[i] = vm.addr(pks_[i]);
        }
    }

    function _id(uint256 c) internal view returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", contents[c]));
    }

    function _sig(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        return abi.encodePacked(r, ss, v);
    }

    function posted() external view returns (uint256) {
        return _posted.length;
    }

    // ── actions

    /// Posts a root of `width` listings by one contributor, one of them a listing of content `c` at a random place.
    function post(uint256 who, uint256 c, uint256 width, uint256 at) external {
        uint256 pk = pks[who % 3];
        c %= 2;
        width = 1 + width % 5;
        at %= width;
        Listings.Listing[] memory l = new Listings.Listing[](width);
        bytes32[] memory leaves = new bytes32[](width);
        for (uint256 j; j < width; ++j) {
            l[j] = Listings.Listing({
                routeId: "inv-route",
                site: "shop.example",
                contentId: j == at ? contents[c] : string.concat("sha256:filler-", vm.toString(nonce++)),
                agentId: vm.toLowercase(vm.toString(vm.addr(pk))),
                version: 1,
                supersedes: "",
                terms: keccak256(PricedTerms.at(1))
            });
            leaves[j] = ls.leafOf(ls.digest(l[j]));
        }
        bytes32 root = PosMerkle.root(leaves);
        s.postRoot(root);
        _posted.push(Listings.Shown(l[at], _sig(pk, ls.digest(l[at])), root, at, PosMerkle.proof(leaves, at)));
    }

    /// The chain moves on zero to two blocks: roots posted between rolls share a block.
    function roll(uint256 n) external {
        vm.roll(block.number + n % 3);
    }

    function show(uint256 i) external {
        if (_posted.length == 0) return;
        Listings.Shown memory x = _posted[i % _posted.length];
        Listings.Shown[] memory one = new Listings.Shown[](1);
        one[0] = x;
        ls.show(one, PricedTerms.each(one, PricedTerms.at(1)));
        _saw(x);
    }

    function correct(uint256 i) external {
        if (_posted.length == 0) return;
        Listings.Shown memory x = _posted[i % _posted.length];
        uint256 c = _contentOf(x);
        (address holder,,,) = s.entry(_id(c));
        bool earlier = _earlier(x, c);
        try ls.correctCredit(x, PricedTerms.at(1)) {
            if (holder == address(0) || !earlier) breach = "a correction that should have been refused";
            _saw(x);
            corrections += 1;
        } catch {
            if (holder != address(0) && earlier) breach = "a correction that should have moved the credit";
        }
    }

    /// Claims a line of `amount` on content `c`, carrying listing `i` or none.
    function claim(uint256 c, uint256 i, bool carry, uint256 amount) external {
        c %= 2;
        amount = bound(amount, 1 ether, 20 ether);
        Listings.Shown[] memory shown = new Listings.Shown[](carry && _posted.length != 0 ? 1 : 0);
        if (shown.length == 1) {
            shown[0] = _posted[i % _posted.length];
            c = _contentOf(shown[0]);
            carriedChances += 1;
        }

        LeanSettlement.Line[] memory lines = new LeanSettlement.Line[](1);
        lines[0] = LeanSettlement.Line(nextIndex, _id(c), amount, true, new address[](0), 0);
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = s.lineLeaf(lines[0]);
        uint64 e = s.epoch();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] =
            LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, 0, 0, Merkle.root(leaves));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _sig(AGENT_PK, s.voucherDigest(vs[0]));
        bytes32[][] memory proofs = new bytes32[][](1);
        proofs[0] = Merkle.proof(leaves, 0);
        try ls.showAndClaim(shown, PricedTerms.each(shown, PricedTerms.at(1)), vs, sigs, lines, proofs) {
            nextIndex += 1;
            if (shown.length == 1) _saw(shown[0]);
            (address paid,,,) = s.entry(_id(c));
            owed[paid] += amount * 65 / 100;
            claims += 1;
            if (shown.length == 1) carriedClaims += 1;
        } catch {}
    }

    // ── bookkeeping

    function _contentOf(Listings.Shown memory x) internal view returns (uint256) {
        return keccak256(bytes(x.listing.contentId)) == keccak256(bytes(contents[0])) ? 0 : 1;
    }

    function _earlier(Listings.Shown memory x, uint256 c) internal view returns (bool) {
        uint64 at = s.rootBlock(x.root);
        return bestSigner[c] == address(0) || at < bestBlock[c] || (at == bestBlock[c] && x.index < bestIndex[c]);
    }

    function _saw(Listings.Shown memory x) internal {
        uint256 c = _contentOf(x);
        if (!_earlier(x, c)) return;
        bestBlock[c] = s.rootBlock(x.root);
        bestIndex[c] = x.index;
        bestSigner[c] = vm.addr(_pkOf(x));
    }

    function _pkOf(Listings.Shown memory x) internal view returns (uint256) {
        for (uint256 i; i < 3; ++i) {
            if (keccak256(bytes(x.listing.agentId)) == keccak256(bytes(vm.toLowercase(vm.toString(wallets[i]))))) {
                return pks[i];
            }
        }
        revert("unknown signer");
    }
}

contract ListingsInvariants is ListingsBase {
    ListingsHandler h;

    function setUp() public override {
        super.setUp();
        uint256[3] memory keys = [ALICE_PK, COPIER_PK, MALLORY_PK];
        h = new ListingsHandler(s, payer, keys);
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](8);
        acts[0] = h.post.selector;
        acts[1] = h.post.selector;
        acts[2] = h.roll.selector;
        acts[3] = h.show.selector;
        acts[4] = h.correct.selector;
        acts[5] = h.claim.selector;
        acts[6] = h.claim.selector;
        acts[7] = h.claim.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// earliest-shown-is-credited: each content is credited to the first listing shown at the earliest place shown, and
    /// Settlement pays that listing's signer.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 40
    function invariant_theEarliestListingShownIsCredited() public view {
        for (uint256 c; c < 2; ++c) {
            bytes32 id = keccak256(abi.encodePacked("unbrowse/content/", h.contents(c)));
            (address who, uint64 at, uint24 leaf) = ls.placeOf(id);
            if (h.bestSigner(c) == address(0)) {
                assertEq(at, 0, "no place without a listing shown");
                continue;
            }
            assertEq(at, h.bestBlock(c));
            assertEq(leaf, h.bestIndex(c));
            assertEq(who, h.bestSigner(c));
            (address e,,,) = s.entry(id);
            assertEq(e, who, "Settlement pays whom Listings credits");
        }
    }

    /// paid-as-credited: a wallet earns as contributor exactly the route share of the claims made while it held the
    /// credit, no more and no less: no claim's route share is held back (`heldRoute`).
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 40
    function invariant_eachWalletEarnsOnlyWhatItWasCreditedFor() public view {
        assertEq(h.breach(), "");
        address[3] memory ws = [alice, copier, mallory];
        for (uint256 i; i < 3; ++i) {
            assertEq(coinFetch.owedOf(ws[i]), h.owed(ws[i]));
        }
        assertEq(s.heldRoute(), 0, "no route share waits");
    }

    /// The runs did what they are for: every claim that carried a posted listing was taken. Forge checks this at the end of
    /// each run, and a run of random calls can post nothing or carry nothing (a CI seed on 2026-11-03 did), so the check
    /// is that each chance landed, not that a chance came up.
    function afterInvariant() external view {
        assertEq(h.carriedClaims(), h.carriedChances(), "a claim carrying a posted listing of its content was refused");
    }
}
