// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @notice The part of Uniswap's Permit2 these contracts call (`ISignatureTransfer`): a transfer its owner signed for,
///         bound to a witness of what it pays for. Arc runs the canonical Permit2 (`arc.permit2`).
interface ISignatureTransfer {
    struct TokenPermissions {
        address token;
        uint256 amount;
    }

    struct PermitTransferFrom {
        TokenPermissions permitted;
        uint256 nonce;
        uint256 deadline;
    }

    struct SignatureTransferDetails {
        address to;
        uint256 requestedAmount;
    }

    function permitWitnessTransferFrom(
        PermitTransferFrom calldata permit,
        SignatureTransferDetails calldata transferDetails,
        address owner,
        bytes32 witness,
        string calldata witnessTypeString,
        bytes calldata signature
    ) external;
}

/// @title Pulls a payment through Permit2 under its payer's signature (`arc.permit2`)
/// @notice A payer approves Permit2 once for a token and then signs each payment, never approving these contracts.
///         Each payment is Permit2's `permitWitnessTransferFrom`: the payer signs the token and the exact amount, this
///         contract as the spender (Permit2 takes it as its caller, so no other contract can spend the signature), a
///         nonce, a deadline, and a witness naming what the payment is for, which the contract computes from its own
///         call. A signature for another witness, token, amount, spender, owner, chain or Permit2 doesn't verify.
///         Permit2 checks the signature itself (an EOA's, or ERC-1271's for a wallet with code), refuses a deadline
///         passed (a zero one with it), and spends the nonce only as the transfer happens: a call that reverts later
///         leaves it unspent. The tokens always come to this contract, and the payment is always for the signer.
library Permit2Pull {
    /// @notice The chain has no Permit2 known to the deployment: only the plain entry points take payments.
    error NoPermit2();
    /// @notice A payment by signature with no signature.
    error NoSignature();

    /// @dev Pulls exactly `amount` of `token` from `owner` to this contract through `permit2`, under `owner`'s signature
    ///      `sig` over them, `nonce`, `deadline` and `witness` of type `witnessType` (Permit2's form: the witness's type
    ///      name and " witness)", then the type strings it uses in order, ending with `TokenPermissions`).
    function pull(
        address permit2,
        address token,
        uint256 amount,
        address owner,
        uint256 nonce,
        uint256 deadline,
        bytes32 witness,
        string memory witnessType,
        bytes calldata sig
    ) internal {
        if (permit2 == address(0)) revert NoPermit2();
        if (sig.length == 0) revert NoSignature();
        ISignatureTransfer(permit2)
            .permitWitnessTransferFrom(
                ISignatureTransfer.PermitTransferFrom(ISignatureTransfer.TokenPermissions(token, amount), nonce, deadline),
                ISignatureTransfer.SignatureTransferDetails(address(this), amount),
                owner,
                witness,
                witnessType,
                sig
            );
    }
}
