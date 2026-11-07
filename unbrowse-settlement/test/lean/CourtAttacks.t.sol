// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {ListingsBase} from "./Listings.t.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";

/// A minimal ERC-1271 smart account (the shape of Safe, Kernel, SimpleAccount): a signature is valid while it is by the
/// current owner, so rotating the owner voids every signature the old owner made.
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

/// The attacks the 2026-11-02 audit found on the fraud court's evidence (R-3, R-7), each built from its PoC's walk and
/// named for the property that now stops it.
contract CourtAttacksTest is ListingsBase {
    string constant OTHER = "sha256:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
    string constant W_CONTENT = "sha256:0101010101010101010101010101010101010101010101010101010101010101";
    uint256 constant NODE_PK = 0x90DE;
    RouteStakes st;
    FraudCourt court;
    address reporter = makeAddr("reporter");

    function setUp() public override {
        super.setUp();
        st = s.stakes();
        court = st.court();
    }

    function _warp(uint64 epochs) internal {
        vm.roll(vm.getBlockNumber() + uint256(epochs) * EPOCH);
        nextIndex = 0;
    }

    function _commit(Listings.Listing memory a, bytes memory sa, Listings.Listing memory b, bytes memory sb) internal {
        vm.prank(reporter);
        court.commit(court.commitment(court.pairOf(ls.digest(a), ls.digest(b)), reporter, court.evidenceOf(sa, sb)));
    }

    // ─────────────────────────────────────────── R-3: a smart account's evidence outlives its key

    /// A smart account lists, its listing is credited (and pinned), then it signs a conflicting listing. The reporter
    /// commits, pins the conflicting one, and the account rotates its owner key during the reveal delay: the evidence
    /// still convicts.
    function test_aSmartAccountRotatingItsKeyStillEquivocated() public {
        RotatingAccount w = new RotatingAccount(alice);
        unb.faucet(address(w), OWN_STAKE);
        vm.startPrank(address(w));
        unb.approve(address(s), type(uint256).max);
        st.stakeOn(HOME, OWN_STAKE);
        vm.stopPrank();
        Listings.Listing[] memory one = new Listings.Listing[](1);
        one[0] = _listing(address(w), W_CONTENT);
        uint256[] memory pks = new uint256[](1);
        pks[0] = ALICE_PK;
        _claimWith(_post(one, pks), _id(W_CONTENT), 10 ether);
        Listings.Listing memory a = one[0];
        Listings.Listing memory b = _listing(address(w), OTHER);
        bytes memory sa = _sig(ALICE_PK, ls.digest(a));
        bytes memory sb = _sig(ALICE_PK, ls.digest(b));
        assertTrue(court.pinned(court.pinKey(address(w), ls.digest(a), sa)), "credited, so pinned");
        _commit(a, sa, b, sb);
        court.pin(address(w), ls.digest(b), sb);
        vm.prank(alice);
        w.rotate(makeAddr("new owner key"));
        _warp(1);
        vm.prank(reporter);
        court.reveal(a, sa, b, sb);
        assertEq(st.frauds(address(w)), 1, "convicted");
        (, uint256 f,,,) = s.bondOf(address(w));
        assertEq(f, 0, "bond forfeited");
    }

    /// Nothing can be pinned that isn't valid for the wallet now.
    function test_aPinNeedsASignatureValidNow() public {
        Listings.Listing memory b = _listing(alice, OTHER);
        bytes32 d = ls.digest(b);
        bytes memory bad = _sig(MALLORY_PK, d);
        vm.expectRevert(FraudCourt.BadSignature.selector);
        court.pin(alice, d, bad);
    }

    // ─────────────────────────────────────────── R-7: a revoked key can't frame the wallet

    /// Alice grants a node key and revokes it. Whoever holds the old key then signs two conflicting listings for her
    /// identity: a proof committed after the revocation doesn't convict her.
    function test_aKeyRevokedBeforeTheCommitmentFramesNobody() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        vm.startPrank(alice);
        s.authorizeAgent(vm.addr(NODE_PK), 1 ether, 0);
        s.revokeAgent(vm.addr(NODE_PK));
        vm.stopPrank();
        _warp(2);
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, OTHER);
        bytes memory sa = _sig(NODE_PK, ls.digest(a));
        bytes memory sb = _sig(NODE_PK, ls.digest(b));
        _commit(a, sa, b, sb);
        _warp(1);
        vm.prank(reporter);
        vm.expectRevert(FraudCourt.BadSignature.selector);
        court.reveal(a, sa, b, sb);
        assertEq(st.frauds(alice), 0, "not framed");
    }

    /// A fraud the key signed while it was live, committed to before the revocation, still convicts: revoking the key
    /// afterwards doesn't undo it (R6.15).
    function test_aFraudCommittedToBeforeTheRevocationStillConvicts() public {
        _claimWith(_one(_postOne(ALICE_PK, CONTENT)), _id(CONTENT), 10 ether);
        vm.prank(alice);
        s.authorizeAgent(vm.addr(NODE_PK), 1 ether, 0);
        Listings.Listing memory a = _listing(alice, CONTENT);
        Listings.Listing memory b = _listing(alice, OTHER);
        bytes memory sa = _sig(NODE_PK, ls.digest(a));
        bytes memory sb = _sig(NODE_PK, ls.digest(b));
        _commit(a, sa, b, sb);
        vm.prank(alice);
        s.revokeAgent(vm.addr(NODE_PK));
        _warp(2);
        vm.prank(reporter);
        court.reveal(a, sa, b, sb);
        assertEq(st.frauds(alice), 1, "convicted");
    }
}
