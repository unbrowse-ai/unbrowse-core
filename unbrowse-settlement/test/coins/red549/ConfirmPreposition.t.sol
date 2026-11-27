// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Red team final re-check, PR #549 (L-4), kept as a contract-level scenario: `confirm` holds a confirmation to
///         whatever `maxCost` it is sent, and no more. Mallory sees the poster's counting line claimed on the entry and
///         buys a block ahead; a `maxCost` taken from the quote after that push already includes it, so the confirmation
///         fills and the sandwich pays. That is what this test asserts. The guard is in the node, not here: it fixes the
///         cap when the owner allows the confirmation, before the line is public, and never raises it for a retry, so
///         the node never sends a `maxCost` taken from a pushed quote (`unbrowse-node/app/src/chain/tests.rs`,
///         `a_confirm_keeps_its_cap_when_the_price_is_pushed_on_a_local_chain`).
contract ConfirmPrepositionTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 1_000_000 ether;
    uint256 private constant FRONT = 2_000_000 ether;
    /// The node's `TRADE_SLIPPAGE_BPS` (`chain/coins.rs`).
    uint256 private constant SLIPPAGE_BPS = 100;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private mallory = makeAddr("mallory");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        settlement.setFetch(ICoinFetch(address(fetch)));
        _list(E, lister, SITE);
    }

    function test_scenario_a_max_cost_taken_from_a_pushed_quote_fills_at_contract_level() public {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days));
        _warpBy(1);
        _pay(E, poster, lister, 1); // the poster's counting line: the node confirms on its next pass
        address coin = _launch(lister, E, 1 ether);
        _warpBy(rc.SNIPE_WINDOW() + 1);

        // Mallory buys a block before the node reads its quote.
        _buy(mallory, coin, FRONT);
        _warpBy(12);
        vm.roll(block.number + 1);

        // A `maxCost` from the curve's quote now, after the push, with the trade slippage (`chain/bounty.rs` max_cost).
        // The node no longer sends this one: its cap was fixed before the push.
        (uint256 quoted,,,) = rc.quoteBuy(coin, AMOUNT);
        uint256 maxCost = Math.mulDiv(AMOUNT, 1e18, quoted * (10_000 - SLIPPAGE_BPS) / 10_000, Math.Rounding.Ceil);
        vm.prank(poster);
        bounties.confirm(id, E, _now(), maxCost);

        assertTrue(bounties.bountyOf(id).confirmed, "a maxCost taken from the pushed quote fills");

        uint256 back = _sellAll(mallory, coin);
        emit log_named_decimal_uint("mallory's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertGt(back, FRONT, "and the push pays: the contract alone doesn't stop it, the node's kept cap does");
    }
}
