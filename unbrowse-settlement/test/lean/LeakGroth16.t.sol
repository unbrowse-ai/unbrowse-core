// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {SP1Verifier} from "../../src/lean/sp1/v6.1.0/SP1VerifierGroth16.sol";
import {booksWith} from "../utils/Stakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {ListingsBase} from "./Listings.t.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// A real leak proof (R6.15 (b)), made on 1 November 2026 by `unbrowse-leak-prover` (SP1 v6.10.0, Groth16, circuit
/// v6.1.0) for a made-up body holding a made-up credential of pattern 5. The body is not here: only its
/// SHA-256, the pattern and the version are public, which is the point.
contract LeakGroth16Test is ListingsBase {
    bytes32 constant PROGRAM = 0x00b787f48d5d302eb6e61fdf816a960ad69316fcbe4654a1097ccf0645113a07;
    bytes32 constant DIGEST = 0xf169f353b8624dc13e510d2d366bd0f328657d38f495775b3eb13c922a4fa79a;
    string constant BODY_ID = "sha256:f169f353b8624dc13e510d2d366bd0f328657d38f495775b3eb13c922a4fa79a";
    bytes constant VALUES = hex"f169f353b8624dc13e510d2d366bd0f328657d38f495775b3eb13c922a4fa79a00000000000000000000000000000000000000000000000000000000000000050000000000000000000000000000000000000000000000000000000000000001";
    bytes constant PROOF = hex"4388a21c0000000000000000000000000000000000000000000000000000000000000000002f850ee998974d6cc00e50cd0814b098c05bfade466d28573240d057f25352000000000000000000000000000000000000000000000000000000000000000009b9ebf574ba802ed237c2251c2d10a298c0d6feb3fe4a219172a83ab254bd1a10034d28c2a4c6adb1bb5cd6f61b4f6a1905d4738cb495ff5d59f604f58379c02b1cf4a7096f4924a235bd42bdaf15d5ca37864be8b204705082880da4014ae90ef9d972b31211442b952f2a3a29da658a477c59ab667df9b1b4ee930d65ea140f06b759fa27c96ff51442bc143b0bcfd7734fec64d6531a3b998ccec8e55a1d1c026ee03abca25a170a9e657af0127381951019429852bb02d47645664c0ead249bef347de83804e8e7a3248a2623e713a1418ba77fcd409734f16a44f6fac9008b79095f40e6b9c62bd539c44cd3417ce5186842c47232861398170e5a702b";

    SP1Verifier verifier;

    /// A court that checks proofs with SP1's real Groth16 verifier and the pinned leak program.
    function _books() internal override returns (RouteStakes, Domains) {
        verifier = new SP1Verifier();
        return booksWith(address(this), EPOCH, verifier, PROGRAM, TestZone.anchors(), 14);
    }

    /// SP1's verifier accepts the real proof, and what it costs to check one.
    function test_groth16_theVerifierAcceptsTheRealProof() public {
        uint256 g = gasleft();
        verifier.verifyProof(PROGRAM, VALUES, PROOF);
        emit log_named_uint("SP1 Groth16 verifyProof gas", g - gasleft());
    }

    /// Any other public values, or another program, fail: the proof is bound to the body's hash, the pattern and the
    /// version.
    function test_groth16_otherValuesOrAnotherProgramFail() public {
        bytes memory other = VALUES;
        other[31] = other[31] ^ 0x01;
        vm.expectRevert();
        verifier.verifyProof(PROGRAM, other, PROOF);
        bytes memory pattern = VALUES;
        pattern[63] = pattern[63] ^ 0x02;
        vm.expectRevert();
        verifier.verifyProof(PROGRAM, pattern, PROOF);
        vm.expectRevert();
        verifier.verifyProof(bytes32(uint256(PROGRAM) ^ 1), VALUES, PROOF);
    }

    /// The court takes the real proof: the leaker's bond is forfeited and the entry taken down.
    function test_groth16_theCourtForfeitsTheLeakerOnTheRealProof() public {
        _claimWith(_one(_postOne(ALICE_PK, BODY_ID)), _id(BODY_ID), 1 ether);
        RouteStakes st = s.stakes();
        FraudCourt court = st.court();
        Listings.Listing memory l = _listing(alice, BODY_ID);
        bytes memory sig = _sig(ALICE_PK, ls.digest(l));
        uint256 g = gasleft();
        court.revealLeak(l, sig, VALUES, PROOF);
        emit log_named_uint("revealLeak gas, real Groth16 proof", g - gasleft());
        (, uint256 filled,,,) = s.bondOf(alice);
        assertEq(filled, 0);
        assertTrue(st.takenDown(keccak256(abi.encode(alice, ls.routeKeyOf("a1b2c3")))));
    }

    /// R-1 (2026-11-02 audit): a commitment binds the evidence, not just the case. A bot that commits early to every
    /// listed digest, with no proof, holds no commitment to the proof the honest reporter later reveals; replaying
    /// that proof after it is public counts as uncommitted, and the reporter's share stays with the reporter.
    function test_aCommitmentWithoutTheProofTakesNoReporterShare() public {
        _claimWith(_one(_postOne(ALICE_PK, BODY_ID)), _id(BODY_ID), 1 ether);
        FraudCourt court = s.stakes().court();
        address bot = makeAddr("speculative bot");
        address reporter = makeAddr("reporter");
        bytes32 key = court.leakOf(DIGEST);
        // The bot can guess the public values, but not the proof.
        vm.startPrank(bot);
        court.commit(court.commitment(key, bot, court.leakEvidenceOf(VALUES, "")));
        court.commit(keccak256(abi.encode(key, bot)));
        vm.stopPrank();
        vm.roll(block.number + 100);
        vm.prank(reporter);
        court.commit(court.commitment(key, reporter, court.leakEvidenceOf(VALUES, PROOF)));
        vm.roll(vm.getBlockNumber() + EPOCH);
        Listings.Listing memory l = _listing(alice, BODY_ID);
        bytes memory sig = _sig(ALICE_PK, ls.digest(l));
        vm.prank(reporter);
        court.revealLeak(l, sig, VALUES, PROOF);
        vm.prank(bot);
        court.revealLeak(l, sig, VALUES, PROOF);
        (,,,, address rep,, uint128 share,,,,,) = court.cases(key);
        assertEq(rep, reporter, "the replay took nothing");
        assertGt(share, 0);
        vm.roll(vm.getBlockNumber() + (court.VEST_EPOCHS() + 1) * EPOCH);
        court.close(key);
        assertEq(unb.balanceOf(reporter), share, "the reporter is paid");
        assertEq(unb.balanceOf(bot), 0, "the bot is paid nothing");
    }
}
