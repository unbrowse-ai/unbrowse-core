// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {console} from "forge-std/Script.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../src/lean/UNB.sol";
import {USDC} from "../src/lean/USDC.sol";
import {UnbPool} from "../src/lean/Pool.sol";
import {IUnbPool} from "../src/lean/IUnbPool.sol";
import {LeanSettlement} from "../src/lean/LeanSettlement.sol";
import {Domains} from "../src/lean/Domains.sol";
import {IIdentityRegistry} from "../src/lean/Listings.sol";
import {ICoinFetch, ICoinStakes, ICoinBounties} from "../src/coins/ICoins.sol";
import {DeployCoins} from "./DeployCoins.s.sol";

/// @notice The one deployment of the whole set, to a devnet such as the node app's local Anvil: the test USDC and UNB,
///         a stand-in UNB/USDC pool seeded from the deployer's faucets, v4-core's PoolManager (from `out/v4`; run
///         `FOUNDRY_PROFILE=v4 forge build` first), and then, from one key with nothing sent between them, in this order:
///
///           n      Domains          naming Settlement (n+6); makes the DNSSEC verifier
///           n+1    RouteCoins       naming CoinBounties (n+4), CoinGraduation (n+5) and Settlement (n+6)
///           n+2    CoinStakes       naming CoinFetch (n+3) and Settlement
///           n+3    CoinFetch        naming Settlement; checks CoinStakes names it
///           n+4    CoinBounties     naming Settlement; checks RouteCoins and CoinStakes name it
///           n+5    CoinGraduation   checks RouteCoins and CoinStakes name it; deploys its hook at a mined salt
///           n+6    LeanSettlement   checks Domains and the coin contracts name it; makes Listings and FailureCap
///
///         The key's nonce is checked before each, so a transaction sent in between fails the run instead of wiring the
///         set to an address nobody holds; after it, every link, the hook's permission bits, a sample coin's pool and the
///         absence of any owner, admin, pause or upgrade path are checked.
///
///   The open values (R10.11) have no default: DOMAIN_DEPOSIT and DOMAIN_WITNESS_FEE, in USDC's smallest unit, and
///   DOMAIN_MINORITY_LOSS_BPS (spec §87), in basis points. IDENTITY_REGISTRY names the chain's ERC-8004 IdentityRegistry,
///   whose owners sign listings (R2.15); unset, a listing names its contributor by wallet. COINS_FEE_RECIPIENT names who
///   the curves' 1% trade fee accrues to (brief Q3, open); unset, the deployer.
///
///   forge script script/DeployLean.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
contract DeployLean is DeployCoins {
    uint64 constant EPOCH_BLOCKS = 86400; // 24 hours (§26.1) of a devnet's blocks, one a second; a live chain's are its own
    // The devnet's test USDC counts in 18 decimals, as the node's devnet does; Arc's own counts in 6.
    uint8 constant USDC_DECIMALS = 18;
    // The stand-in pool opens at one USDC a UNB, deep enough that a day's claims barely move it.
    uint256 constant SEED = 1_000_000e18;
    // A proven domain's escrow is released 14 epochs after its proof (`escrow.wait`, OPEN in the spec).
    uint64 constant ESCROW_WAIT = 14;
    // The IANA root anchors, KSK-2017 (20326) and KSK-2024 (38696), as `chain::ROOT_ANCHORS` has them.
    bytes constant ROOT_ANCHORS = hex"00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d"
        hex"00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16";

    /// @notice Everything the run deployed.
    struct Lean {
        USDC usdc;
        UNB unb;
        UnbPool pool;
        Domains domains;
        LeanSettlement settlement;
        Deployment coins;
    }

    function run() external returns (Lean memory) {
        return runFrom(msg.sender);
    }

    /// @notice Deploys the whole set from `deployer`, then checks it.
    function runFrom(address deployer) public returns (Lean memory l) {
        requireDevnet();
        vm.startBroadcast(deployer);
        l.usdc = new USDC(USDC_DECIMALS);
        l.unb = new UNB();
        l.pool = new UnbPool(l.usdc, l.unb);
        l.usdc.faucet(deployer, SEED);
        l.unb.faucet(deployer, SEED);
        l.usdc.approve(address(l.pool), SEED);
        l.unb.approve(address(l.pool), SEED);
        l.pool.addLiquidity(SEED, SEED, 0, deployer);
        address manager = deployCode(POOL_MANAGER_ARTIFACT, abi.encode(deployer));
        _between(0);

        // The set: Domains at n, the five coin contracts at n+1 to n+5, Settlement at n+6.
        uint64 n = vm.getNonce(deployer);
        address settlementAt = vm.computeCreateAddress(deployer, n + 6);
        Inputs memory inputs = Inputs({
            unb: address(l.unb),
            usdc: address(l.usdc),
            settlement: settlementAt,
            unbPool: address(l.pool),
            feeRecipient: vm.envOr("COINS_FEE_RECIPIENT", deployer),
            poolManager: manager
        });
        Plan memory p = planCoins(deployer, n + 1, manager);

        _expectNonce(deployer, n, "Domains");
        l.domains = new Domains(
            LeanSettlement(settlementAt),
            ROOT_ANCHORS,
            ESCROW_WAIT,
            EPOCH_BLOCKS,
            vm.envUint("DOMAIN_DEPOSIT"),
            vm.envUint("DOMAIN_WITNESS_FEE"),
            vm.envUint("DOMAIN_MINORITY_LOSS_BPS")
        );
        _between(5);
        l.coins = deployCoins(inputs, p);
        l.coins.poolManagerDeployed = true;
        _between(6);
        _expectNonce(deployer, n + 6, "LeanSettlement");
        l.settlement = new LeanSettlement(
            l.usdc,
            l.unb,
            EPOCH_BLOCKS,
            l.pool,
            IIdentityRegistry(vm.envOr("IDENTITY_REGISTRY", address(0))),
            l.domains,
            ICoinFetch(address(l.coins.fetch)),
            ICoinStakes(address(l.coins.stakes)),
            ICoinBounties(address(l.coins.bounties))
        );
        vm.stopBroadcast();
        l.coins.hook = l.coins.graduation.HOOK();
        l.coins.implementation = l.coins.routeCoins.IMPLEMENTATION();

        check(l.coins, inputs);
        checkLean(l);
        printLean(l);
    }

    /// @notice What Settlement and Domains must be, beyond the coin set's own checks.
    function checkLean(Lean memory l) public view {
        LeanSettlement s = l.settlement;
        _same(address(s.usdc()), address(l.usdc), "LeanSettlement.usdc");
        _same(address(s.unb()), address(l.unb), "LeanSettlement.unb");
        _same(address(s.pool()), address(l.pool), "LeanSettlement.pool");
        _same(address(s.domains()), address(l.domains), "LeanSettlement.domains");
        _same(address(s.fetch()), address(l.coins.fetch), "LeanSettlement.fetch");
        _same(address(s.coinStakes()), address(l.coins.stakes), "LeanSettlement.coinStakes");
        _same(address(s.coinBounties()), address(l.coins.bounties), "LeanSettlement.coinBounties");
        _same(address(l.domains.settlement()), address(s), "Domains.settlement");
        _same(address(s.listings().settlement()), address(s), "Listings.settlement");
        _same(s.dnssec(), l.domains.dnssec(), "LeanSettlement.dnssec");
        _equal(s.epochBlocks(), EPOCH_BLOCKS, "LeanSettlement.epochBlocks");
        // The DNSSEC verifier Domains made keeps ENS's `owner` field, renounced at construction: zero, so nobody can add
        // or change its algorithms or digests.
        (bool ok, bytes memory owner) = s.dnssec().staticcall(abi.encodeWithSignature("owner()"));
        require(ok && abi.decode(owner, (address)) == address(0), "DeployLean: the DNSSEC verifier has an owner");
        address[4] memory all = [address(s), address(l.domains), address(s.listings()), address(s.failures())];
        string[4] memory names = ["LeanSettlement", "Domains", "Listings", "FailureCap"];
        for (uint256 i; i < all.length; ++i) {
            noAdmin(all[i], names[i]);
            require(
                all[i].code.length != 0 && all[i].code.length <= EIP170,
                string.concat("DeployLean: ", names[i], " is empty or over EIP-170")
            );
        }
    }

    function printLean(Lean memory l) public {
        console.log("USDC:", address(l.usdc));
        console.log("UNB:", address(l.unb));
        console.log("Pool:", address(l.pool));
        console.log("FixedDNSSEC:", l.settlement.dnssec());
        console.log("LeanSettlement:", address(l.settlement));
        console.log("Listings:", address(l.settlement.listings()));
        console.log("FailureCap:", address(l.settlement.failures()));
        console.log("Domains:", address(l.domains));
        print(l.coins);
    }

    /// This script deploys test tokens with open faucets and a stand-in pool, so it runs only on a local devnet (Anvil
    /// and Hardhat's 31337, geth's dev 1337), whatever else is named. A live network is deployed by `unbrowse-node chain
    /// deploy`, on its own USDC and UNB.
    function requireDevnet() internal view {
        require(block.chainid == 31337 || block.chainid == 1337, "DeployLean deploys test tokens: devnets only");
    }
}
