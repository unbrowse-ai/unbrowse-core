// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {DeployLean} from "../../script/DeployLean.s.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {SP1Verifier} from "../../src/lean/sp1/v6.1.0/SP1VerifierGroth16.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RoutePositions} from "../../src/lean/RoutePositions.sol";

/// The deploy script's own choice of leak verifier, outside a broadcast.
contract DeployLeanHarness is DeployLean {
    function leakVerifierOf() external returns (address, bytes32) {
        return leakVerifier();
    }

    /// The whole deployment, made by this harness rather than a broadcaster.
    function deployHere() external returns (USDC, UNB, UnbPool, LeanSettlement, RoutePositions) {
        return deploy(address(this));
    }
}

/// The deploy script's leak verifier (R6.15 (b), `fraud.proof_system`; audit H2, #178): SP1's mock takes empty proofs,
/// so with it anyone could forfeit any bond. Only a local devnet (chain 31337) gets it; any other chain names SP1's
/// Groth16 verifier and the pinned leak program, and is refused the mock even when it is named by address.
contract DeployLeanTest is Test {
    bytes32 constant PROGRAM = keccak256("the pinned leak program");

    /// One test, since the script reads process-wide environment variables and tests run side by side.
    function test_onlyALocalDevnetGetsTheMockLeakVerifier() public {
        DeployLeanHarness script = new DeployLeanHarness();
        vm.setEnv("LEAK_VERIFIER", vm.toString(address(0)));
        vm.setEnv("LEAK_PROGRAM", vm.toString(bytes32(0)));

        // A local devnet that names neither gets the mock.
        vm.chainId(31337);
        (address devnet, bytes32 none) = script.leakVerifierOf();
        assertEq(devnet.codehash, keccak256(type(SP1MockVerifier).runtimeCode), "the devnet's mock");
        assertEq(none, bytes32(0));

        // Any other chain must name a verifier,
        vm.chainId(5042002);
        vm.expectRevert(bytes("name LEAK_VERIFIER and LEAK_PROGRAM"));
        script.leakVerifierOf();
        // one with code,
        vm.setEnv("LEAK_VERIFIER", vm.toString(makeAddr("nothing here")));
        vm.expectRevert(bytes("LEAK_VERIFIER has no code"));
        script.leakVerifierOf();
        // never the mock, even named by address,
        vm.setEnv("LEAK_VERIFIER", vm.toString(address(new SP1MockVerifier())));
        vm.setEnv("LEAK_PROGRAM", vm.toString(PROGRAM));
        vm.expectRevert(bytes("LEAK_VERIFIER is the mock"));
        script.leakVerifierOf();
        // and the program its proofs must be of.
        address groth16 = address(new SP1Verifier());
        vm.setEnv("LEAK_VERIFIER", vm.toString(groth16));
        vm.setEnv("LEAK_PROGRAM", vm.toString(bytes32(0)));
        vm.expectRevert(bytes("name LEAK_PROGRAM"));
        script.leakVerifierOf();

        // Groth16 and the program: taken as named.
        vm.setEnv("LEAK_PROGRAM", vm.toString(PROGRAM));
        (address live, bytes32 program) = script.leakVerifierOf();
        assertEq(live, groth16, "the named Groth16 verifier");
        assertEq(program, PROGRAM);

        vm.setEnv("LEAK_VERIFIER", vm.toString(address(0)));
        vm.setEnv("LEAK_PROGRAM", vm.toString(bytes32(0)));

        // The whole devnet deployment: Settlement finds itself named by its books, and the route positions, deployed
        // after it, name it and the books and UNB it holds (docs/STAKE-ROUTES.md rule 10).
        vm.chainId(31337);
        vm.setEnv("JUROR_STAKE", "1000000000000000000000");
        vm.setEnv("DOMAIN_DEPOSIT", "100000000000000000000");
        vm.setEnv("DOMAIN_WITNESS_FEE", "1000000000000000000");
        vm.setEnv("DOMAIN_MINORITY_LOSS_BPS", "2500");
        (,, UnbPool pool, LeanSettlement settlement, RoutePositions positions) = script.deployHere();
        assertEq(address(settlement.pool()), address(pool));
        assertEq(address(settlement.stakes().settlement()), address(settlement), "the books name Settlement");
        assertTrue(settlement.bounties() != address(0), "the bounties ship with it");
        assertEq(address(positions.settlement()), address(settlement), "the positions name Settlement");
        assertEq(address(positions.stakes()), address(settlement.stakes()));
        assertEq(address(positions.unb()), address(settlement.unb()));
        assertTrue(positions.implementation().code.length != 0, "with the wallet every position's proxy runs");
    }
}
