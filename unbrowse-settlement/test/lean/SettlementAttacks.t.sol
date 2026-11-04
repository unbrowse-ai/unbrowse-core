// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// The attacks the 2026-11-02 audit found on Settlement's claims and identities (S-1, S-2), each built from its PoC's
/// walk and named for the property that now stops it.
contract SettlementAttacksTest is BountiesBase {
    /// S-1: ten wallets with no deposit sign zero-amount lines to one contributor's entry. None of them is a payer of
    /// that contributor's: a line that pays nothing is no use of the route.
    function test_aLineForNothingCountsNoPayer() public {
        uint256 before_ = st.payersOf(builder2);
        for (uint256 i; i < 10; ++i) {
            address p = makeAddr(string.concat("sybil", vm.toString(i)));
            uint256 pk = uint256(keccak256(abi.encode("sybil-agent", i)));
            vm.prank(p);
            s.authorizeAgent(vm.addr(pk), 1, 0); // no deposit, no USDC at all
            _payAmount(p, pk, ENTRY_B, 0);
        }
        assertEq(st.payersOf(builder2), before_, "no payer counted for nothing");
        // A line under the contributor's fee counts none either; one at the fee does.
        _payAmount(stranger, STRANGER_AGENT, ENTRY_B, _price() - 1);
        assertEq(st.payersOf(builder2), before_);
        _payAmount(stranger, STRANGER_AGENT, ENTRY_B, _price());
        assertEq(st.payersOf(builder2), before_ + 1, "a paid call at the fee counts its payer");
    }

    /// S-2, as R6.37 reads it since spec §85 retired the join price: a new identity costs nothing and has no stake, so
    /// four hundred of them hold no bond, and the route's pool, paid only to counted stake, pays none of them.
    function test_freshIdentitiesHoldNoStakeAndEarnNoPool() public {
        address L = address(s.listings());
        for (uint256 i; i < 400; ++i) {
            address w = address(uint160(uint256(keccak256(abi.encode("sybil", i)))));
            vm.prank(L);
            s.creditEntry(keccak256(abi.encode("sybil-entry", i)), w, bytes32(uint256(1)), ROUTE_A);
            (uint256 bond,,,, bool joined,) = s.bondOf(w);
            assertEq(bond, 0, "a fresh identity has no stake");
            assertTrue(joined, "and joined for nothing");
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
