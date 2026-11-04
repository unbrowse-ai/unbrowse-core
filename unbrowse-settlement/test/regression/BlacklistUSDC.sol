// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {USDC} from "../../src/lean/USDC.sol";

/// A test USDC that refuses transfers to one address, as Circle's USDC does for a blacklisted account. Its code is
/// etched over the harness's USDC, so balances, owner and approvals carry over; `blocked` sits in a fresh slot.
contract BlacklistUSDC is USDC {
    address public blocked;

    constructor(uint8 decimals_) USDC(decimals_) {}

    function setBlocked(address who) external {
        blocked = who;
    }

    function _update(address from, address to, uint256 value) internal override {
        require(to == address(0) || to != blocked, "blacklisted");
        super._update(from, to, value);
    }
}
