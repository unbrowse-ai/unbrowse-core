// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Red team re-check, PR #549 fix round: `confirm` waits out the snipe window, but a market confirm (limit 0)
///         sent after it bought at whatever price the curve had in its own block, so anyone could sandwich it: buy just
///         ahead, let the bounty push the price, sell just after. The fix (Lundy, 14 Nov): `confirm` takes the most the
///         poster pays a coin, `maxCost`, and reverts `CostAboveMax` above it. The node sends the curve's quote with
///         `TRADE_SLIPPAGE_BPS` of slippage, as here: the front-run makes the confirmation revert and the sandwich pays
///         nothing, while a confirmation nobody moved still fills.
contract ConfirmSandwichTest is StackBase {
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

    /// A market bounty, its poster's counting line, and the lister's coin past its snipe window.
    function _ready() private returns (uint256 id, address coin) {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days));
        _warpBy(1);
        _pay(E, poster, lister, 1);
        coin = _launch(lister, E, 1 ether);
        _warpBy(rc.SNIPE_WINDOW() + 1);
        assertEq(rc.snipeTaxBps(coin), 0);
    }

    /// What the node sends: the price per coin of the curve's quote for the whole bounty, with 1% fewer coins.
    function _nodeMaxCost(address coin) private view returns (uint256) {
        (uint256 quoted,,,) = rc.quoteBuy(coin, AMOUNT);
        return Math.mulDiv(AMOUNT, 1e18, quoted * (10_000 - SLIPPAGE_BPS) / 10_000, Math.Rounding.Ceil);
    }

    function _confirm(uint256 id, uint256 maxCost) private returns (bool ok, bytes memory ret) {
        vm.prank(poster);
        (ok, ret) = address(bounties).call(abi.encodeCall(CoinBounties.confirm, (id, E, _now(), maxCost)));
    }

    function test_attack_a_market_confirm_after_the_snipe_window_can_be_sandwiched() public {
        (uint256 id, address coin) = _ready();
        uint256 maxCost = _nodeMaxCost(coin); // read before the confirmation is sent, as the node does

        // Same block: mallory's buy, the poster's market confirm, mallory's sell.
        _buy(mallory, coin, FRONT);
        (bool ok, bytes memory ret) = _confirm(id, maxCost);
        assertFalse(ok, "the front-run confirmation filled");
        assertGe(ret.length, 4);
        assertEq(bytes4(ret), CoinBounties.CostAboveMax.selector, "refused for its cost");
        assertFalse(bounties.bountyOf(id).confirmed);
        assertEq(bounties.bountyOf(id).amount, AMOUNT, "nothing spent");
        uint256 back = _sellAll(mallory, coin);

        emit log_named_decimal_uint("mallory's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertLe(back, FRONT, "a third party profited from sandwiching the poster's confirmation");
    }

    /// The bound is the confirmation's own average price per coin, fees included: one unit under it is refused, at it
    /// fills.
    function test_a_confirm_fills_at_its_max_cost_and_not_one_unit_under() public {
        (uint256 id, address coin) = _ready();
        (uint256 quoted,,,) = rc.quoteBuy(coin, AMOUNT);
        uint256 cost = Math.mulDiv(AMOUNT, 1e18, quoted, Math.Rounding.Ceil);
        (bool ok, bytes memory ret) = _confirm(id, cost - 1);
        assertFalse(ok);
        assertEq(ret, abi.encodeWithSelector(CoinBounties.CostAboveMax.selector, cost, cost - 1));
        (ok,) = _confirm(id, cost);
        assertTrue(ok, "at its cost it fills");
        assertTrue(bounties.bountyOf(id).confirmed);
    }

    function test_a_confirm_nobody_moved_fills_within_the_nodes_max_cost() public {
        (uint256 id, address coin) = _ready();
        (bool ok,) = _confirm(id, _nodeMaxCost(coin));
        assertTrue(ok, "the confirmation filled");
        assertTrue(bounties.bountyOf(id).confirmed);
        assertEq(bounties.refundableOf(id), 0, "the whole bounty bought");
    }
}
