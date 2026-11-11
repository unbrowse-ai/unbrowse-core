// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";

/// `LeanSettlement.controllerOf`: the one controller the chain can see behind a wallet, the canonical root of the set
/// its agent keys join, which FailureCap, Settlement's counting rule and the coin contracts count parties by.
contract ControllersTest is LeanClaims {
    uint256 internal constant FEE = 1e6; // one USDC, Arc's 6 decimals
    uint256 internal constant PRICE = 10 * FEE;

    address internal builder;
    bytes32 internal entryA;
    address[] internal ws;
    uint256 internal nextIndex;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        builder = _wallet("builder");
        entryA = _list(builder, "entry-a", "shop.example", FEE);
    }

    /// `n` wallets, each with an entry of its own listed.
    function _wallets(uint256 n) internal {
        for (uint256 i; i < n; ++i) {
            address w = _wallet(string.concat("w", vm.toString(i)));
            _list(w, string.concat("wit", vm.toString(i)), "news.example", FEE);
            ws.push(w);
        }
    }

    /// `payer` pays one passed line of `PRICE` on `entry`, signed by key `pk`.
    function _pay(address payer, uint256 pk, bytes32 entry) internal {
        _claim(_batch(payer, pk, _one(_line(nextIndex++, entry, PRICE, true, address(0)))));
    }

    /// `key` (a wallet with its own key) becomes `payer`'s agent key: `payer` grants it and it signs a voucher of
    /// `payer`'s that is claimed, so both sides signed for the join.
    function _keyOf(address payer, address key) internal {
        _deposit(payer, 100e6);
        _authorize(payer, key, 100e6);
        _pay(payer, ownerKey[key], entryA);
    }

    /// The controller is the canonical root of the set the agent keys join, not a pointer one hop away. Two wallets that
    /// grant each other and each sign for the other, and a chain A <- B <- C (B a key of A, C a key of B, joined in the
    /// order that once left B and C apart from A), are one controller each, and one more key joining the sets leaves
    /// one for all.
    function test_reciprocal_and_transitive_agent_keys_have_one_controller() public {
        _wallets(5);
        _keyOf(ws[0], ws[1]);
        _keyOf(ws[1], ws[0]);
        assertEq(s.controllerOf(ws[0]), s.controllerOf(ws[1]), "reciprocal keys: one controller");
        _keyOf(ws[3], ws[4]);
        _keyOf(ws[2], ws[3]);
        assertEq(s.controllerOf(ws[4]), s.controllerOf(ws[2]), "a chain: one controller");
        assertEq(s.controllerOf(ws[3]), s.controllerOf(ws[2]));
        assertTrue(s.controllerOf(ws[0]) != s.controllerOf(ws[2]), "two sets, two controllers");
        _keyOf(ws[1], ws[2]);
        for (uint256 i; i < 5; ++i) {
            assertEq(s.controllerOf(ws[i]), s.controllerOf(ws[0]), "one set, one root");
        }
    }

    /// FailureCap counts only paid use the chain can't link to the payer, by the canonical controller: a payer's line to
    /// the entry of a wallet at the far end of a key chain is its own use, and counts nothing.
    function test_failure_cap_links_transitive_agent_controllers() public {
        _wallets(3);
        _keyOf(ws[1], ws[2]); // ws[2] a key of ws[1]
        _keyOf(ws[0], ws[1]); // ws[1] a key of ws[0]
        bytes32 far = s.listings().entryIdOf("wit2"); // ws[2]'s own entry
        uint64 e = s.epoch();
        _authorize(ws[0], vm.addr(0xFA11), 100e6);
        _pay(ws[0], 0xFA11, far);
        vm.roll(vm.getBlockNumber() + 2 * EPOCH);
        (uint256 lines,,) = s.failures().countsOf(ws[0], e + 2);
        assertEq(
            lines,
            1,
            "only the line to the builder's entry (`_keyOf`) counts: one to its own set's entry is no paid use"
        );
    }
}
