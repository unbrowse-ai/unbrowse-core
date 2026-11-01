// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @dev What the fraud court calls of an SP1 proof verifier (`fraud.proof_system`, R6.15 (b)): SP1's own interface, which
///      reverts unless `proofBytes` proves that the program whose key is `programVKey` ran and committed `publicValues`.
import {ISP1Verifier} from "./sp1/ISP1Verifier.sol";

/// @title A verifier that accepts only empty proofs, for tests and devnet drives that don't make a real proof
/// @notice The shape of SP1's own mock verifier. A deployment that names it proves nothing: the node deploys it only on
///         a devnet asked for one, and a live network names SP1's Groth16 verifier.
contract SP1MockVerifier is ISP1Verifier {
    error NotAMockProof();

    function verifyProof(bytes32, bytes calldata, bytes calldata proofBytes) external pure {
        if (proofBytes.length != 0) revert NotAMockProof();
    }
}
