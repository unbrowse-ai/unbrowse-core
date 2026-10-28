// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC721} from "@openzeppelin/contracts/token/ERC721/ERC721.sol";

/// @title Unbrowse Test Identity Registry
/// @notice The devnet stand-in for ERC-8004's Identity Registry: as much of it as Settlement and the node use.
///         An identity is an ERC-721 token; its agent wallet starts as its owner, can be moved by the owner, and is
///         cleared when the token is transferred. On Arc the node uses Circle's deployed registry. Never deploy
///         this anywhere that matters.
contract TestIdentityRegistry is ERC721 {
    uint256 public nextId = 1;
    mapping(uint256 => string) public agentURI;
    mapping(uint256 => address) private _agentWallet;
    mapping(uint256 => mapping(string => bytes)) private _metadata;

    event Registered(uint256 indexed agentId, string agentURI, address indexed owner);
    event MetadataSet(uint256 indexed agentId, string indexed indexedMetadataKey, string metadataKey, bytes metadataValue);

    constructor() ERC721("Unbrowse Test Identity", "AGENT") {}

    function register(string calldata uri) external returns (uint256 agentId) {
        agentId = nextId++;
        _mint(msg.sender, agentId);
        agentURI[agentId] = uri;
        _agentWallet[agentId] = msg.sender;
        emit Registered(agentId, uri, msg.sender);
    }

    function setMetadata(uint256 agentId, string calldata key, bytes calldata value) external {
        require(ownerOf(agentId) == msg.sender, "not the owner");
        _metadata[agentId][key] = value;
        emit MetadataSet(agentId, key, key, value);
    }

    function getMetadata(uint256 agentId, string calldata key) external view returns (bytes memory) {
        return _metadata[agentId][key];
    }

    /// @dev ERC-8004 has the new wallet prove control with a signature; the devnet takes the owner's word.
    function setAgentWallet(uint256 agentId, address wallet) external {
        require(ownerOf(agentId) == msg.sender, "not the owner");
        _agentWallet[agentId] = wallet;
    }

    function getAgentWallet(uint256 agentId) external view returns (address) {
        return _agentWallet[agentId];
    }

    function _update(address to, uint256 tokenId, address auth) internal override returns (address from) {
        from = super._update(to, tokenId, auth);
        if (from != address(0)) delete _agentWallet[tokenId];
    }
}
