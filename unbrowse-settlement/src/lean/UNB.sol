// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ERC20Burnable} from "@openzeppelin/contracts/token/ERC20/extensions/ERC20Burnable.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";

/// @title Unbrowse Test UNB
/// @notice The devnet stand-in for UNB. The real token is a fixed supply minted once (spec
///         §27.6); this one has a faucet so a local chain can fund payers, contributors and
///         holders without a launch. Holders can burn their own, as Settlement does with the UNB the burn share
///         buys. Never deploy it anywhere that matters.
contract UNB is ERC20, ERC20Burnable, Ownable {
    constructor() ERC20("Unbrowse Test UNB", "UNB") Ownable(msg.sender) {}

    /// @notice Mints test funds. Owner only, so a devnet's balances stay whatever its
    ///         operator chose.
    function faucet(address to, uint256 amount) external onlyOwner {
        _mint(to, amount);
    }
}
