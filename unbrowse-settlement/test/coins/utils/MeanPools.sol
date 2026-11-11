// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {V4UnbPool, V4PoolKey, IV4PoolManager} from "../../../src/lean/V4UnbPool.sol";
import {FixedPoint96} from "../../../src/lean/v4/FixedPoint96.sol";
import {FullMath} from "../../../src/lean/v4/FullMath.sol";
import {IUnbPoolMean} from "../../../src/coins/IUnbPoolMean.sol";

/// @notice `V4UnbPool` with `IUnbPoolMean`, as the coin bounties need it (audit round 2 M-1): what the adapter in
///         `src/lean` should add, until it does. Its mean is UNB per USDC as a 96-bit fraction.
contract V4UnbPoolMean is V4UnbPool, IUnbPoolMean {
    constructor(IV4PoolManager manager_, V4PoolKey memory key, address usdc_, uint256 inFeeBps_, uint24 lpFee_)
        V4UnbPool(manager_, key, usdc_, inFeeBps_, lpFee_)
    {}

    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return FullMath.mulDiv(usdcIn, meanPrice(), FixedPoint96.Q96);
    }
}
