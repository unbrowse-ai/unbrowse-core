// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";

/// @notice Red team re-check, PR #549 fix round: `confirm` now waits out the snipe window, but it still buys at whatever
///         price the curve has in its own block. A market confirm (limit 0, the node's default when no limit is given)
///         sent after the window can be sandwiched by anyone: buy just ahead of it, let the bounty push the price, sell
///         just after. `releaseByUse` is guarded against this by `CoinFetch.steadyPrice`; `confirm` is not. Fails while
///         a third party can profit from sandwiching a confirmation.
contract ConfirmSandwichTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 1_000_000 ether;
    uint256 private constant FRONT = 2_000_000 ether;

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

    function test_attack_a_market_confirm_after_the_snipe_window_can_be_sandwiched() public {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days));
        _warpBy(1);
        _pay(E, poster, lister, 1);
        address coin = _launch(lister, E, 1 ether);
        _warpBy(rc.SNIPE_WINDOW() + 1);
        assertEq(rc.snipeTaxBps(coin), 0);

        // Same block: mallory's buy, the poster's market confirm, mallory's sell.
        _buy(mallory, coin, FRONT);
        vm.prank(poster);
        bounties.confirm(id, E, _now());
        uint256 back = _sellAll(mallory, coin);

        emit log_named_decimal_uint("mallory's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertLe(back, FRONT, "a third party profited from sandwiching the poster's confirmation");
    }
}
