// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {UNB} from "../src/lean/UNB.sol";
import {LeanSettlement} from "../src/lean/LeanSettlement.sol";

/// @notice Deploys the test UNB and the lean Settlement (spec §27) to a devnet, such as the
///         node app's local Anvil. The deployer owns the faucet, is the domain admin and the platform-share recipient.
///
///   forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast \
///     --private-key <anvil key>
contract DeployLean is Script {
    uint64 constant EPOCH_LENGTH = 86400; // 24 hours (§26.1)
    uint256 constant P_LIST = 1000e18;
    uint256 constant P_HOLD = 100e18;
    uint64 constant UNBOND_EPOCHS = 2;

    function run() external returns (UNB unb, LeanSettlement settlement) {
        vm.startBroadcast();
        unb = new UNB();
        settlement = new LeanSettlement(unb, EPOCH_LENGTH, P_LIST, P_HOLD, UNBOND_EPOCHS, msg.sender);
        vm.stopBroadcast();
        console.log("UNB:", address(unb));
        console.log("LeanSettlement:", address(settlement));
    }
}
