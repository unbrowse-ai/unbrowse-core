// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @notice Builds the positional trees listing roots are (`Listings.rootOf`): each pair hashed left then right, and a
///         level's odd last node paired with zero. A leaf's proof lists its siblings from the leaf up.
library PosMerkle {
    function root(bytes32[] memory leaves) internal pure returns (bytes32) {
        bytes32[] memory level = leaves;
        while (level.length > 1) level = _up(level);
        return level[0];
    }

    function proof(bytes32[] memory leaves, uint256 index) internal pure returns (bytes32[] memory out) {
        bytes32[] memory buf = new bytes32[](64);
        uint256 n;
        bytes32[] memory level = leaves;
        while (level.length > 1) {
            uint256 sibling = index ^ 1;
            buf[n++] = sibling < level.length ? level[sibling] : bytes32(0);
            level = _up(level);
            index /= 2;
        }
        out = new bytes32[](n);
        for (uint256 i; i < n; ++i) {
            out[i] = buf[i];
        }
    }

    function _up(bytes32[] memory level) private pure returns (bytes32[] memory next) {
        next = new bytes32[]((level.length + 1) / 2);
        for (uint256 i; i < next.length; ++i) {
            uint256 l = 2 * i;
            bytes32 r = l + 1 < level.length ? level[l + 1] : bytes32(0);
            next[i] = keccak256(abi.encodePacked(level[l], r));
        }
    }
}
