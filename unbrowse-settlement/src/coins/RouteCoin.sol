// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";

/// @title An entry's route coin (`coin.per-entry`, `build.oz-erc20`)
/// @notice OpenZeppelin's ERC-20, unchanged: no owner, no mint after the one at launch, no burn, no pause, no fee and
///         no transfer callback. `RouteCoins` deploys each coin as a clone of one implementation at
///         `CREATE2(RouteCoins, salt = entryId)`, with the entry id as the clone's only immutable argument, and mints the
///         whole fixed supply to itself, the curve, in the same transaction.
/// @dev A clone never runs the constructor, so the name and symbol are read from the entry id the clone carries
///      instead of from storage. The implementation's `FACTORY` is an immutable in its code, which every clone runs.
contract RouteCoin is ERC20 {
    /// @notice The only address that may mint, once per clone: the `RouteCoins` that deployed this implementation.
    address public immutable FACTORY;

    error NotFactory();
    error AlreadyMinted();

    constructor() ERC20("", "") {
        FACTORY = msg.sender;
    }

    /// @notice Mints `supply` to the factory, once. There is no burn, so a minted coin never returns to zero supply.
    function initialize(uint256 supply) external {
        if (msg.sender != FACTORY) revert NotFactory();
        if (totalSupply() != 0) revert AlreadyMinted();
        _mint(msg.sender, supply);
    }

    /// @notice The entry this coin is for: the salt it was deployed at.
    function entryId() public view returns (bytes32) {
        return abi.decode(Clones.fetchCloneArgs(address(this)), (bytes32));
    }

    function name() public view override returns (string memory) {
        return string.concat("Unbrowse route ", _tag());
    }

    function symbol() public view override returns (string memory) {
        return string.concat("UR", _tag());
    }

    /// @dev The entry id's first four bytes in upper-case hex: "1A2B3C4D".
    function _tag() private view returns (string memory) {
        bytes4 id = bytes4(entryId());
        bytes memory out = new bytes(8);
        for (uint256 i; i < 8; ++i) {
            uint8 nibble = (uint8(id[i / 2]) >> (i % 2 == 0 ? 4 : 0)) & 0x0f;
            out[i] = bytes1(nibble < 10 ? nibble + 48 : nibble + 55);
        }
        return string(out);
    }
}
