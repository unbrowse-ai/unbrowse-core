// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title A price as it stood before the last two blocks that moved it (audit round 2 H-2)
/// @notice What a coin's price was at the end of the block two before this one: no trade in this block or the last can
///         have set it. Kept by marking, at the first move of each block, the price that held until then; two marks
///         are enough, since only this block and the last can have moved it since.
library CoinMarks {
    /// @dev `last` is the price that held when block `lastAt` first moved it; `prior` the same for the block before.
    struct Marks {
        uint64 lastAt;
        uint192 last;
        uint64 priorAt;
        uint192 prior;
    }

    /// @dev Called before a move: the first in a block marks the price that held until then.
    function note(Marks storage m, uint256 price) internal {
        if (m.lastAt == block.number) return;
        (m.priorAt, m.prior) = (m.lastAt, m.last);
        (m.lastAt, m.last) = (uint64(block.number), price > type(uint192).max ? type(uint192).max : uint192(price));
    }

    /// @dev The price at the end of the block two before this one, given the price `current` now.
    function settled(Marks storage m, uint256 current) internal view returns (uint256) {
        uint256 n = block.number;
        uint256 lastAt = m.lastAt;
        if (lastAt + 2 <= n) return current; // nothing moved it in this block or the last
        // It moved in this block or the last: the price before the first of those two blocks that moved it.
        if (lastAt == n && uint256(m.priorAt) + 1 == n) return m.prior;
        return m.last;
    }
}
