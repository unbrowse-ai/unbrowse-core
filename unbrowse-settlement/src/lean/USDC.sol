// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";

/// @title Devnet USDC
/// @notice The devnet stand-in for USDC, the fee currency (spec §41). Eighteen decimals on the devnet (so the node scales both tokens the same), with a
///         faucet so a local chain can fund payers. Never deploy it anywhere that matters.
contract USDC is ERC20, Ownable {
    constructor() ERC20("Devnet USDC", "USDC") Ownable(msg.sender) {}

    function faucet(address to, uint256 amount) external onlyOwner {
        _mint(to, amount);
    }
}
