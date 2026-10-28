// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";

/// @title Unbrowse Test USDC
/// @notice The devnet stand-in for USDC's ERC-20 interface on Arc: 6 decimals, with a faucet. On Arc the
///         Settlement contract takes the real one at `0x3600…0000`. Never deploy this anywhere that matters.
contract TestUSDC is ERC20, Ownable {
    constructor() ERC20("Unbrowse Test USDC", "USDC") Ownable(msg.sender) {}

    function decimals() public pure override returns (uint8) {
        return 6;
    }

    function faucet(address to, uint256 amount) external onlyOwner {
        _mint(to, amount);
    }
}
