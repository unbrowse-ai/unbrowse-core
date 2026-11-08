// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// The attack the 2026-11-02 audit found on Settlement's identities (S-2), built from its PoC's walk and named for the
/// property that now stops it. (S-1 was about the juror rule's payer count, gone with the fraud court.)
contract SettlementAttacksTest is BountiesBase {
    /// S-2: a new identity costs nothing and has no stake, so four hundred of them hold none, and the route's pool, paid
    /// only to counted stake, pays none of them.
    function test_freshIdentitiesHoldNoStakeAndEarnNoPool() public {
        address L = address(s.listings());
        for (uint256 i; i < 400; ++i) {
            address w = address(uint160(uint256(keccak256(abi.encode("sybil", i)))));
            vm.prank(L);
            s.creditEntry(keccak256(abi.encode("sybil-entry", i)), w, bytes32(uint256(1)), ROUTE_A);
            assertEq(st.assigned(w), 0, "a fresh identity has no stake, and listing needs none");
        }
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        _warp(1);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        for (uint256 i; i < 400; i += 57) {
            address w = address(uint160(uint256(keccak256(abi.encode("sybil", i)))));
            (uint256 staked,, uint256 earned) = st.stakeOf(ROUTE_A, w);
            assertEq(staked + earned, 0, "zero stake earns nothing");
        }
    }
}
