// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {UNB} from "../src/lean/UNB.sol";
import {USDC} from "../src/lean/USDC.sol";
import {UnbPool} from "../src/lean/Pool.sol";
import {LeanSettlement} from "../src/lean/LeanSettlement.sol";
import {Domains} from "../src/lean/Domains.sol";
import {RouteStakes} from "../src/lean/RouteStakes.sol";
import {Bounties} from "../src/lean/Bounties.sol";
import {ISP1Verifier, SP1MockVerifier} from "../src/lean/ISP1Verifier.sol";
import {IIdentityRegistry} from "../src/lean/Listings.sol";

/// @notice Deploys the test USDC and UNB, a stand-in UNB/USDC pool seeded from the deployer's faucets, the route
///         stakes' books naming the Settlement deployed straight after them, the lean Settlement (spec §27) on that pool, with its DNSSEC verifier on the IANA root anchors, to a devnet, such as the node app's local Anvil. The
///         deployer owns the test tokens' faucets and receives the platform share; Settlement gives it no other power.
///
///   DIBS_BOUNTIES=true also deploys the dibs bounties (spec §80) just before Settlement, which names them: builder share
///   50% (`bounty.builder_share`, OPEN) and the respond window off (R8.28, proposed). Unset, there are none: whether
///   bounties ship in the first deployment is OPEN (R8.11).
///
///   IDENTITY_REGISTRY names the chain's ERC-8004 IdentityRegistry, whose owners sign listings (R2.15); unset, a listing
///   names its contributor by wallet, as on a devnet with no registry.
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
    // A proven domain's escrow is released 14 epochs after its proof (`escrow.wait`, OPEN in the spec).
    uint64 constant ESCROW_WAIT = 14;
    // The builder's part of a released dibs stake (`bounty.builder_share`, OPEN; 0.5 proposed).
    uint256 constant BUILDER_SHARE_BPS = 5_000;
    // The IANA root anchors, KSK-2017 (20326) and KSK-2024 (38696), as `chain::ROOT_ANCHORS` has them.
    bytes constant ROOT_ANCHORS = hex"00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d"
        hex"00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16";

    function run()
        external
        returns (USDC usdc, UNB unb, UnbPool pool, LeanSettlement settlement)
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
        // The leak proof's verifier (`fraud.proof_system`) and the pinned leak program's key: SP1's Groth16 verifier and
        // `unbrowse-leak-prover vkey`. A local devnet named neither gets SP1's mock shape, which takes only empty proofs;
        // any other chain must name both.
        address verifier = vm.envOr("LEAK_VERIFIER", address(0));
        bytes32 program = vm.envOr("LEAK_PROGRAM", bytes32(0));
        if (verifier == address(0)) {
            require(block.chainid == 31337, "name LEAK_VERIFIER and LEAK_PROGRAM");
            verifier = address(new SP1MockVerifier());
        }
        // The books, the domain proofs and any bounties name the contract the deployer makes after them, which Settlement
        // must be (its constructor checks each).
        bool dibs = vm.envOr("DIBS_BOUNTIES", false);
        LeanSettlement next =
            LeanSettlement(vm.computeCreateAddress(msg.sender, vm.getNonce(msg.sender) + (dibs ? 3 : 2)));
        RouteStakes stakes = new RouteStakes(next, EPOCH_LENGTH, ISP1Verifier(verifier), program);
        Domains domains = new Domains(next, ROOT_ANCHORS, ESCROW_WAIT, EPOCH_LENGTH);
        address bounties = dibs ? address(new Bounties(next, unb, BUILDER_SHARE_BPS, 0)) : address(0);
        settlement = new LeanSettlement(
            usdc, unb, EPOCH_LENGTH, BOND_FLOOR, BOND_OPEN, UNBOND_EPOCHS, msg.sender, pool,
            IIdentityRegistry(vm.envOr("IDENTITY_REGISTRY", address(0))), stakes, domains, bounties
        );
        vm.stopBroadcast();
        console.log("USDC:", address(usdc));
        console.log("UNB:", address(unb));
        console.log("Pool:", address(pool));
        console.log("FixedDNSSEC:", settlement.dnssec());
        console.log("LeanSettlement:", address(settlement));
        console.log("Listings:", address(settlement.listings()));
        console.log("RouteStakes:", address(settlement.stakes()));
        console.log("Domains:", address(settlement.domains()));
        if (bounties != address(0)) console.log("Bounties:", bounties);
    }
}
