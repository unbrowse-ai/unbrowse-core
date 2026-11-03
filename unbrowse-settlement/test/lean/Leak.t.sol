// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {routes2} from "../utils/Stakes.sol";
import {ListingsBase} from "./Listings.t.sol";

/// Leak proofs (R6.15 (b), R6.36; spec §73.7): a zero-knowledge proof, checked by the pinned verifier, that the body a
/// listing names matches a detector pattern. Here the verifier is SP1's mock shape, which takes an empty proof; the
/// real Groth16 verifier is checked against a real proof in `LeakGroth16Test`.
contract LeakTest is ListingsBase {
    /// The body's SHA-256, as `CONTENT` names it.
    bytes32 constant DIGEST = 0xabababababababababababababababababababababababababababababababab;
    uint32 constant K = 5;
    bytes32 route;
    RouteStakes st;
    FraudCourt court;
    address reporter = makeAddr("reporter");
    address backer = makeAddr("alice's backer");

    event Leaked(
        bytes32 indexed digest,
        bytes32 indexed entry,
        bytes32 indexed domainHash,
        address leaker,
        uint32 pattern,
        uint32 version,
        address by,
        bool committed
    );

    function setUp() public override {
        super.setUp();
        route = ls.routeKeyOf("a1b2c3");
        st = s.stakes();
        court = st.court();
        // Alice's listing is credited and serves lines, so she has claims vesting.
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        // The payer verifies the route: it stakes there, and its lines through Alice's entry are its checks.
        unb.faucet(payer, 10 ether);
        vm.startPrank(payer);
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(route, 6 ether);
        vm.stopPrank();
        _claimN(_id(CONTENT), 1, 1 ether);
    }

    // ── helpers

    function _claimN(bytes32 id, uint256 n, uint256 amount) internal {
        for (uint256 i; i < n; ++i) {
            Batch memory b = _batch(id, amount);
            s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        }
    }

    function _warp(uint64 epochs) internal {
        vm.warp(block.timestamp + uint256(epochs) * EPOCH);
        nextIndex = 0;
    }

    function _values(bytes32 digest, uint32 k, uint32 v) internal pure returns (bytes memory) {
        return abi.encode(digest, k, v);
    }

    function _signed(uint256 pk, string memory content) internal view returns (Listings.Listing memory l, bytes memory sig) {
        l = _listing(vm.addr(pk), content);
        sig = _sig(pk, ls.digest(l));
    }

    function _commit(address by) internal {
        bytes32 c = court.commitment(court.leakOf(DIGEST), by, court.leakEvidenceOf(_values(DIGEST, K, 1), ""));
        vm.prank(by);
        court.commit(c);
    }

    function _reveal(address by) internal {
        (Listings.Listing memory l, bytes memory sig) = _signed(ALICE_PK, CONTENT);
        vm.prank(by);
        court.revealLeak(l, sig, _values(DIGEST, K, 1), "");
    }

    function _prove(address by) internal {
        _commit(by);
        _warp(1);
        _reveal(by);
    }

    function _filled(address w) internal view returns (uint256 f) {
        (,, f,,,) = s.bondOf(w);
    }

    // ── the penalty: the leaker's bond only (R6.16, R6.31, R6.33)

    /// The leaker loses its whole bond, the UNB delegated to it and its claims still vesting, as for any fraud; the
    /// reporter's share waits in the court for the earliest commitment revealed. No backer's stake is frozen or
    /// burned, and nobody, the leaker included, is marked.
    function test_leak_forfeitsOnlyTheLeakersBondAndPaysTheCommittedReporter() public {
        uint256 b = 5 ether;
        unb.faucet(backer, b);
        vm.startPrank(backer);
        unb.approve(address(st), b);
        st.delegate(alice, _agentId(alice), b, routes2(route, HOME));
        vm.stopPrank();
        vm.prank(alice);
        st.stakeOn(route, 3 ether);
        assertGt(s.vestingOf(alice), 0);
        uint256 supply = unb.totalSupply();
        uint256 own = _own(alice);
        (, bytes32 domainHash,,) = s.entry(_id(CONTENT));
        _commit(reporter);
        _warp(1);
        vm.expectEmit(true, true, true, true, address(court));
        emit Leaked(DIGEST, _id(CONTENT), domainHash, alice, K, 1, reporter, true);
        _reveal(reporter);
        assertEq(_filled(alice), 0, "her bond is forfeited");
        assertEq(st.delegated(alice), 0, "and what was delegated to her");
        assertEq(s.vestingOf(alice), 0, "and her claims still vesting");
        assertEq(unb.balanceOf(address(court)), own / 4, "a quarter of her own bond, held for the reporter");
        assertEq(supply - unb.totalSupply(), own - own / 4 + b, "the rest of hers and all delegated burned");
        // The verifier that checked through her entry keeps its stake, and nobody is marked.
        (uint256 count,) = st.proofsOn(route, _id(CONTENT));
        assertEq(count, 0, "no proof is opened on the route, so there is none to register backers under");
        (uint256 staked,,) = st.stakeOf(route, payer);
        assertEq(staked, 6 ether, "the backer's stake is untouched");
        assertFalse(st.marked(payer), "the backer isn't marked");
        assertFalse(st.marked(alice), "nor the leaker");
        assertEq(st.frauds(alice), 1, "the proof stays on her identity");
        _warp(court.VEST_EPOCHS() + 1);
        court.close(court.leakOf(DIGEST));
        assertEq(unb.balanceOf(reporter), own / 4);
    }

    /// A revealed proof with no commitment still forfeits, and its share is burned.
    function test_leak_aRevealWithNoCommitmentForfeitsAndBurnsTheShare() public {
        uint256 own = _own(alice);
        _reveal(reporter);
        assertEq(_filled(alice), 0);
        uint256 supply = unb.totalSupply();
        _warp(court.VEST_EPOCHS() + 1);
        court.close(court.leakOf(DIGEST));
        assertEq(unb.balanceOf(reporter), 0);
        assertEq(supply - unb.totalSupply(), own / 4, "the share is burned");
    }

    /// The first valid commitment wins, as for an equivocation: a bot that copies the revealed proof takes nothing.
    function test_leak_theFirstValidCommitmentWinsTheShare() public {
        address bot = makeAddr("bot");
        uint256 own = _own(alice);
        _commit(reporter);
        vm.roll(block.number + 1);
        _commit(bot);
        (Listings.Listing memory l, bytes memory sig) = _signed(ALICE_PK, CONTENT);
        vm.prank(bot);
        vm.expectRevert(FraudCourt.TooEarly.selector);
        court.revealLeak(l, sig, _values(DIGEST, K, 1), "");
        _warp(1);
        _reveal(bot);
        _reveal(reporter);
        _warp(court.VEST_EPOCHS() + 1);
        court.close(court.leakOf(DIGEST));
        assertEq(unb.balanceOf(reporter), own / 4);
        assertEq(unb.balanceOf(bot), 0);
    }

    // ── the takedown (R6.36, R7.20)

    /// Once proven, the entry is taken down: no later line on it is paid, so the claim fails and the payer is charged
    /// nothing, even after the leaker bonds again.
    function test_leak_aTakenDownEntryPaysNoLaterLine() public {
        _prove(reporter);
        assertTrue(st.takenDown(keccak256(abi.encode(alice, route))), "her entries on the route are taken down");
        (,,, bool live) = s.entry(_id(CONTENT));
        assertFalse(live, "it stops being live");
        (uint256 balance,,) = s.account(payer);
        Batch memory b = _batch(_id(CONTENT), 1 ether);
        vm.expectRevert(RouteStakes.TakenDown.selector);
        s.claimBatch(b.vs, b.sigs, b.lines, b.proofs);
        (uint256 after_,,) = s.account(payer);
        assertEq(after_, balance, "the payer is charged nothing");
        // Another contributor's entry on the same route is paid as before.
        Listings.Shown memory other = _postOne(COPIER_PK, "sha256:another-body");
        _claimWith(_one(other), _id("sha256:another-body"), 1 ether);
    }

    /// Every entry is credited from the listing its first claim showed (R2.18): a signed listing no claim credited is
    /// no entry, and proves nothing against its signer.
    function test_leak_aListingNoClaimCreditedProvesNothing() public {
        Listings.Listing memory l = _listing(mallory, CONTENT);
        l.routeId = "never-claimed";
        bytes memory sig = _sig(MALLORY_PK, ls.digest(l));
        vm.expectRevert(FraudCourt.NotTheirEntry.selector);
        court.revealLeak(l, sig, _values(DIGEST, K, 1), "");
    }

    /// The takedown is of the leaker's entries on the route: a clean body it lists there later, credited by a claim, is
    /// still paid nothing, so leaking costs the route for good.
    function test_leak_theLeakersLaterListingOnTheRouteIsPaidNothing() public {
        _prove(reporter);
        Listings.Shown memory again = _postOne(ALICE_PK, "sha256:a-clean-body");
        Batch memory b = _batch(_id("sha256:a-clean-body"), 1 ether);
        bytes[] memory terms = new bytes[](1);
        terms[0] = TERMS;
        vm.expectRevert(RouteStakes.TakenDown.selector);
        ls.showAndClaim(_one(again), terms, b.vs, b.sigs, b.lines, b.proofs);
    }

    // ── what proves a leak

    /// The proof must name this listing's body, the pinned detector version and a pattern.
    function test_leak_onlyTheListedBodyAndThePinnedVersionProve() public {
        (Listings.Listing memory l, bytes memory sig) = _signed(ALICE_PK, CONTENT);
        bytes32 other = 0xcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd;
        vm.expectRevert(FraudCourt.NotThisLeak.selector);
        court.revealLeak(l, sig, _values(other, K, 1), "");
        vm.expectRevert(FraudCourt.NotThisLeak.selector);
        court.revealLeak(l, sig, _values(DIGEST, K, 2), "");
        vm.expectRevert(FraudCourt.NotThisLeak.selector);
        court.revealLeak(l, sig, _values(DIGEST, 0, 1), "");
    }

    /// A proof the verifier rejects proves nothing.
    function test_leak_aProofTheVerifierRejectsReverts() public {
        (Listings.Listing memory l, bytes memory sig) = _signed(ALICE_PK, CONTENT);
        vm.expectRevert(SP1MockVerifier.NotAMockProof.selector);
        court.revealLeak(l, sig, _values(DIGEST, K, 1), hex"01");
        assertGe(_filled(alice), OWN_STAKE, "nothing forfeited");
    }

    /// The listing must be signed by the key that speaks for its identity, and be of an entry of theirs.
    function test_leak_needsTheLeakersSignedListingOfTheirEntry() public {
        Listings.Listing memory l = _listing(alice, CONTENT);
        bytes memory forged = _sig(MALLORY_PK, ls.digest(l));
        vm.expectRevert(FraudCourt.BadSignature.selector);
        court.revealLeak(l, forged, _values(DIGEST, K, 1), "");
        // Mallory signs a listing of Alice's body: the entry isn't Mallory's.
        (Listings.Listing memory m, bytes memory ms) = _signed(MALLORY_PK, CONTENT);
        vm.expectRevert(FraudCourt.NotTheirEntry.selector);
        court.revealLeak(m, ms, _values(DIGEST, K, 1), "");
    }

    /// A leak case has no vote: nothing of a backer's is at stake to spare.
    function test_leak_hasNoVote() public {
        _prove(reporter);
        bytes32 key = court.leakOf(DIGEST);
        bytes32[] memory rs = new bytes32[](1);
        rs[0] = route;
        assertFalse(court.isJuror(key, payer, rs));
        vm.prank(payer);
        vm.expectRevert(FraudCourt.NotAJuror.selector);
        court.commitVote(key, bytes32(uint256(1)), rs);
    }

    /// What revealing a leak costs, beside the verifier's own check (the mock's is next to nothing).
    function test_gas_revealLeak() public {
        _commit(reporter);
        _warp(1);
        (Listings.Listing memory l, bytes memory sig) = _signed(ALICE_PK, CONTENT);
        bytes memory values = _values(DIGEST, K, 1);
        vm.prank(reporter);
        uint256 g = gasleft();
        court.revealLeak(l, sig, values, "");
        emit log_named_uint("revealLeak gas, mock verifier", g - gasleft());
    }
}
