// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";

/// @notice Stand-in for the launchpad token: the whole supply minted once, never again.
contract TestUNB is ERC20 {
    constructor(uint256 supply) ERC20("Unbrowse Test", "tUNB") {
        _mint(msg.sender, supply);
    }
}
