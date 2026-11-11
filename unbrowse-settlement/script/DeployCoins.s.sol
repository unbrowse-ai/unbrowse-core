// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Script, console} from "forge-std/Script.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {IUnbPool} from "../src/lean/IUnbPool.sol";
import {RouteCoins} from "../src/coins/RouteCoins.sol";
import {CoinStakes} from "../src/coins/CoinStakes.sol";
import {CoinFetch} from "../src/coins/CoinFetch.sol";
import {CoinBounties} from "../src/coins/CoinBounties.sol";
import {IUnbPoolMean} from "../src/coins/IUnbPoolMean.sol";
import {ICoinSettlement} from "../src/coins/ICoins.sol";

/// @notice Deploys the route-coin set (`protocol/spec/06-route-coins.md`) on an existing UNB, USDC, Settlement and UNB
///         pool: `RouteCoins` (the factory and every curve), `CoinStakes`, `CoinFetch` and `CoinBounties`. None has an
///         owner, an admin or a setter, so the set is wired by address at construction: `RouteCoins` names the bounties
///         the deployer will make after it, `CoinStakes` names the fetch, and each later contract checks it is the one
///         named. The deployer must therefore send nothing else between these four deployments; the script checks its
///         nonce before each, and after deploying asserts the wiring, that no contract has an owner, admin, pause or
///         upgrade path, and that every contract fits EIP-170.
///
///         Addresses come from the environment only (never from this file); a missing one fails naming it:
///           COINS_UNB, COINS_USDC, COINS_SETTLEMENT, COINS_UNB_POOL and COINS_FEE_RECIPIENT. The UNB pool must answer
///           `IUnbPoolMean.meanQuoteUnbOut`, which the bounties read.
///
///         Any chain but a devnet is refused unless COINS_LIVE_CHAIN_ID equals its chain id (an acknowledgement for that
///         chain only, so a variable left set can't deploy on another); even then the script only prints what it would
///         deploy unless COINS_LIVE_EXECUTE=true. (`DeployLean` has no live path at all: it refuses every chain but a
///         devnet, and a live network is deployed by `unbrowse-node chain deploy`.)
///
///         It prints each address, then one JSON object to put under the network file's `deployment` as `coins`
///         (`unbrowse-node/app/networks/<network>.json`), as the owner copies `chain deploy`'s output there.
///
///   forge script script/DeployCoins.s.sol --rpc-url http://127.0.0.1:8545 --broadcast --private-key <anvil key>
contract DeployCoins is Script {
    // ─────────────────────────────────────────────── `protocol/params.toml [route_coin]`, in base units
    // UNB and every coin count in 18 decimals (checked against UNB before deploying), so `ether` is one whole unit.

    /// route_coin.supply = 1_000_000_000 (count): coins in each entry's coin.
    uint256 internal constant ROUTE_COIN_SUPPLY = 1_000_000_000 ether;
    // route_coin.curve_share is not read: the whole supply goes on the curve (`RouteCoins.Config`).
    /// route_coin.virtual_unb = 30_000_000 (UNB).
    uint256 internal constant ROUTE_COIN_VIRTUAL_UNB = 30_000_000 ether;
    /// route_coin.trade_fee = 0.01 (share), in basis points.
    uint256 internal constant ROUTE_COIN_TRADE_FEE_BPS = 100;
    /// route_coin.snipe_start = 0.5 (share), in basis points.
    uint256 internal constant ROUTE_COIN_SNIPE_START_BPS = 5000;
    /// route_coin.snipe_window = 5 (minutes).
    uint256 internal constant ROUTE_COIN_SNIPE_WINDOW = 5 minutes;
    /// route_coin.unstake_delay = 24 (hours): `CoinStakes.DEFAULT_DELAY`, a wallet's fetch delay until it sets one.
    uint64 internal constant ROUTE_COIN_UNSTAKE_DELAY = 24 hours;
    /// route_coin.bounty_lister_share = 0.5 (share), in basis points.
    uint256 internal constant ROUTE_COIN_BOUNTY_LISTER_SHARE_BPS = 5000;
    /// route_coin.bounty_use_cap = 0.05 (share), in basis points.
    uint256 internal constant ROUTE_COIN_BOUNTY_USE_CAP_BPS = 500;

    // ─────────────────────────────────────────────── proposed, not in params.toml

    /// Proposed, not in params.toml: `CoinFetch.WINDOW`, the coin price window the fetch's buy is held to, seconds.
    uint256 internal constant FETCH_WINDOW = 900;
    /// Proposed, not in params.toml: `CoinFetch.MAX_DRIFT_BPS`, how far the coin's price may sit from that window's.
    uint256 internal constant FETCH_MAX_DRIFT_BPS = 100;
    /// Proposed, not in params.toml: `CoinFetch.FETCH_GAS`, the gas a claim gives the fetch's swap and buy.
    uint256 internal constant FETCH_GAS = 1_500_000;
    // ─────────────────────────────────────────────── the deployment's own constants

    uint256 internal constant EIP170 = 24_576;
    uint256 internal constant DEPLOYMENTS = 4;
    /// @dev ERC-1967's implementation, admin and beacon slots: a proxy keeps its upgrade path there.
    bytes32 internal constant ERC1967_IMPLEMENTATION =
        0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc;
    bytes32 internal constant ERC1967_ADMIN = 0xb53127684a568b3173ae13b9f8a6016e243e63b6e8ee1178d6a717850b5d6103;
    bytes32 internal constant ERC1967_BEACON = 0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50;

    /// @notice What the deployment is built on: every address from the environment.
    struct Inputs {
        address unb;
        address usdc;
        address settlement;
        address unbPool;
        address feeRecipient;
    }

    /// @notice Where each contract went.
    struct Deployment {
        RouteCoins routeCoins;
        CoinStakes stakes;
        CoinFetch fetch;
        CoinBounties bounties;
        address implementation;
    }

    /// @notice The four addresses the deployment must land on, from the deployer's nonce before the first.
    struct Plan {
        address deployer;
        uint64 nonce;
        address routeCoins;
        address stakes;
        address fetch;
        address bounties;
    }

    /// @notice The script's entry point: deploys from the broadcasting key (`--private-key` or `--sender`).
    function run() external returns (Deployment memory) {
        return runFrom(msg.sender);
    }

    /// @notice Reads the environment, guards the chain, and deploys from `deployer`, or only describes what it would.
    function runFrom(address deployer) public returns (Deployment memory d) {
        bool execute = mayExecute(); // a live chain is refused here, before anything else is read
        Inputs memory inputs = readInputs();
        if (!execute) {
            describe(plan(deployer), inputs);
            console.log("Dry run: nothing was sent. Set COINS_LIVE_EXECUTE=true to deploy on this chain.");
            return d;
        }
        d = deploy(inputs, deployer);
        check(d, inputs);
        print(d);
    }

    // ─────────────────────────────────────────────── the chain and the environment

    /// @notice A devnet runs. Any other chain runs only when COINS_LIVE_CHAIN_ID names it, and then only as a dry run
    ///         unless COINS_LIVE_EXECUTE=true. Returns whether to deploy.
    function mayExecute() public view returns (bool) {
        if (isDevnet()) return true;
        require(
            vm.envOr("COINS_LIVE_CHAIN_ID", uint256(0)) == block.chainid,
            string.concat(
                "DeployCoins: chain ",
                vm.toString(block.chainid),
                " is not a devnet; set COINS_LIVE_CHAIN_ID=",
                vm.toString(block.chainid),
                " to acknowledge a live deployment"
            )
        );
        return vm.envOr("COINS_LIVE_EXECUTE", false);
    }

    function isDevnet() public view returns (bool) {
        return block.chainid == 31337 || block.chainid == 1337;
    }

    /// @notice Every address the deployment builds on, from the environment, each checked for what it must be.
    function readInputs() public view returns (Inputs memory inputs) {
        inputs.unb = _envAddress("COINS_UNB", "UNB, the coins' quote token");
        inputs.usdc = _envAddress("COINS_USDC", "USDC's 6-decimal ERC-20 interface (on a devnet, its test USDC)");
        inputs.settlement = _envAddress("COINS_SETTLEMENT", "Settlement (LeanSettlement)");
        inputs.unbPool = _envAddress("COINS_UNB_POOL", "the UNB/USDC pool adapter (V4UnbPool; UnbPool on a devnet)");
        inputs.feeRecipient = _envAddress("COINS_FEE_RECIPIENT", "the curve trade fee's recipient");
        validate(inputs);
    }

    /// @notice What the inputs must be before anything is sent.
    function validate(Inputs memory inputs) public view {
        _hasCode(inputs.unb, "COINS_UNB");
        _hasCode(inputs.usdc, "COINS_USDC");
        _hasCode(inputs.settlement, "COINS_SETTLEMENT");
        _hasCode(inputs.unbPool, "COINS_UNB_POOL");
        require(
            IERC20Metadata(inputs.unb).decimals() == 18,
            "DeployCoins: COINS_UNB must count in 18 decimals (route_coin numbers are in 18-decimal units)"
        );
        require(
            IUnbPool(inputs.unbPool).unb() == inputs.unb && IUnbPool(inputs.unbPool).usdc() == inputs.usdc,
            "DeployCoins: COINS_UNB_POOL must trade COINS_USDC for COINS_UNB"
        );
        // The bounties value their use cap at the pool's mean as well (audit round 2 M-1), and refuse a pool without it.
        try IUnbPoolMean(inputs.unbPool).meanQuoteUnbOut(0) {}
        catch {
            revert("DeployCoins: COINS_UNB_POOL must answer meanQuoteUnbOut (IUnbPoolMean)");
        }
        // Settlement must answer what the coins read of it (`ICoinSettlement`).
        ICoinSettlement s = ICoinSettlement(inputs.settlement);
        s.epoch();
        s.controllerOf(address(1));
        s.entry(bytes32(0));
    }

    // ─────────────────────────────────────────────── the deployment

    /// @notice Where the four contracts will land if `deployer` sends nothing else first.
    function plan(address deployer) public view returns (Plan memory p) {
        p.deployer = deployer;
        p.nonce = vm.getNonce(deployer);
        p.routeCoins = vm.computeCreateAddress(deployer, p.nonce);
        p.stakes = vm.computeCreateAddress(deployer, p.nonce + 1);
        p.fetch = vm.computeCreateAddress(deployer, p.nonce + 2);
        p.bounties = vm.computeCreateAddress(deployer, p.nonce + 3);
    }

    /// @notice Deploys the set from `deployer`, which must send nothing else meanwhile.
    /// @dev Every way in is gated here, not only `run` (audit round 2 L-4: `forge script --sig 'deploy(...)'` used to
    ///      skip the live-chain gate and the input checks): the chain must allow sending, and the inputs must pass.
    function deploy(Inputs memory inputs, address deployer) public returns (Deployment memory d) {
        require(
            mayExecute(), "DeployCoins: a dry run sends nothing; set COINS_LIVE_EXECUTE=true to deploy on this chain"
        );
        validate(inputs);
        vm.startBroadcast(deployer);
        _between(0);
        Plan memory p = plan(deployer);

        _expectNonce(deployer, p.nonce, "RouteCoins");
        d.routeCoins = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(inputs.unb),
                settlement: ICoinSettlement(inputs.settlement),
                bounties: p.bounties,
                feeRecipient: inputs.feeRecipient,
                supply: ROUTE_COIN_SUPPLY,
                virtualUnb: ROUTE_COIN_VIRTUAL_UNB,
                tradeFeeBps: ROUTE_COIN_TRADE_FEE_BPS,
                snipeStartBps: ROUTE_COIN_SNIPE_START_BPS,
                snipeWindow: ROUTE_COIN_SNIPE_WINDOW
            })
        );
        _between(1);
        _expectNonce(deployer, p.nonce + 1, "CoinStakes");
        d.stakes = new CoinStakes(
            d.routeCoins, IERC20(inputs.usdc), ICoinSettlement(inputs.settlement), p.fetch, ROUTE_COIN_UNSTAKE_DELAY
        );
        _between(2);
        _expectNonce(deployer, p.nonce + 2, "CoinFetch");
        d.fetch = new CoinFetch(
            CoinFetch.Config({
                settlement: ICoinSettlement(inputs.settlement),
                coins: d.routeCoins,
                stakes: d.stakes,
                pool: IUnbPool(inputs.unbPool),
                usdc: IERC20(inputs.usdc),
                fetchGas: FETCH_GAS,
                maxDriftBps: FETCH_MAX_DRIFT_BPS,
                window: FETCH_WINDOW
            })
        );
        _between(3);
        _expectNonce(deployer, p.nonce + 3, "CoinBounties");
        d.bounties = new CoinBounties(
            d.routeCoins,
            d.stakes,
            ICoinSettlement(inputs.settlement),
            IUnbPool(inputs.unbPool),
            ROUTE_COIN_BOUNTY_LISTER_SHARE_BPS,
            ROUTE_COIN_BOUNTY_USE_CAP_BPS
        );
        vm.stopBroadcast();
        d.implementation = d.routeCoins.IMPLEMENTATION();
    }

    // ─────────────────────────────────────────────── the checks after deploying

    /// @notice Everything a deployment must be, or a revert naming what is not.
    function check(Deployment memory d, Inputs memory inputs) public view {
        RouteCoins rc = d.routeCoins;
        CoinStakes st = d.stakes;
        CoinFetch fe = d.fetch;
        CoinBounties bo = d.bounties;

        // RouteCoins names the others and carries route_coin.*.
        _same(rc.UNB(), inputs.unb, "RouteCoins.UNB");
        _same(address(rc.SETTLEMENT()), inputs.settlement, "RouteCoins.SETTLEMENT");
        _same(rc.BOUNTIES(), address(bo), "RouteCoins.BOUNTIES");
        _same(rc.FEE_RECIPIENT(), inputs.feeRecipient, "RouteCoins.FEE_RECIPIENT");
        _equal(rc.SUPPLY(), ROUTE_COIN_SUPPLY, "RouteCoins.SUPPLY (route_coin.supply)");
        _equal(rc.VIRTUAL_UNB(), ROUTE_COIN_VIRTUAL_UNB, "RouteCoins.VIRTUAL_UNB (route_coin.virtual_unb)");
        _equal(rc.TRADE_FEE_BPS(), ROUTE_COIN_TRADE_FEE_BPS, "RouteCoins.TRADE_FEE_BPS (route_coin.trade_fee)");
        _equal(rc.SNIPE_START_BPS(), ROUTE_COIN_SNIPE_START_BPS, "RouteCoins.SNIPE_START_BPS (route_coin.snipe_start)");
        _equal(rc.SNIPE_WINDOW(), ROUTE_COIN_SNIPE_WINDOW, "RouteCoins.SNIPE_WINDOW (route_coin.snipe_window)");
        _same(d.implementation, rc.IMPLEMENTATION(), "RouteCoins.IMPLEMENTATION");

        // CoinStakes.
        _same(address(st.COINS()), address(rc), "CoinStakes.COINS");
        _same(address(st.USDC()), inputs.usdc, "CoinStakes.USDC");
        _same(address(st.SETTLEMENT()), inputs.settlement, "CoinStakes.SETTLEMENT");
        _same(st.FETCH(), address(fe), "CoinStakes.FETCH");
        _same(st.BOUNTIES(), address(bo), "CoinStakes.BOUNTIES");
        _equal(st.SUPPLY(), ROUTE_COIN_SUPPLY, "CoinStakes.SUPPLY");
        _equal(st.DEFAULT_DELAY(), ROUTE_COIN_UNSTAKE_DELAY, "CoinStakes.DEFAULT_DELAY (route_coin.unstake_delay)");

        // CoinFetch.
        _same(address(fe.SETTLEMENT()), inputs.settlement, "CoinFetch.SETTLEMENT");
        _same(address(fe.COINS()), address(rc), "CoinFetch.COINS");
        _same(address(fe.STAKES()), address(st), "CoinFetch.STAKES");
        _same(address(fe.POOL()), inputs.unbPool, "CoinFetch.POOL");
        _same(address(fe.USDC()), inputs.usdc, "CoinFetch.USDC");
        _same(address(fe.UNB()), inputs.unb, "CoinFetch.UNB");
        _equal(fe.FETCH_GAS(), FETCH_GAS, "CoinFetch.FETCH_GAS");
        _equal(fe.MAX_DRIFT_BPS(), FETCH_MAX_DRIFT_BPS, "CoinFetch.MAX_DRIFT_BPS");
        _equal(fe.WINDOW(), FETCH_WINDOW, "CoinFetch.WINDOW");

        // CoinBounties.
        _same(address(bo.COINS()), address(rc), "CoinBounties.COINS");
        _same(address(bo.STAKES()), address(st), "CoinBounties.STAKES");
        _same(address(bo.SETTLEMENT()), inputs.settlement, "CoinBounties.SETTLEMENT");
        _same(address(bo.POOL()), inputs.unbPool, "CoinBounties.POOL");
        _same(address(bo.UNB()), inputs.unb, "CoinBounties.UNB");
        _equal(bo.LISTER_SHARE_BPS(), ROUTE_COIN_BOUNTY_LISTER_SHARE_BPS, "CoinBounties.LISTER_SHARE_BPS");
        _equal(bo.USE_CAP_BPS(), ROUTE_COIN_BOUNTY_USE_CAP_BPS, "CoinBounties.USE_CAP_BPS (route_coin.bounty_use_cap)");

        // No owner, admin, pause or upgrade path, and every contract within EIP-170.
        address[5] memory all = [address(rc), address(st), address(fe), address(bo), d.implementation];
        string[5] memory names = ["RouteCoins", "CoinStakes", "CoinFetch", "CoinBounties", "RouteCoin"];
        for (uint256 i; i < all.length; ++i) {
            noAdmin(all[i], names[i]);
            require(
                all[i].code.length != 0 && all[i].code.length <= EIP170,
                string.concat("DeployCoins: ", names[i], " is empty or over EIP-170")
            );
        }
    }

    /// @notice `target` answers none of the usual owner, admin, role, pause or proxy views; its code dispatches none
    ///         of the usual functions that move such a power; and it keeps nothing in ERC-1967's proxy slots.
    function noAdmin(address target, string memory name) public view {
        string[8] memory views = [
            "owner()",
            "pendingOwner()",
            "admin()",
            "getAdmin()",
            "paused()",
            "implementation()",
            "proxiableUUID()",
            "hasRole(bytes32,address)"
        ];
        for (uint256 i; i < views.length; ++i) {
            (bool ok,) = target.staticcall(abi.encodeWithSignature(views[i], bytes32(0), address(0)));
            require(!ok, string.concat("DeployCoins: ", name, " answers ", views[i]));
        }
        string[10] memory powers = [
            "transferOwnership(address)",
            "renounceOwnership()",
            "acceptOwnership()",
            "grantRole(bytes32,address)",
            "revokeRole(bytes32,address)",
            "pause()",
            "unpause()",
            "upgradeTo(address)",
            "upgradeToAndCall(address,bytes)",
            "changeAdmin(address)"
        ];
        bytes4[10] memory selectors;
        for (uint256 i; i < powers.length; ++i) {
            selectors[i] = bytes4(keccak256(bytes(powers[i])));
        }
        uint256 hit = _dispatched(target.code, selectors);
        require(hit == 0, string.concat("DeployCoins: ", name, " dispatches ", hit == 0 ? "" : powers[hit - 1]));
        require(
            vm.load(target, ERC1967_IMPLEMENTATION) == 0 && vm.load(target, ERC1967_ADMIN) == 0
                && vm.load(target, ERC1967_BEACON) == 0,
            string.concat("DeployCoins: ", name, " keeps an ERC-1967 proxy slot")
        );
    }

    // ─────────────────────────────────────────────── output

    /// @notice Each address, then the `coins` object for the network file's `deployment`.
    function print(Deployment memory d) public returns (string memory json) {
        console.log("RouteCoins:", address(d.routeCoins));
        console.log("RouteCoin (implementation):", d.implementation);
        console.log("CoinStakes:", address(d.stakes));
        console.log("CoinFetch:", address(d.fetch));
        console.log("CoinBounties:", address(d.bounties));
        json = artifact(d);
        console.log("coins:", json);
    }

    /// @notice The deployment as the network file would carry it, under `deployment.coins`.
    function artifact(Deployment memory d) public returns (string memory) {
        string memory k = "coins";
        vm.serializeAddress(k, "route_coins", address(d.routeCoins));
        vm.serializeAddress(k, "route_coin_implementation", d.implementation);
        vm.serializeAddress(k, "coin_stakes", address(d.stakes));
        vm.serializeAddress(k, "coin_fetch", address(d.fetch));
        vm.serializeAddress(k, "coin_bounties", address(d.bounties));
        vm.serializeUint(k, "chain_id", block.chainid);
        return vm.serializeUint(k, "block", block.number);
    }

    function describe(Plan memory p, Inputs memory inputs) public pure {
        console.log("Deployer:", p.deployer);
        console.log("Deployer nonce now:", p.nonce, "- it must send nothing else until the last of four deployments");
        console.log("UNB:", inputs.unb);
        console.log("USDC:", inputs.usdc);
        console.log("Settlement:", inputs.settlement);
        console.log("UNB pool:", inputs.unbPool);
        console.log("Fee recipient:", inputs.feeRecipient);
        console.log("Would deploy RouteCoins at:", p.routeCoins);
        console.log("Would deploy CoinStakes at:", p.stakes);
        console.log("Would deploy CoinFetch at:", p.fetch);
        console.log("Would deploy CoinBounties at:", p.bounties);
    }

    // ─────────────────────────────────────────────── internals

    /// @dev Between deployments (step 0: before RouteCoins). Nothing here; a test overrides it to send an unplanned
    ///      transaction and show the wiring checks catch it.
    function _between(uint256 step) internal virtual {}

    /// @dev The deployer has sent nothing unplanned: the contract about to be deployed lands where the others name it.
    function _expectNonce(address deployer, uint64 expected, string memory what) internal view virtual {
        uint64 now_ = vm.getNonce(deployer);
        require(
            now_ == expected,
            string.concat(
                "DeployCoins: the deployer's nonce moved before ",
                what,
                " (expected ",
                vm.toString(expected),
                ", have ",
                vm.toString(now_),
                "); the set would not be wired to itself"
            )
        );
    }

    function _envAddress(string memory name, string memory what) internal view returns (address a) {
        a = vm.envOr(name, address(0));
        require(a != address(0), string.concat("DeployCoins: set ", name, " to ", what));
    }

    function _hasCode(address a, string memory name) internal view {
        require(a.code.length != 0, string.concat("DeployCoins: ", name, " has no code on this chain"));
    }

    function _same(address have, address want, string memory what) internal pure {
        require(
            have == want, string.concat("DeployCoins: ", what, " is ", vm.toString(have), ", not ", vm.toString(want))
        );
    }

    function _equal(uint256 have, uint256 want, string memory what) internal pure {
        require(
            have == want, string.concat("DeployCoins: ", what, " is ", vm.toString(have), ", not ", vm.toString(want))
        );
    }

    /// @dev 1 + the index of the first of `selectors` that `code` holds as `PUSH4 selector` (as Solidity's dispatcher
    ///      compares each selector it routes), or 0. One pass over the code.
    function _dispatched(bytes memory code, bytes4[10] memory selectors) internal pure returns (uint256) {
        uint256 n = code.length;
        for (uint256 i; i + 4 < n; ++i) {
            uint256 w;
            assembly ("memory-safe") {
                w := mload(add(add(code, 0x20), i))
            }
            if (w >> 248 != 0x63) continue;
            bytes4 s = bytes4(bytes32(w << 8));
            for (uint256 j; j < selectors.length; ++j) {
                if (s == selectors[j]) return j + 1;
            }
        }
        return 0;
    }
}
