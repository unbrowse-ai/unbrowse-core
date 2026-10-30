// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";

/// @title Devnet USDC
/// @notice The devnet stand-in for USDC, the fee currency (spec §41), with a faucet so a local chain can fund payers.
///         Its decimals are set when it is deployed: Arc's own USDC counts in 6 as an ERC-20, so a stand-in for it
///         counts in 6, and the devnet's counts in 18. Never deploy it anywhere that matters.
contract USDC is ERC20, Ownable {
    uint8 private immutable _decimals;

    constructor(uint8 decimals_) ERC20("Devnet USDC", "USDC") Ownable(msg.sender) {
        _decimals = decimals_;
    }

    function decimals() public view override returns (uint8) {
        return _decimals;
    }

    function faucet(address to, uint256 amount) external onlyOwner {
        _mint(to, amount);
    }
}
