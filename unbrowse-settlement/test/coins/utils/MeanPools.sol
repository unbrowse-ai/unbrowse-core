// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UnbPool} from "../../../src/lean/Pool.sol";
import {IUnbPoolMean} from "../../../src/coins/IUnbPoolMean.sol";

/// @notice The devnet `UnbPool` with `IUnbPoolMean`, as the coin bounties need it (audit round 2 M-1): what the pools in
///         `src/lean` should add, until they do. `UnbPool.meanPrice` is UNB per USDC as a 64-bit fraction.
contract UnbPoolMean is UnbPool, IUnbPoolMean {
    constructor(IERC20 usdc_, IERC20 unb_) UnbPool(usdc_, unb_) {}

    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return usdcIn * meanPrice() >> 64;
    }
}
