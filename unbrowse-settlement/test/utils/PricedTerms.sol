// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Strings} from "@openzeppelin/contracts/utils/Strings.sol";
import {Listings} from "../../src/lean/Listings.sol";

/// @notice A listing's terms in full, as the node writes them (`listing.rs`, canonical JSON), listing `price`: the
///         price an entry credited to that listing takes (`LeanSettlement.priceAt`).
library PricedTerms {
    function at(uint256 price) internal pure returns (bytes memory) {
        return bytes(
            string.concat(
                '{"description":"a route","price":{"amount":"',
                Strings.toString(price),
                '","currency":"USDC","kind":"detail_fee"},"response":null}'
            )
        );
    }

    /// @notice `t` for each of `shown`, as `Listings.show` takes them.
    function each(Listings.Shown[] memory shown, bytes memory t) internal pure returns (bytes[] memory a) {
        a = new bytes[](shown.length);
        for (uint256 i; i < a.length; ++i) {
            a[i] = t;
        }
    }
}
