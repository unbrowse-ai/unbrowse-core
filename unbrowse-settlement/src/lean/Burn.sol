// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";

/// @dev A token that can burn its holder's own balance.
interface IBurnable {
    function burn(uint256 amount) external;
}

/// @title How UNB is destroyed (R4.6)
/// @notice Every contract here destroys UNB the same way: the token burns it when it can, and one without `burn` has it
///         sent to the burn address instead, out of circulation with no key. USDC is never destroyed this way: a burn
///         share in USDC buys UNB first (`LeanSettlement.burnBatch`).
library Burn {
    using SafeERC20 for IERC20;

    /// @notice Where burned value goes when the token can't destroy it.
    address internal constant ADDRESS = 0x000000000000000000000000000000000000dEaD;

    /// @dev Destroys `amount` of this contract's `token`.
    function burn(IERC20 token, uint256 amount) internal {
        if (amount == 0) return;
        try IBurnable(address(token)).burn(amount) {}
        catch {
            token.safeTransfer(ADDRESS, amount);
        }
    }
}
