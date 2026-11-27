// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";

/// @notice Red team, PR #549 fix: a bounty never launches a coin, so every confirmation buys on a curve the lister
///         opened. A lister who sees the poster's market confirm (limit 0) in the mempool, sent while the entry has no
///         coin and so expected to revert `NoCoin`, launches first in the same block. The confirm then fills at once
///         inside the snipe window and burns half the bounty as snipe tax, while the lister's launch paid none and half
///         the coins bought are staked for the lister. Fails while a confirmation can buy inside the snipe window.
contract ConfirmSnipeFrontRunTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 1_000_000 ether;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        settlement.setFetch(ICoinFetch(address(fetch)));
        _list(E, lister, SITE);
    }

    function test_attack_a_launch_front_run_makes_a_market_confirm_pay_the_snipe_tax() public {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days));
        _warpBy(1);
        _pay(E, poster, lister, 1);

        // Same block: the lister's launch lands ahead of the poster's confirm.
        _launch(lister, E, 1 ether);
        uint256 supply = unb.totalSupply();
        vm.prank(poster);
        try bounties.confirm(id, E, _now(), type(uint256).max) {} catch {}

        // A confirmation should not burn the poster's bounty as snipe tax: it should wait out the window (or revert).
        assertEq(supply - unb.totalSupply(), 0, "confirm burned UNB as snipe tax");
    }
}
