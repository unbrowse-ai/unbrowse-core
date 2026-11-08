// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {DeployLean} from "../../script/DeployLean.s.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RoutePositions} from "../../src/lean/RoutePositions.sol";

/// The deploy script, run outside a broadcast.
contract DeployLeanHarness is DeployLean {
    /// The whole deployment, made by this harness rather than a broadcaster.
    function deployHere() external returns (USDC, UNB, UnbPool, LeanSettlement, RoutePositions) {
        return deploy(address(this));
    }
}

/// The deploy script's devnet deployment: Settlement finds itself named by its books, its stake cools one epoch, and
/// the route positions, deployed after it, name it and the books and UNB it holds (docs/STAKE-ROUTES.md rule 10).
contract DeployLeanTest is Test {
    /// One test, since the script reads process-wide environment variables and tests run side by side.
    function test_theDevnetDeploymentIsWired() public {
        DeployLeanHarness script = new DeployLeanHarness();
        vm.setEnv("DOMAIN_DEPOSIT", "100000000000000000000");
        vm.setEnv("DOMAIN_WITNESS_FEE", "1000000000000000000");
        vm.setEnv("DOMAIN_MINORITY_LOSS_BPS", "2500");
        (,, UnbPool pool, LeanSettlement settlement, RoutePositions positions) = script.deployHere();
        assertEq(address(settlement.pool()), address(pool));
        assertEq(address(settlement.stakes().settlement()), address(settlement), "the books name Settlement");
        assertEq(address(settlement.stakes().checks().stakes()), address(settlement.stakes()), "and their checks");
        assertEq(settlement.unbondEpochs(), 1, "claims.unbond: one epoch (Lewis, 8 November 2026)");
        assertTrue(settlement.bounties() != address(0), "the bounties ship with it");
        assertEq(address(positions.settlement()), address(settlement), "the positions name Settlement");
        assertEq(address(positions.stakes()), address(settlement.stakes()));
        assertEq(address(positions.unb()), address(settlement.unb()));
        assertTrue(positions.implementation().code.length != 0, "with the wallet every position's proxy runs");
    }
}
