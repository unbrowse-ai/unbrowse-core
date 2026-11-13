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

/// @notice The route-coin set's part of the one deployment (`DeployLean`): `RouteCoins` (the factory and every curve),
///         `CoinStakes`, `CoinFetch` and `CoinBounties`, their numbers, and the checks a deployment must pass. None has
///         an owner, an admin or a setter, so the set is wired by address at construction: `RouteCoins` names the
///         bounties deployed after it, `CoinStakes` names the fetch, every one names the Settlement deployed after all
///         four (Settlement names them back, so it comes last), and each later contract checks it is the one named.
///         `DeployLean` deploys Domains, these four and Settlement in one run from one key, checking the key's nonce
///         before each (`_expectNonce`), so a transaction sent in between fails the deployment instead of wiring it to
///         an address nobody holds. The UNB pool must answer `IUnbPoolMean.meanQuoteUnbOut`, which the bounties read.
///
///         There is no standalone entry point: the coin contracts can't be deployed against a Settlement that already
///         exists, since Settlement names them in its constructor. A live network is deployed by
///         `unbrowse-node chain deploy`, in `DeployLean`'s order.
abstract contract DeployCoins is Script {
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
    /// @dev ERC-1967's implementation, admin and beacon slots: a proxy keeps its upgrade path there.
    bytes32 internal constant ERC1967_IMPLEMENTATION =
        0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc;
    bytes32 internal constant ERC1967_ADMIN = 0xb53127684a568b3173ae13b9f8a6016e243e63b6e8ee1178d6a717850b5d6103;
    bytes32 internal constant ERC1967_BEACON = 0xa3f0ad74e5423aebfd80d3ef4346578335a9a72aeaee59ff6cb3582b35133d50;

    /// @notice What the coin contracts are built on: the addresses `DeployLean` deployed or predicted for them.
    /// @notice Arc's Permit2, Uniswap's canonical deployment, and the chain IDs it is pinned on (`arc.rs`).
    address public constant ARC_PERMIT2 = 0x000000000022D473030F116dDEE9F6B43aC78BA3;
    uint256 public constant ARC_MAINNET_CHAIN_ID = 5042;
    uint256 public constant ARC_TESTNET_CHAIN_ID = 5042002;

    struct Inputs {
        address unb;
        address usdc;
        address settlement;
        address unbPool;
        address feeRecipient;
        /// @dev The chain's Permit2 (`arc.permit2`), zero on a chain with none: the coin contracts' and Settlement's
        ///      payments by signature go through it.
        address permit2;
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

    /// @notice What the inputs must be before anything is sent: UNB in 18 decimals, a pool trading this USDC for this UNB
    ///         and answering its mean (audit round 2 M-1).
    function validate(Inputs memory inputs) public view {
        _hasCode(inputs.unb, "COINS_UNB");
        _hasCode(inputs.usdc, "COINS_USDC");
        _hasCode(inputs.unbPool, "COINS_UNB_POOL");
        if (inputs.permit2 != address(0)) _hasCode(inputs.permit2, "PERMIT2");
        // On Arc the set pays by signature only through Arc's own Permit2 (`arc.permit2`, the node's `arc.rs`): a
        // deployment naming any other is refused, as the node's `conform` would refuse it (audit K2-1). Other chains
        // (tests, a devnet) may name one that has code.
        if (block.chainid == ARC_MAINNET_CHAIN_ID || block.chainid == ARC_TESTNET_CHAIN_ID) {
            require(inputs.permit2 == ARC_PERMIT2, "DeployCoins: on Arc, PERMIT2 must be Arc's Permit2");
        }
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
        // Settlement is deployed after the coin contracts, at `inputs.settlement`, so it is checked after
        // (`DeployLean.checkLean`).
    }

    // ─────────────────────────────────────────────── the deployment

    /// @notice Where the four contracts will land if `deployer` sends nothing else first.
    function plan(address deployer) public view returns (Plan memory) {
        return planFrom(deployer, vm.getNonce(deployer));
    }

    /// @notice Where the four contracts land when `deployer` creates them from nonce `first` on.
    function planFrom(address deployer, uint64 first) public pure returns (Plan memory p) {
        p.deployer = deployer;
        p.nonce = first;
        p.routeCoins = vm.computeCreateAddress(deployer, first);
        p.stakes = vm.computeCreateAddress(deployer, first + 1);
        p.fetch = vm.computeCreateAddress(deployer, first + 2);
        p.bounties = vm.computeCreateAddress(deployer, first + 3);
    }

    /// @notice Deploys the four from `p.deployer`, as `p` planned, naming `inputs.settlement` (deployed after them). The
    ///         caller broadcasts.
    /// @dev Internal, so `forge script --sig` can't reach it: the one way in is `DeployLean.runFrom`, which is gated to a
    ///      devnet and validates the inputs first (the intent of audit round 2 L-4).
    function deployCoins(Inputs memory inputs, Plan memory p) internal returns (Deployment memory d) {
        address deployer = p.deployer;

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
                snipeWindow: ROUTE_COIN_SNIPE_WINDOW,
                permit2: inputs.permit2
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
        _same(rc.PERMIT2(), inputs.permit2, "RouteCoins.PERMIT2");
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
        _same(st.PERMIT2(), inputs.permit2, "CoinStakes.PERMIT2");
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
        _same(bo.PERMIT2(), inputs.permit2, "CoinBounties.PERMIT2");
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

    // ─────────────────────────────────────────────── internals

    /// @dev Between deployments, in `DeployLean`'s numbering: 0 before Domains, 5 between Domains and RouteCoins, 1 to 3
    ///      between the coin contracts, 6 before LeanSettlement. Nothing here; a test overrides it to send an unplanned
    ///      transaction and show the nonce check (or, with it off, the next constructor's wiring check) catches it.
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
