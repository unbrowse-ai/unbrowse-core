// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Red team final re-check, PR #549 (L-4): `confirm`'s `maxCost` bounds the price against the node's own quote,
///         and the node reads that quote just before it sends. A buy placed one block earlier is already in the quote,
///         so the bound moves with it. Mallory sees the poster's counting line claimed on the entry (public, and the
///         node confirms on its next pass), buys ahead, lets the node quote and confirm at the raised price, and sells
///         after. Fails while a third party can profit from a market confirmation by buying a block ahead of it.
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

    function test_attack_a_buy_a_block_ahead_of_the_nodes_quote_sandwiches_a_market_confirm() public {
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

        // The node: the curve's quote for the whole bounty now, with the trade slippage (`chain/bounty.rs` max_cost).
        (uint256 quoted,,,) = rc.quoteBuy(coin, AMOUNT);
        uint256 maxCost = Math.mulDiv(AMOUNT, 1e18, quoted * (10_000 - SLIPPAGE_BPS) / 10_000, Math.Rounding.Ceil);
        vm.prank(poster);
        bounties.confirm(id, E, _now(), maxCost);

        uint256 back = _sellAll(mallory, coin);
        emit log_named_decimal_uint("mallory's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertLe(back, FRONT, "a third party profited from buying a block ahead of the poster's confirmation");
    }
}
