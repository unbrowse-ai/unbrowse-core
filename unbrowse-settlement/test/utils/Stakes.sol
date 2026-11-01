// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {ISP1Verifier, SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";

Vm constant VM = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

// The leak program's key the tests' court pins: any constant, since their verifier is SP1's mock shape.
bytes32 constant LEAK_PROGRAM = keccak256("unbrowse-leak-program, tests");

/// The route stakes for the next contract `deployer` (the calling contract, `address(this)`) creates after them: deploy
/// Settlement straight after, as the node's `chain::deploy_as` does, and its constructor finds itself named.
function stakesFor(address deployer, uint64 epochLength) returns (RouteStakes) {
    return stakesWith(deployer, epochLength, new SP1MockVerifier(), LEAK_PROGRAM);
}

// The same, with the leak proof checked by `verifier` against `program`. Made before the address is reckoned, so the
// route stakes are still the deployer's next contract but one.
function stakesWith(address deployer, uint64 epochLength, ISP1Verifier verifier, bytes32 program) returns (RouteStakes) {
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 1);
    return new RouteStakes(LeanSettlement(next), epochLength, verifier, program);
}
