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
import {RoutePositions} from "../src/lean/RoutePositions.sol";
import {ISP1Verifier, SP1MockVerifier} from "../src/lean/ISP1Verifier.sol";
import {IIdentityRegistry} from "../src/lean/Listings.sol";

/// @notice Deploys the test USDC and UNB, a stand-in UNB/USDC pool seeded from the deployer's faucets, the route
///         stakes' books naming the Settlement deployed straight after them, the lean Settlement (spec §27) on that pool, with its DNSSEC verifier on the IANA root anchors, to a devnet, such as the node app's local Anvil. The
///         deployer owns the test tokens' faucets and receives the platform share; Settlement gives it no other power.
///
///   The bounties (spec §80, §84) are deployed just before Settlement, which names them, on the adopted parameters
///   (builder share 50%, respond window 30 epochs; constants in `Bounties`): they ship in every deployment (owner,
///   4 November 2026, R8.11).
///
///   The route positions (docs/STAKE-ROUTES.md rule 10) are deployed after Settlement, naming it: Settlement knows
///   nothing of them, since a position's wallet is a staker like any other.
///
///   IDENTITY_REGISTRY names the chain's ERC-8004 IdentityRegistry, whose owners sign listings (R2.15); unset, a listing
///   names its contributor by wallet, as on a devnet with no registry.
///
///   forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast \
///     --private-key <anvil key>
contract DeployLean is Script {
    uint64 constant EPOCH_LENGTH = 86400; // 24 hours (§26.1)
    // The bond is stake on routes only, from zero, with no price (spec §85). Stake taken off a route cools 30 epochs
    // (`claims.unbond`), which must outlast the 14-epoch vesting so a late fraud still finds it.
    uint64 constant UNBOND_EPOCHS = 30;
    // The devnet's test USDC counts in 18 decimals, as the node's devnet does; Arc's own counts in 6.
    uint8 constant USDC_DECIMALS = 18;
    // The stand-in pool opens at one USDC a UNB, deep enough that a day's claims barely move it.
    uint256 constant SEED = 1_000_000e18;
    // A proven domain's escrow is released 14 epochs after its proof (`escrow.wait`, OPEN in the spec).
    uint64 constant ESCROW_WAIT = 14;
    // The IANA root anchors, KSK-2017 (20326) and KSK-2024 (38696), as `chain::ROOT_ANCHORS` has them.
    bytes constant ROOT_ANCHORS = hex"00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d"
        hex"00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16";

    function run()
        external
        returns (USDC usdc, UNB unb, UnbPool pool, LeanSettlement settlement, RoutePositions positions)
    {
        vm.startBroadcast();
        (usdc, unb, pool, settlement, positions) = deploy(msg.sender);
        vm.stopBroadcast();
        console.log("USDC:", address(usdc));
        console.log("UNB:", address(unb));
        console.log("Pool:", address(pool));
        console.log("FixedDNSSEC:", settlement.dnssec());
        console.log("LeanSettlement:", address(settlement));
        console.log("Listings:", address(settlement.listings()));
        console.log("RouteStakes:", address(settlement.stakes()));
        console.log("Domains:", address(settlement.domains()));
        console.log("Bounties:", settlement.bounties());
        console.log("RoutePositions:", address(positions));
    }

    /// Deploys every contract as `deployer`, the account whose next contracts they are: the broadcaster in `run`, or a
    /// test's own contract, which calls this without a broadcast.
    function deploy(address deployer)
        internal
        returns (USDC usdc, UNB unb, UnbPool pool, LeanSettlement settlement, RoutePositions positions)
    {
        usdc = new USDC(USDC_DECIMALS);
        unb = new UNB();
        pool = new UnbPool(usdc, unb);
        usdc.faucet(deployer, SEED);
        unb.faucet(deployer, SEED);
        usdc.approve(address(pool), SEED);
        unb.approve(address(pool), SEED);
        pool.addLiquidity(SEED, SEED, 0, deployer);
        (address verifier, bytes32 program) = leakVerifier();
        // The books, the domain proofs and the bounties name the contract the deployer makes after them, which Settlement
        // must be (its constructor checks each).
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(deployer, vm.getNonce(deployer) + 3));
        // The open values (R10.11) have no default: the deployer names each, and the constructors refuse zero.
        // `fraud.juror_stake` (R6.34): JUROR_STAKE, in UNB's smallest unit.
        RouteStakes stakes = new RouteStakes(next, EPOCH_LENGTH, ISP1Verifier(verifier), program, vm.envUint("JUROR_STAKE"));
        // `domain.deposit` and `domain.witness_fee` (R4.15, spec §85 item 6): DOMAIN_DEPOSIT and DOMAIN_WITNESS_FEE, in
        // USDC's smallest unit; `domain.minority_loss` (spec §87): DOMAIN_MINORITY_LOSS_BPS, in basis points.
        Domains domains = new Domains(
            next,
            ROOT_ANCHORS,
            ESCROW_WAIT,
            EPOCH_LENGTH,
            vm.envUint("DOMAIN_DEPOSIT"),
            vm.envUint("DOMAIN_WITNESS_FEE"),
            vm.envUint("DOMAIN_MINORITY_LOSS_BPS")
        );
        address bounties = address(new Bounties(next, unb));
        settlement = new LeanSettlement(
            usdc, unb, EPOCH_LENGTH, UNBOND_EPOCHS, deployer, pool,
            IIdentityRegistry(vm.envOr("IDENTITY_REGISTRY", address(0))), stakes, domains, bounties
        );
        positions = new RoutePositions(settlement);
    }

    /// The leak proof's verifier (`fraud.proof_system`) and the pinned leak program's key: SP1's Groth16 verifier and
    /// `unbrowse-leak-prover vkey`. A local devnet named neither gets SP1's mock shape, which takes only empty proofs;
    /// any other chain must name both, and never the mock, since with it anyone could forfeit any bond (audit H2, #178).
    function leakVerifier() internal returns (address verifier, bytes32 program) {
        verifier = vm.envOr("LEAK_VERIFIER", address(0));
        program = vm.envOr("LEAK_PROGRAM", bytes32(0));
        if (verifier == address(0)) {
            require(block.chainid == 31337, "name LEAK_VERIFIER and LEAK_PROGRAM");
            verifier = address(new SP1MockVerifier());
        } else if (block.chainid != 31337) {
            require(verifier.code.length != 0, "LEAK_VERIFIER has no code");
            require(verifier.codehash != keccak256(type(SP1MockVerifier).runtimeCode), "LEAK_VERIFIER is the mock");
            require(program != bytes32(0), "name LEAK_PROGRAM");
        }
    }
}
