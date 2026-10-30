// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";

/// @title The node's EIP-7702 delegate
/// @notice A node's own key (its EOA, `chain::owner_signer`) delegates to this code, so that someone else can pay the
///         gas for a batch of calls the key signed. The key keeps its address, so its ERC-8004 identity, its Settlement
///         roles and every receipt it signed stay what they were; only who pays for the transaction changes.
///
///         Anyone may submit `execute(calls, deadline, signature)`: the calls run as the account only when the account's
///         own key signed exactly them, at the account's current nonce, before the deadline. The account itself (a
///         transaction the key sends to its own address) may run calls with no signature. What may be paid for, and
///         how much, is the sponsor's business, off chain: this code checks only that the key asked for it.
/// @dev Delegated code runs in the account's own context, so `address(this)` is the EOA and storage is the EOA's. The
///      contract holds no state but the nonce, kept in an ERC-7201 namespaced slot so it can't collide with whatever an
///      earlier delegate left in the account's storage. The EIP-712 domain is computed on every call, never cached in an
///      immutable: an immutable would hold this contract's own address and chain, not the account's.
contract UnbrowseAccount {
    struct Call {
        address to;
        uint256 value;
        bytes data;
    }

    /// @custom:storage-location erc7201:unbrowse.account.v1
    struct Layout {
        uint256 nonce;
    }

    /// keccak256(abi.encode(uint256(keccak256("unbrowse.account.v1")) - 1)) & ~bytes32(uint256(0xff))
    bytes32 private constant LAYOUT = 0x90dede6095ba29800cf6055730de9d0882e59dfc3b2050f9bf13607e2e46fa00;

    bytes32 private constant DOMAIN_TYPEHASH =
        keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)");
    bytes32 private constant NAME_HASH = keccak256("UnbrowseAccount");
    bytes32 private constant VERSION_HASH = keccak256("1");
    bytes32 public constant CALL_TYPEHASH = keccak256("Call(address to,uint256 value,bytes data)");
    /// EIP-712 names a struct's referenced types after its own, sorted: here only `Call`.
    bytes32 public constant EXECUTE_TYPEHASH =
        keccak256("Execute(Call[] calls,uint256 nonce,uint256 deadline)Call(address to,uint256 value,bytes data)");

    /// @notice A signed batch ran at `nonce`: what a relayer's caller reads to know the batch it signed is the one mined.
    event Executed(uint256 indexed nonce);

    error Expired();
    error BadSignature();
    error NotSelf();

    function _layout() private pure returns (Layout storage l) {
        assembly ("memory-safe") {
            l.slot := LAYOUT
        }
    }

    // ─────────────────────────────────────────────────────────────── running calls

    /// @notice Runs `calls` in order as this account, once its own key has signed them (EIP-712 `Execute`, at the
    ///         current nonce) and while `deadline` (unix seconds) hasn't passed. Anyone may submit it. The nonce is
    ///         spent before the first call runs, so neither a replay nor a call reentering here can run them again.
    function execute(Call[] calldata calls, uint256 deadline, bytes calldata signature) external payable {
        if (block.timestamp > deadline) revert Expired();
        Layout storage l = _layout();
        uint256 n = l.nonce;
        // OpenZeppelin's recovery refuses a high `s` and a `v` other than 27 or 28, so a signature has one form only.
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecoverCalldata(executeDigest(calls, n, deadline), signature);
        if (err != ECDSA.RecoverError.NoError || signer != address(this)) revert BadSignature();
        l.nonce = n + 1;
        _run(calls);
        emit Executed(n);
    }

    /// @notice Runs `calls` in order, for the account itself only: a transaction its key sends to its own address.
    function execute(Call[] calldata calls) external payable {
        if (msg.sender != address(this)) revert NotSelf();
        _run(calls);
    }

    /// @notice The nonce the next signed `execute` must carry.
    function nonce() external view returns (uint256) {
        return _layout().nonce;
    }

    /// @notice The EIP-712 digest the account's key signs for `execute`, for off-chain code to check its hashing.
    function executeDigest(Call[] calldata calls, uint256 nonce_, uint256 deadline) public view returns (bytes32) {
        bytes32[] memory hashes = new bytes32[](calls.length);
        for (uint256 i; i < calls.length; ++i) {
            hashes[i] = keccak256(abi.encode(CALL_TYPEHASH, calls[i].to, calls[i].value, keccak256(calls[i].data)));
        }
        bytes32 structHash = keccak256(abi.encode(EXECUTE_TYPEHASH, keccak256(abi.encodePacked(hashes)), nonce_, deadline));
        return keccak256(abi.encodePacked(hex"1901", domainSeparator(), structHash));
    }

    /// @notice This account's EIP-712 domain: its own address on this chain, so a signature is good for one account on
    ///         one chain only.
    function domainSeparator() public view returns (bytes32) {
        return keccak256(abi.encode(DOMAIN_TYPEHASH, NAME_HASH, VERSION_HASH, block.chainid, address(this)));
    }

    /// @dev Each call in turn; the first that reverts reverts the whole batch with its own reason.
    function _run(Call[] calldata calls) private {
        for (uint256 i; i < calls.length; ++i) {
            (bool ok, bytes memory ret) = calls[i].to.call{value: calls[i].value}(calls[i].data);
            if (!ok) {
                assembly ("memory-safe") {
                    revert(add(ret, 32), mload(ret))
                }
            }
        }
    }

    // ─────────────────────────────────────────────────────────────── signatures (ERC-1271)

    /// @notice A signature is this account's when its own key made it, as for any EOA: contracts that check ERC-1271
    ///         once the account has code still accept what the key signs.
    function isValidSignature(bytes32 hash, bytes calldata signature) external view returns (bytes4) {
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecoverCalldata(hash, signature);
        return err == ECDSA.RecoverError.NoError && signer == address(this) ? this.isValidSignature.selector : bytes4(0xffffffff);
    }

    // ─────────────────────────────────────────────────────────────── receiving
    //
    // Once the account has code, a token sent with a "safe" transfer asks it whether it takes tokens, and a plain
    // transfer of the native coin runs its code. Without these an ERC-721 mint to it (the ERC-8004 identity's
    // `register` mints with `_safeMint`) would revert, and so would gas sent to it.

    receive() external payable {}

    function onERC721Received(address, address, uint256, bytes calldata) external pure returns (bytes4) {
        return this.onERC721Received.selector;
    }

    function onERC1155Received(address, address, uint256, uint256, bytes calldata) external pure returns (bytes4) {
        return this.onERC1155Received.selector;
    }

    function onERC1155BatchReceived(address, address, uint256[] calldata, uint256[] calldata, bytes calldata)
        external
        pure
        returns (bytes4)
    {
        return this.onERC1155BatchReceived.selector;
    }

    /// @notice ERC-165: the receivers above, and ERC-165 itself.
    function supportsInterface(bytes4 id) external pure returns (bool) {
        return id == 0x01ffc9a7 // ERC-165
            || id == 0x150b7a02 // ERC-721 receiver
            || id == 0x4e2312e0; // ERC-1155 receiver
    }
}
