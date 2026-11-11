// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {console2} from "forge-std/console2.sol";
import {StackBase} from "../utils/StackBase.sol";

/// @notice Audit round 2 L-5: `post` takes any deadline and any amount, so one bounty of a wei keeps its site counting
///         for its whole term, and a deadline past 2^48 made the use views revert. What a line costs does not depend on
///         how many bounties are open, or for how long (no loop reads them), and a use key holds any `uint64` second.
contract BountyFarDeadlineTest is StackBase {
    bytes32 private constant SITE_A = keccak256("one-bounty.example");
    bytes32 private constant SITE_B = keccak256("many-bounties.example");
    bytes32 private constant EA = keccak256("entry on A");
    bytes32 private constant EB = keccak256("entry on B");
    address private lister = makeAddr("lister");
    address private opener = makeAddr("opener");
    address private alice = makeAddr("alice");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_modelScale());
        settlement.setEpochSeconds(1 days);
        _list(EA, lister, SITE_A);
        _list(EB, lister, SITE_B);
        _fundUnb(opener, 100);
        vm.startPrank(opener);
        bounties.post(SITE_A, 1, 0, type(uint64).max);
        for (uint256 i; i < 40; ++i) {
            bounties.post(SITE_B, 1, 0, uint64(_now() + 1 + i * 1 days));
        }
        vm.stopPrank();
        _warpBy(1);
        _pay(EA, alice, lister, 1);
        _pay(EB, alice, lister, 1);
        _warpBy(1);
    }

    function _lineGas(bytes32 entryId) private returns (uint256 used) {
        vm.cool(address(bounties));
        vm.cool(address(settlement));
        uint256 paid = scale.linePrice;
        vm.prank(address(settlement));
        uint256 g = gasleft();
        bounties.onCountingLine(entryId, alice, paid);
        used = g - gasleft();
    }

    /// @notice A counting line costs the same with one bounty open for its site, for ever, as with forty: within a few
    ///         gas, from the values read (the first call in a test pays a few thousand more for warming the test itself,
    ///         so one line is measured first and dropped).
    function test_a_lines_cost_does_not_depend_on_the_bounties_open() public {
        _lineGas(EA);
        _warpBy(1);
        uint256 forty = _lineGas(EB);
        uint256 one = _lineGas(EA);
        console2.log("counting line, cold, one bounty open / forty open", one, forty);
        assertApproxEqAbs(one, forty, 50);
    }

    /// @notice A bounty whose deadline is the last `uint64` second reads its use (it never settles: its deadline never
    ///         passes, which is the poster's own choice).
    function test_a_deadline_past_2_pow_48_reads_its_use() public view {
        assertEq(bounties.useOf(0, EA), scale.linePrice);
        assertEq(bounties.bountyOf(0).deadline, type(uint64).max);
    }
}
