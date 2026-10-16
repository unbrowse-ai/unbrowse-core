// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {Settlement} from "../src/Settlement.sol";
import {TestUNB} from "../test/utils/TestUNB.sol";

/// @notice Deploys Settlement to Arc testnet. Without UNB_ADDRESS it first deploys a
///         fixed-supply test token (Phase 1 build step 1: "with a test token").
///
///   forge script script/Deploy.s.sol --rpc-url arc_testnet --broadcast
///
/// Env: PRIVATE_KEY (required); UNB_ADDRESS, ADMIN, POSTER, COUNCIL, ARBITER (default: the
/// deployer); EPOCH_LENGTH (default 1 day); CHALLENGE_WINDOW (default 1 day).
contract Deploy is Script {
    function run() external returns (Settlement settlement) {
        uint256 pk = vm.envUint("PRIVATE_KEY");
        address deployer = vm.addr(pk);
        uint64 epochLength = uint64(vm.envOr("EPOCH_LENGTH", uint256(1 days)));
        uint256 window = vm.envOr("CHALLENGE_WINDOW", uint256(1 days));

        vm.startBroadcast(pk);
        address token = vm.envOr("UNB_ADDRESS", address(0));
        if (token == address(0)) {
            token = address(new TestUNB(1_000_000_000 ether));
            console.log("Test UNB:", token);
        }
        settlement = new Settlement(
            IERC20(token),
            uint64(block.timestamp),
            epochLength,
            vm.envOr("ADMIN", deployer),
            vm.envOr("POSTER", deployer),
            vm.envOr("COUNCIL", deployer),
            vm.envOr("ARBITER", deployer),
            window
        );
        vm.stopBroadcast();
        console.log("Settlement:", address(settlement));
    }
}
