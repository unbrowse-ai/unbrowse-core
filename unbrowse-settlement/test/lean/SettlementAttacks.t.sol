// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";

/// The attacks the 2026-11-02 audit found on Settlement's claims and identities (S-1), built from its PoC's walk and
/// named for the property that now stops it.
contract SettlementAttacksTest is LeanClaims {
    uint256 internal constant PRICE = 1 ether; // the contributor's fee, in an 18-decimal USDC
    uint256 internal constant STRANGER_AGENT = 0xB0B;
    address internal builder2;
    address internal stranger = makeAddr("stranger");
    address internal server = makeAddr("server");
    bytes32 internal ENTRY_B;
    uint256 internal _ix;

    function setUp() public {
        _setUpLean(18, 1_000_000 ether, 1_000_000 ether);
        builder2 = _wallet("builder2");
        ENTRY_B = _list(builder2, "entry-b", "news.example", PRICE);
        _deposit(stranger, 1_000 ether);
        _authorize(stranger, vm.addr(STRANGER_AGENT), 1_000 ether);
    }

    /// `p` pays `amount` for one passed line on `entry`, served by another node, through its agent key `pk`, in a
    /// voucher of its own running on from what the key has claimed this epoch; claimed at once.
    function _payAmount(address p, uint256 pk, bytes32 entry, uint256 amount) internal {
        LeanSettlement.Line memory l = _line(_ix++, entry, amount, true, server);
        address a = vm.addr(pk);
        uint64 e = s.epoch();
        LeanSettlement.Voucher memory v =
            LeanSettlement.Voucher(p, a, e, s.claimedOf(p, a, e) + amount, 0, 0, s.lineLeaf(l));
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = abi.encodePacked(r, ss, sv);
        vm.prank(submitter);
        s.claimBatch(vs, sigs, _one(l), new bytes32[][](1));
    }

    /// S-1: ten wallets with no deposit sign zero-amount lines to one contributor's entry. None of them is counted a
    /// payer of that entry (`coin.check`): a line that pays nothing is no use of the route.
    function test_aLineForNothingCountsNoPayer() public {
        for (uint256 i; i < 10; ++i) {
            address p = makeAddr(string.concat("sybil", vm.toString(i)));
            uint256 pk = uint256(keccak256(abi.encode("sybil-agent", i)));
            vm.prank(p);
            s.authorizeAgent(vm.addr(pk), 1, 0); // no deposit, no USDC at all
            _payAmount(p, pk, ENTRY_B, 0);
            assertFalse(coinStakes.checked(ENTRY_B, p), "no payer counted for nothing");
        }
        assertFalse(coinStakes.checked(ENTRY_B, builder2), "nor its contributor");
        // A line under the contributor's fee counts none either; one at the fee does.
        _payAmount(stranger, STRANGER_AGENT, ENTRY_B, PRICE - 1);
        assertFalse(coinStakes.checked(ENTRY_B, stranger));
        _payAmount(stranger, STRANGER_AGENT, ENTRY_B, PRICE);
        assertTrue(coinStakes.checked(ENTRY_B, stranger), "a paid call at the fee counts its payer");
    }
}
