// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UnbPool} from "../../../src/lean/Pool.sol";

/// @notice The devnet `UnbPool`, which now answers `IUnbPoolMean` itself (`usdcIn · meanPrice() / 2^64`, the reference
///         this file used to add), kept under this name for the suites that deploy it.
contract UnbPoolMean is UnbPool {
    constructor(IERC20 usdc_, IERC20 unb_) UnbPool(usdc_, unb_) {}

    /// @notice The reference this contract used to add, for a test to compare `meanQuoteUnbOut` with.
    function referenceMeanQuote(uint256 usdcIn) external view returns (uint256) {
        return usdcIn * meanPrice() >> 64;
    }
}
