// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";

/// @title Devnet USDC
/// @notice The devnet stand-in for USDC, the fee currency (spec §41), with a faucet so a local chain can fund payers.
///         Its decimals are set when it is deployed: Arc's own USDC counts in 6 as an ERC-20, so a stand-in for it
///         counts in 6, and the devnet's counts in 18. Never deploy it anywhere that matters.
/// @dev    It takes EIP-3009's `receiveWithAuthorization` as Arc's USDC (Circle's FiatTokenV2_2) does, under the same
///         EIP-712 domain name and version ("USDC", "2"), so a deposit signed for a devnet is signed as one for Arc:
///         the payee pulls with the payer's signature and no approval comes first. A signature is checked as
///         FiatTokenV2_2 checks one in its `bytes` form: an account with code answers by ERC-1271, any other by
///         ECDSA.
contract USDC is ERC20, Ownable, EIP712 {
    /// @notice EIP-3009's, as FiatTokenV2 has it.
    bytes32 public constant RECEIVE_WITH_AUTHORIZATION_TYPEHASH = keccak256(
        "ReceiveWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)"
    );

    uint8 private immutable _decimals;
    mapping(address => mapping(bytes32 => bool)) private _used;

    event AuthorizationUsed(address indexed authorizer, bytes32 indexed nonce);

    constructor(uint8 decimals_) ERC20("Devnet USDC", "USDC") Ownable(msg.sender) EIP712("USDC", "2") {
        _decimals = decimals_;
    }

    function decimals() public view override returns (uint8) {
        return _decimals;
    }

    function faucet(address to, uint256 amount) external onlyOwner {
        _mint(to, amount);
    }

    /// @notice The EIP-712 domain separator, as FiatTokenV2 names it.
    function DOMAIN_SEPARATOR() external view returns (bytes32) {
        return _domainSeparatorV4();
    }

    /// @notice Whether `authorizer` has used `nonce` already.
    function authorizationState(address authorizer, bytes32 nonce) external view returns (bool) {
        return _used[authorizer][nonce];
    }

    /// @notice Moves `value` from `from` to `to`, the caller, under `from`'s signature over exactly that.
    function receiveWithAuthorization(
        address from,
        address to,
        uint256 value,
        uint256 validAfter,
        uint256 validBefore,
        bytes32 nonce,
        bytes calldata signature
    ) external {
        require(to == msg.sender, "FiatTokenV2: caller must be the payee");
        require(block.timestamp > validAfter, "FiatTokenV2: authorization is not yet valid");
        require(block.timestamp < validBefore, "FiatTokenV2: authorization is expired");
        require(!_used[from][nonce], "FiatTokenV2: authorization is used or canceled");
        bytes32 digest = _hashTypedDataV4(
            keccak256(abi.encode(RECEIVE_WITH_AUTHORIZATION_TYPEHASH, from, to, value, validAfter, validBefore, nonce))
        );
        require(SignatureChecker.isValidSignatureNow(from, digest, signature), "FiatTokenV2: invalid signature");
        _used[from][nonce] = true;
        emit AuthorizationUsed(from, nonce);
        _transfer(from, to, value);
    }
}
