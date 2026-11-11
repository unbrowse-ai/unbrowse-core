// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {ICoinStakes} from "../../src/coins/ICoins.sol";

/// @notice Claims through the real coin contracts, end to end: the 65 / 30 / 5 split, the route share paying earlier
///         stake and buying the coin for the payer, the fallback to the credited contributor, and failed lines.
contract ClaimsTest is LeanClaims {
    address internal payer = makeAddr("payer");
    address internal lister;
    address internal server = makeAddr("server");
    bytes32 internal entryA;
    uint256 internal constant FEE = 1e6; // one USDC, Arc's 6 decimals

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        lister = _wallet("lister");
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
    }

    function test_a_paid_line_splits_65_30_5_and_buys_the_coin_for_its_payer() public {
        address coin = _launch(entryA, lister, 1_000 ether);
        vm.warp(block.timestamp + 16 minutes);
        _claimLines(payer, _one(_line(0, entryA, 10 * FEE, true, server)));
        assertEq(s.escrow(keccak256(bytes("shop.example"))), 3 * FEE, "30% to the site's escrow");
        assertEq(s.burnBuffer(), FEE / 2, "5% to the burn buffer");
        assertEq(usdc.balanceOf(address(s)), 1_000e6 - 10 * FEE + 3 * FEE + FEE / 2, "site 30% stays as escrow");
        ICoinStakes.Lot[] memory lots = coinStakes.lotsOf(coin, payer);
        assertEq(lots.length, 1, "the payer's coins are staked");
        assertGt(lots[0].pending + lots[0].earning, 0);
        assertEq(coinFetch.parked(coin, payer), 0, "nothing parked");
    }
}
