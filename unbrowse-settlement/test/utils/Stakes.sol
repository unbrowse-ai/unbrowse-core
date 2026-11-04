// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {ISP1Verifier, SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";

Vm constant VM = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

// The leak program's key the tests' court pins: any constant, since their verifier is SP1's mock shape.
bytes32 constant LEAK_PROGRAM = keccak256("unbrowse-leak-program, tests");

// The tests' `fraud.juror_stake` (R6.34). The papers leave it OPEN (owner); any amount tests the rule, so this is a test
// fixture, not a protocol value.
uint256 constant JUROR_STAKE = 1_000e18;

// The tests' `domain.deposit` and `domain.witness_fee` (R4.15), in USDC's smallest unit. The papers leave both OPEN
// (owner), so these are test fixtures, not protocol values: any deposit that covers five fees tests the rule.
uint256 constant DOMAIN_DEPOSIT = 100e6;
uint256 constant WITNESS_FEE = 1e6;

// The tests' `domain.minority_loss` (spec §87), in basis points of an answer deposit. OPEN (owner): a test fixture.
uint256 constant MINORITY_LOSS = 2_500;

/// The route stakes for the next contract `deployer` (the calling contract, `address(this)`) creates after them: deploy
/// Settlement straight after, as the node's `chain::deploy_as` does, and its constructor finds itself named.
function stakesFor(address deployer, uint64 epochLength) returns (RouteStakes) {
    return stakesWith(deployer, epochLength, new SP1MockVerifier(), LEAK_PROGRAM);
}

// The same, with the leak proof checked by `verifier` against `program`. Made before the address is reckoned, so the
// route stakes are still the deployer's next contract but one.
function stakesWith(address deployer, uint64 epochLength, ISP1Verifier verifier, bytes32 program) returns (RouteStakes) {
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 1);
    return new RouteStakes(LeanSettlement(next), epochLength, verifier, program, JUROR_STAKE);
}

/// The route stakes and the domain proofs for the next contract `deployer` creates after them, as the node's
/// `chain::deploy_as` makes them: the stakes, then the domains, then Settlement, which finds itself named by both.
function booksFor(address deployer, uint64 epochLength, bytes memory anchors, uint64 escrowWait)
    returns (RouteStakes, Domains)
{
    return booksWith(deployer, epochLength, new SP1MockVerifier(), LEAK_PROGRAM, anchors, escrowWait);
}

// The same, with the leak proof checked by `verifier` against `program`.
function booksWith(
    address deployer,
    uint64 epochLength,
    ISP1Verifier verifier,
    bytes32 program,
    bytes memory anchors,
    uint64 escrowWait
) returns (RouteStakes st, Domains dm) {
    address next = VM.computeCreateAddress(deployer, VM.getNonce(deployer) + 2);
    st = new RouteStakes(LeanSettlement(next), epochLength, verifier, program, JUROR_STAKE);
    dm = new Domains(LeanSettlement(next), anchors, escrowWait, epochLength, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
}

/// `xs` in strictly ascending order, duplicates dropped: the route list `RouteStakes.delegate` takes. A route with no
/// stake on it is harmless to list; every route with stake that counts must be listed.
function ascending(bytes32[] memory xs) pure returns (bytes32[] memory out) {
    out = new bytes32[](xs.length);
    uint256 n;
    for (uint256 i; i < xs.length; ++i) {
        bytes32 x = xs[i];
        uint256 j = n;
        bool dup;
        for (uint256 k; k < n; ++k) if (out[k] == x) dup = true;
        if (dup) continue;
        while (j != 0 && out[j - 1] > x) {
            out[j] = out[j - 1];
            --j;
        }
        out[j] = x;
        ++n;
    }
    assembly ("memory-safe") {
        mstore(out, n)
    }
}

/// Two routes, as `ascending` lists them.
function routes2(bytes32 a, bytes32 b) pure returns (bytes32[] memory xs) {
    xs = new bytes32[](2);
    (xs[0], xs[1]) = (a, b);
    return ascending(xs);
}
