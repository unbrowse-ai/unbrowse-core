// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {StackBase} from "../utils/StackBase.sol";

/// @notice Audit round 3, L-1: `LeanSettlement.NOTE_GAS` must cover the dearest `CoinStakes.noteLine`: the first check of
///         both the payer and the contributor, each with `MAX_LOTS` lots whose pending coins have come due, on cold
///         storage. It was 500,000 against a measured 686,966, so that line's checks were dropped; it is 1,400,000.
contract NoteLineGasTest is StackBase {
    /// `LeanSettlement.NOTE_GAS` (`test_note_gas_is_what_the_stakes_test_assumes` in `test/lean` holds the two together).
    uint256 internal constant NOTE_GAS = 1_400_000;

    bytes32 private constant E = keccak256("entry");
    address private lister = makeAddr("lister");
    address private payer = makeAddr("payer");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, keccak256("site.example"));
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        _buy(payer, coin, 1_000_000 ether);
    }

    function _eightLots(address who) private {
        uint256 n = IERC20(coin).balanceOf(who) / 8;
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), type(uint256).max);
        for (uint64 d = 1; d <= 8; ++d) {
            stakes.stake(coin, n, d);
        }
        vm.stopPrank();
    }

    function test_the_dearest_note_line_fits_note_gas_with_room() public {
        assertEq(stakes.MAX_LOTS(), 8);
        _eightLots(payer);
        _eightLots(lister);
        _warpBy(2 days);
        uint64 ep = settlement.epoch();
        vm.cool(address(stakes));
        vm.cool(address(rc));
        vm.cool(address(settlement));
        vm.prank(address(settlement));
        uint256 g = gasleft();
        stakes.noteLine{gas: NOTE_GAS}(E, payer, lister, ep, true, true);
        uint256 used = g - gasleft();
        assertTrue(stakes.checked(E, payer) && stakes.checked(E, lister), "both are checked inside the leg's gas");
        emit log_named_uint("noteLine, two first checks of eight due lots each, cold (gas)", used);
        // Half as much again is left for the real Settlement's controller walks, which the mock answers in one read.
        assertLe(used * 3, NOTE_GAS * 2, "the leg's gas is at least half as much again as the dearest note");
    }
}
