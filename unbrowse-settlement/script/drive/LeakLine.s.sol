// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {USDC} from "../../src/lean/USDC.sol";

/// @notice A devnet drive's payer, for the leak path (R6.36): a fresh payer claims one passed line of `AMOUNT` on entry
///         `ENTRY`, as a client that still pays a body would. Before a leak proof the line is paid; after one, the
///         entry is taken down and the claim reverts (`RouteStakes.TakenDown`), so the payer is charged nothing.
///         Local Anvil only: it refuses any other chain.
///
///         SETTLEMENT=<addr> ENTRY=<bytes32> DEPLOYER_KEY=<the devnet's deployer> PAYER_KEY=<a test key> \
///         AGENT_KEY=<a test key> INDEX=<n> forge script script/drive/LeakLine.s.sol --rpc-url http://127.0.0.1:<port> --broadcast
contract LeakLine is Script {
    function run() external {
        require(block.chainid == 31337 || block.chainid == 1337, "a local devnet only");
        LeanSettlement s = LeanSettlement(vm.envAddress("SETTLEMENT"));
        bytes32 entry = vm.envBytes32("ENTRY");
        uint256 payerKey = vm.envUint("PAYER_KEY");
        uint256 agentKey = vm.envUint("AGENT_KEY");
        uint256 amount = vm.envOr("AMOUNT", uint256(0.01 ether));
        uint256 index = vm.envOr("INDEX", uint256(0));
        address payer = vm.addr(payerKey);
        address agent = vm.addr(agentKey);
        USDC usdc = USDC(address(s.usdc()));

        (uint256 balance,,) = s.account(payer);
        if (balance < amount) {
            vm.broadcast(vm.envUint("DEPLOYER_KEY"));
            usdc.faucet(payer, 10 ether);
            vm.startBroadcast(payerKey);
            usdc.approve(address(s), type(uint256).max);
            s.deposit(10 ether);
            s.authorizeAgent(agent, 10 ether, 0);
            vm.stopBroadcast();
        }

        LeanSettlement.Line[] memory lines = new LeanSettlement.Line[](1);
        lines[0] = LeanSettlement.Line(index, entry, amount, true, new address[](0), 0);
        uint64 e = s.epoch();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, 0, 0, s.lineLeaf(lines[0]));
        (uint8 v, bytes32 r, bytes32 sg) = vm.sign(agentKey, s.voucherDigest(vs[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = abi.encodePacked(r, sg, v);
        bytes32[][] memory proofs = new bytes32[][](1);
        proofs[0] = new bytes32[](0);
        (uint256 before,,) = s.account(payer);
        vm.broadcast(payerKey);
        s.claimBatch(vs, sigs, lines, proofs);
        (uint256 after_,,) = s.account(payer);
        console.log("line paid; payer charged (wei):", before - after_);
    }
}
