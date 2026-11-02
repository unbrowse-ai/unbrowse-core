// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// The attacks the 2026-11-02 audit found on Settlement's claims and bond price (S-1, S-2), each built from its PoC's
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

    /// S-2: four hundred joins that never post a bond leave the join price where it was; a join whose bond reaches its
    /// base presses on it as before.
    function test_aJoinWithoutABondMovesNoPrice() public {
        uint256 before_ = s.joinPriceNow();
        address L = address(s.listings());
        for (uint256 i; i < 400; ++i) {
            address w = address(uint160(uint256(keccak256(abi.encode("sybil", i)))));
            vm.prank(L);
            s.creditEntry(keccak256(abi.encode("sybil-entry", i)), w, bytes32(uint256(1)), bytes32(0));
        }
        assertEq(s.joinPriceNow(), before_, "free joins move nothing");
        _warp(1);
        s.track(builder); // closes the epoch
        assertLe(s.bondPrice(), before_, "nor the next epoch's open");

        // Joins that post their bonds still press: the price is the market's again.
        uint256 quiet = s.joinPriceNow();
        for (uint256 i; i < 40; ++i) {
            address w = makeAddr(string.concat("joiner-", vm.toString(i)));
            vm.prank(L);
            s.creditEntry(keccak256(abi.encode("joiner-entry", i)), w, bytes32(uint256(1)), bytes32(0));
            (, uint256 base,,,,,) = s.bondOf(w);
            _unb(w, base);
            vm.prank(w);
            s.postBond(base);
        }
        assertGt(s.joinPriceNow(), quiet, "bonded joins raise the price");
    }
}
