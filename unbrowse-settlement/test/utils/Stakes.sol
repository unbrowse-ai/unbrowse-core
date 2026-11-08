// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";

Vm constant VM = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

// The tests' `domain.deposit` and `domain.witness_fee` (R4.15), in USDC's smallest unit. The papers leave both OPEN
// (owner), so these are test fixtures, not protocol values: any deposit that covers five fees tests the rule.
uint256 constant DOMAIN_DEPOSIT = 100e6;
uint256 constant WITNESS_FEE = 1e6;

// The tests' `domain.minority_loss` (spec §87), in basis points of an answer deposit. OPEN (owner): a test fixture.
uint256 constant MINORITY_LOSS = 2_500;

/// The route stakes for the next contract `deployer` (the calling contract, `address(this)`) creates after them: deploy
/// Settlement straight after, as the node's `chain::deploy_as` does, and its constructor finds itself named.
function stakesFor(address deployer, uint64 epochLength) returns (RouteStakes) {
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 1);
    return new RouteStakes(LeanSettlement(next), epochLength);
}

/// The route stakes and the domain proofs for the next contract `deployer` creates after them, as the node's
/// `chain::deploy_as` makes them: the stakes, then the domains, then Settlement, which finds itself named by both.
function booksFor(address deployer, uint64 epochLength, bytes memory anchors, uint64 escrowWait)
    returns (RouteStakes st, Domains dm)
{
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 2);
    st = new RouteStakes(LeanSettlement(next), epochLength);
    dm = new Domains(LeanSettlement(next), anchors, escrowWait, epochLength, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
}
