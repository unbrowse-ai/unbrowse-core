// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {UNB} from "../src/lean/UNB.sol";
import {USDC} from "../src/lean/USDC.sol";
import {UnbPool} from "../src/lean/Pool.sol";
import {LeanSettlement} from "../src/lean/LeanSettlement.sol";
import {UnbrowseAccount} from "../src/lean/UnbrowseAccount.sol";

/// @notice Deploys the test USDC and UNB, a stand-in UNB/USDC pool seeded from the deployer's faucets, and the lean
///         Settlement (spec §27), and the EIP-7702 delegate nodes' keys point at for sponsored writes, to a devnet, such as the node app's local Anvil. The deployer owns the faucets, is
///         the domain admin and the platform-share recipient, and so the one who may later name the real pool.
///
///   forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast \
///     --private-key <anvil key>
contract DeployLean is Script {
    uint64 constant EPOCH_LENGTH = 86400; // 24 hours (§26.1)
    // The entry bond (protocol/params.toml [bond], [claims]): floor 50,000 UNB, opening price 250,000 UNB per wallet,
    // and 30-epoch unbonding (it must outlast the 14-epoch vesting so a late fraud still finds the bond).
    uint256 constant BOND_FLOOR = 50_000e18;
    uint256 constant BOND_OPEN = 250_000e18;
    uint64 constant UNBOND_EPOCHS = 30;
    // The devnet's test USDC counts in 18 decimals, as the node's devnet does; Arc's own counts in 6.
    uint8 constant USDC_DECIMALS = 18;
    // The stand-in pool opens at one USDC a UNB, deep enough that a day's claims barely move it.
    uint256 constant SEED = 1_000_000e18;

    function run()
        external
        returns (USDC usdc, UNB unb, UnbPool pool, LeanSettlement settlement, UnbrowseAccount delegate)
    {
        vm.startBroadcast();
        usdc = new USDC(USDC_DECIMALS);
        unb = new UNB();
        pool = new UnbPool(usdc, unb);
        usdc.faucet(msg.sender, SEED);
        unb.faucet(msg.sender, SEED);
        usdc.approve(address(pool), SEED);
        unb.approve(address(pool), SEED);
        pool.addLiquidity(SEED, SEED, 0, msg.sender);
        settlement = new LeanSettlement(usdc, unb, EPOCH_LENGTH, BOND_FLOOR, BOND_OPEN, UNBOND_EPOCHS, msg.sender, pool);
        delegate = new UnbrowseAccount();
        vm.stopBroadcast();
        console.log("USDC:", address(usdc));
        console.log("UNB:", address(unb));
        console.log("Pool:", address(pool));
        console.log("LeanSettlement:", address(settlement));
        console.log("UnbrowseAccount:", address(delegate));
    }
}
