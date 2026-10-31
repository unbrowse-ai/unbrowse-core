// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";

Vm constant VM = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

/// The route stakes for the next contract `deployer` (the calling contract, `address(this)`) creates after them: deploy
/// Settlement straight after, as the node's `chain::deploy_as` does, and its constructor finds itself named.
function stakesFor(address deployer, uint64 epochLength) returns (RouteStakes) {
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 1);
    return new RouteStakes(LeanSettlement(next), epochLength);
}
