// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title UnbrowseAccount, the EIP-7702 delegate of a node's own key
/// @notice A node's key (an EOA) points its code here with an EIP-7702 authorization, and keeps its address: its
///         ERC-8004 identity, its Settlement roles and its receipts are all unchanged. Anyone may then submit a batch
///         of calls the key signed (`execute` with a signature), so a sponsor can pay the gas of the node's own
///         writes; each call runs with the key's address as `msg.sender`. The key itself may also run a batch with no
///         signature, by calling its own address.
/// @dev Stateless except for the signature nonce, kept in ERC-7201 namespaced storage so it can never collide with
///      anything else the account's storage holds (another delegate before this one, or after). There is no owner,
///      no module and no upgrade: whatever the account does, its own key signed.
contract UnbrowseAccount {
    struct Call {
        address to;
        uint256 value;
        bytes data;
    }

    /// @custom:storage-location erc7201:unbrowse.account.v1
    struct AccountStorage {
        uint256 nonce;
    }

    /// @dev keccak256(abi.encode(uint256(keccak256("unbrowse.account.v1")) - 1)) & ~bytes32(uint256(0xff))
    bytes32 private constant STORAGE = 0x90dede6095ba29800cf6055730de9d0882e59dfc3b2050f9bf13607e2e46fa00;

    bytes32 private constant DOMAIN_TYPEHASH =
        keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)");
    bytes32 private constant CALL_TYPEHASH = keccak256("Call(address to,uint256 value,bytes data)");
    bytes32 private constant EXECUTE_TYPEHASH =
        keccak256("Execute(Call[] calls,uint256 nonce,uint256 deadline)Call(address to,uint256 value,bytes data)");
    bytes32 private constant NAME_HASH = keccak256("UnbrowseAccount");
    bytes32 private constant VERSION_HASH = keccak256("1");
    /// @dev secp256k1n / 2: a signature with a higher `s` is the other half of a malleable pair, and is refused.
    uint256 private constant HALF_N = 0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF5D576E7357A4501DDFE92F46681B20A0;

    event Executed(uint256 indexed nonce, uint256 calls);

    error Expired();
    error BadSignature();
    error OnlySelf();

    /// @notice Runs `calls` in order, as signed by the account's own key over this chain, this account, the current
    ///         nonce and `deadline`. Anyone may submit it; the first call that reverts reverts the whole batch with its
    ///         own reason.
    function execute(Call[] calldata calls, uint256 deadline, bytes calldata signature) external payable {
        if (block.timestamp > deadline) revert Expired();
        AccountStorage storage s = _storage();
        uint256 n = s.nonce;
        bytes32 digest = keccak256(abi.encodePacked("\x19\x01", _domainSeparator(), _hashExecute(calls, n, deadline)));
        if (_recover(digest, signature) != address(this)) revert BadSignature();
        s.nonce = n + 1;
        emit Executed(n, calls.length);
        _run(calls);
    }

    /// @notice Runs `calls` in order, sent by the account's own key to itself: no signature is needed, since only
    ///         that key can make `msg.sender` this account.
    function execute(Call[] calldata calls) external payable {
        if (msg.sender != address(this)) revert OnlySelf();
        _run(calls);
    }

    /// @notice The nonce the next signed batch must carry.
    function nonce() external view returns (uint256) {
        return _storage().nonce;
    }

    /// @notice ERC-1271: whether the account's own key signed `hash`.
    function isValidSignature(bytes32 hash, bytes calldata signature) external view returns (bytes4) {
        return _recover(hash, signature) == address(this) ? this.isValidSignature.selector : bytes4(0xffffffff);
    }

    // ─────────────────────────────────────────────── receivers: an account with code must say it takes tokens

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

    /// @notice ERC-165: ERC-165 itself, ERC-721 and ERC-1155 receiving, and ERC-1271.
    function supportsInterface(bytes4 id) external pure returns (bool) {
        return id == 0x01ffc9a7 || id == 0x150b7a02 || id == 0x4e2312e0 || id == 0x1626ba7e;
    }

    // ─────────────────────────────────────────────── internals

    function _run(Call[] calldata calls) private {
        for (uint256 i; i < calls.length; ++i) {
            (bool ok, bytes memory ret) = calls[i].to.call{value: calls[i].value}(calls[i].data);
            if (!ok) {
                assembly ("memory-safe") {
                    revert(add(ret, 0x20), mload(ret))
                }
            }
        }
    }

    function _domainSeparator() private view returns (bytes32) {
        return keccak256(abi.encode(DOMAIN_TYPEHASH, NAME_HASH, VERSION_HASH, block.chainid, address(this)));
    }

    function _hashExecute(Call[] calldata calls, uint256 n, uint256 deadline) private pure returns (bytes32) {
        bytes32[] memory each = new bytes32[](calls.length);
        for (uint256 i; i < calls.length; ++i) {
            each[i] = keccak256(abi.encode(CALL_TYPEHASH, calls[i].to, calls[i].value, keccak256(calls[i].data)));
        }
        return keccak256(abi.encode(EXECUTE_TYPEHASH, keccak256(abi.encodePacked(each)), n, deadline));
    }

    /// @dev The signer of a 65-byte (r, s, v) signature over `digest`, or zero for one that is malformed, high-s, or
    ///      recovers to nobody.
    function _recover(bytes32 digest, bytes calldata sig) private pure returns (address) {
        if (sig.length != 65) return address(0);
        bytes32 r = bytes32(sig[0:32]);
        bytes32 s = bytes32(sig[32:64]);
        uint8 v = uint8(sig[64]);
        if (v < 27) v += 27;
        if (uint256(s) > HALF_N || (v != 27 && v != 28)) return address(0);
        return ecrecover(digest, v, r, s);
    }

    function _storage() private pure returns (AccountStorage storage s) {
        assembly ("memory-safe") {
            s.slot := STORAGE
        }
    }
}
