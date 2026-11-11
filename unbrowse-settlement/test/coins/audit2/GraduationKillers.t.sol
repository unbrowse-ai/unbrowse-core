// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {GraduationBase} from "../utils/GraduationBase.sol";
import {GradStakesMock} from "../utils/GraduationMocks.sol";
import {CoinState} from "../../../src/coins/ICoins.sol";

/// @notice Audit round 2 (skills): kills the surviving graduation mutant CG10.
contract GraduationKillersTest is GraduationBase {
    /// Kills CG10 (`_parkedUnbTotal` not reduced when parked fees are paid): fees that waited and were then paid must
    /// stop counting against the next coin's seed, or that coin's graduation fails `NotReceived`.
    function test_CG10_paid_out_parked_fees_never_block_a_later_graduation() public {
        address coin = _graduatedCoin();
        stakes.setMode(GradStakesMock.Mode.Revert);
        _poolBuy(bob, coin, 2_000_000 ether);
        grad.collectFees(coin); // stakes refuses: the fees wait here
        (uint256 parked,) = grad.parkedOf(coin);
        assertGt(parked, 1_000 ether);
        stakes.setMode(GradStakesMock.Mode.Ok);
        grad.collectFees(coin); // and are paid
        (parked,) = grad.parkedOf(coin);
        assertEq(parked, 0);
        (address c2,) = _launch(lister2, ENTRY2, 3_000_000 ether);
        _warpBy(10 minutes);
        _fill(alice, c2);
        assertEq(uint8(rc.stateOf(c2)), uint8(CoinState.Graduated), "a later coin graduates in its filling buy");
    }
}
