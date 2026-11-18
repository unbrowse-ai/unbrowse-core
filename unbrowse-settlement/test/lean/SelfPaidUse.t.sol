// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {ICoinBounties} from "../../src/coins/ICoins.sol";

/// @notice R6.38, spec §93: a route's paid use is what other identities paid for it. A line its contributor's own
///         party paid (`LeanSettlement.controllerOf`: the contributor, or a wallet a key links to it) moves money
///         between one party's pockets. It is paid like any line (the 65 / 30 / 5 split), but it counts for nothing:
///         it checks nobody, moves no latest-passed flag, adds no bounty use and nothing towards the content's credit
///         window. A line another identity paid counts.
contract SelfPaidUseTest is LeanClaims {
    uint256 internal constant FEE = 1e6; // one USDC, Arc's 6 decimals
    uint256 internal constant PRICE = 10 * FEE;
    uint256 internal constant LISTER_KEY_PK = 0x115E;

    address internal payer = makeAddr("payer");
    address internal server = makeAddr("server");
    address internal lister;
    address internal listerKey;
    bytes32 internal entryA;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        lister = _wallet("lister");
        listerKey = vm.addr(LISTER_KEY_PK);
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
        _deposit(lister, 1_000e6);
        _authorize(lister, listerKey, 1_000e6);
    }

    function _escrow() internal view returns (uint256) {
        (, bytes32 d,,) = s.entry(entryA);
        return s.escrow(d);
    }

    /// @dev `who` pays one passed line of `PRICE` on entry A, served by `server`, signed by key `pk`.
    function _pays(address who, uint256 pk, uint256 index) internal {
        _claim(_batch(who, pk, _one(_line(index, entryA, PRICE, true, server))));
    }

    function _expectNoBountyUse(address who) internal {
        vm.expectCall(
            address(coinBounties), abi.encodeCall(ICoinBounties.onCountingLine, (entryA, who, PRICE)), uint64(0)
        );
    }

    function test_a_line_its_contributor_pays_is_paid_but_counts_for_nothing() public {
        _expectNoBountyUse(lister);
        _pays(lister, LISTER_KEY_PK, 0);

        assertEq(_escrow(), PRICE * 30 / 100, "the site's share is paid");
        assertEq(s.burnBuffer(), PRICE - PRICE * 30 / 100 - PRICE * 65 / 100, "the burn is taken");
        assertEq(coinFetch.owedOf(lister), PRICE * 65 / 100, "the route share is sent on, here back to its contributor");

        assertFalse(coinStakes.checked(entryA, lister), "no check earned from one's own party");
        (bool passed, uint64 at) = coinStakes.latestPassed(entryA, lister);
        assertFalse(passed, "no latest-passed flag");
        assertEq(at, 0);
        assertEq(s.listings().paidUse(entryA), 0, "nothing towards the credit window");
    }

    /// The same for a second wallet the contributor's key signed for: the key joins it to the contributor's party.
    function test_a_line_a_wallet_of_the_contributors_party_pays_counts_for_nothing() public {
        _pays(lister, LISTER_KEY_PK, 0); // the key acts for the lister: one party
        address second = makeAddr("lister's second wallet");
        _deposit(second, 1_000e6);
        _authorize(second, listerKey, 1_000e6);
        _expectNoBountyUse(second);
        _pays(second, LISTER_KEY_PK, 0);

        assertEq(s.controllerOf(second), s.controllerOf(lister), "one party");
        assertEq(_escrow(), 2 * (PRICE * 30 / 100), "paid");
        assertFalse(coinStakes.checked(entryA, second), "no check");
        (bool passed,) = coinStakes.latestPassed(entryA, second);
        assertFalse(passed, "no flag");
        assertEq(s.listings().paidUse(entryA), 0, "nothing towards the credit window");
    }

    function test_a_line_another_identity_paid_counts() public {
        vm.expectCall(address(coinBounties), abi.encodeCall(ICoinBounties.onCountingLine, (entryA, payer, PRICE)), 1);
        _pays(payer, agentPk, 0);

        assertTrue(s.controllerOf(payer) != s.controllerOf(lister));
        assertTrue(coinStakes.checked(entryA, payer), "served by another identity: checked");
        (bool passed,) = coinStakes.latestPassed(entryA, payer);
        assertTrue(passed, "its flag");
        assertEq(s.listings().paidUse(entryA), PRICE, "towards the credit window");
    }
}
