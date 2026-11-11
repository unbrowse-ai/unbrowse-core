// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinState, ICoinStakes} from "../../src/coins/ICoins.sol";
import {DeployCoins} from "../../script/DeployCoins.s.sol";
import {MockSettlement} from "./utils/CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./utils/StackMocks.sol";

/// @dev A UNB pool that names its pair and has no mean price.
contract PoolWithoutMean {
    address public unb;
    address public usdc;

    constructor(address unb_, address usdc_) {
        (unb, usdc) = (unb_, usdc_);
    }
}

/// @dev Answers `extsload` with zero and nothing else: not a PoolManager (audit round 2 I-3).
contract NotAPoolManager {
    function extsload(bytes32) external pure returns (bytes32) {
        return bytes32(0);
    }
}

/// @dev A contract the deployer makes when it shouldn't.
contract Unplanned {}

/// @notice The deploy script with two test levers: send an unplanned transaction from the deployer between two of its
///         deployments, and switch off its own nonce check to show the contracts' wiring checks still catch that.
contract DeployCoinsHarness is DeployCoins {
    uint256 public unplannedAt = type(uint256).max;
    bool public trustNonces;

    function sendUnplannedAt(uint256 step) external {
        unplannedAt = step;
    }

    function skipNonceCheck() external {
        trustNonces = true;
    }

    function _between(uint256 step) internal override {
        if (step == unplannedAt) new Unplanned();
    }

    function _expectNonce(address deployer, uint64 expected, string memory what) internal view override {
        if (!trustNonces) super._expectNonce(deployer, expected, what);
    }
}

/// @notice `script/DeployCoins.s.sol` run in-test on a fresh local chain: what it deploys passes its own checks, it
///         refuses what it must, an unplanned transaction from the deployer can't leave a mis-wired set, and the set it
///         deploys works end to end.
contract DeployCoinsTest is Test {
    bytes32 private constant ENTRY = keccak256(abi.encodePacked("unbrowse/content/", "bafy-deploy-entry"));
    string private constant PM = "out/v4/PoolManager.sol/PoolManager.json";

    UNB private unb;
    MockUSDC private usdc;
    MockSettlement private settlement;
    MockUnbPool private pool;
    DeployCoinsHarness private script;

    address private deployer = makeAddr("deployer");
    address private platform = makeAddr("platform");
    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private carol = makeAddr("carol");
    address private stranger = makeAddr("stranger");

    function setUp() public {
        vm.warp(1_800_000_000);
        unb = new UNB();
        usdc = new MockUSDC();
        settlement = new MockSettlement();
        pool = new MockUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        unb.faucet(address(pool), 100_000_000 ether);
        usdc.mint(address(pool), 1_000_000e6);
        pool.seed(1_000_000e6, 100_000_000 ether);
        script = new DeployCoinsHarness();
    }

    function _inputs() private view returns (DeployCoins.Inputs memory) {
        return DeployCoins.Inputs(address(unb), address(usdc), address(settlement), address(pool), platform, address(0));
    }

    // ─────────────────────────────────────────────── a clean deployment

    function test_the_script_deploys_a_set_that_passes_every_check() public {
        DeployCoins.Inputs memory inputs = _inputs();
        DeployCoins.Plan memory p = script.plan(inputs, deployer);
        DeployCoins.Deployment memory d = script.deploy(inputs, deployer);
        script.check(d, inputs);

        assertTrue(d.poolManagerDeployed, "a devnet's PoolManager from out/v4");
        assertEq(d.poolManager, vm.computeCreateAddress(deployer, p.nonce));
        assertEq(address(d.routeCoins), p.routeCoins);
        assertEq(address(d.stakes), p.stakes);
        assertEq(address(d.fetch), p.fetch);
        assertEq(address(d.bounties), p.bounties);
        assertEq(address(d.graduation), p.graduation);
        assertEq(address(d.hook), p.hook, "the hook where the mined salt put it");
        assertEq(uint160(address(d.hook)) & ((1 << 14) - 1), 1 << 13, "beforeInitialize only");
        assertEq(vm.getNonce(deployer), p.nonce + 6, "six transactions: the PoolManager and five contracts");

        // The network file's `deployment.coins`.
        string memory json = script.artifact(d);
        assertEq(vm.parseJsonAddress(json, ".route_coins"), address(d.routeCoins));
        assertEq(vm.parseJsonAddress(json, ".coin_stakes"), address(d.stakes));
        assertEq(vm.parseJsonAddress(json, ".coin_fetch"), address(d.fetch));
        assertEq(vm.parseJsonAddress(json, ".coin_bounties"), address(d.bounties));
        assertEq(vm.parseJsonAddress(json, ".coin_graduation"), address(d.graduation));
        assertEq(vm.parseJsonAddress(json, ".coin_init_guard_hook"), address(d.hook));
        assertEq(vm.parseJsonAddress(json, ".route_coin_implementation"), d.implementation);
        assertEq(vm.parseJsonAddress(json, ".pool_manager"), d.poolManager);
        assertEq(vm.parseJsonUint(json, ".chain_id"), block.chainid);
    }

    /// @notice On a chain whose PoolManager is named, the script deploys nothing of its own beside the five.
    function test_a_named_pool_manager_is_used_as_is() public {
        address manager = deployCode(PM, abi.encode(makeAddr("v4 owner")));
        DeployCoins.Inputs memory inputs = _inputs();
        inputs.poolManager = manager;
        uint64 n = vm.getNonce(deployer);
        DeployCoins.Deployment memory d = script.deploy(inputs, deployer);
        script.check(d, inputs);
        assertFalse(d.poolManagerDeployed);
        assertEq(d.poolManager, manager);
        assertEq(vm.getNonce(deployer), n + 5);
    }

    // ─────────────────────────────────────────────── what it refuses

    function test_inputs_that_cannot_carry_the_set_are_refused_before_anything_is_sent() public {
        DeployCoins.Inputs memory bad = _inputs();
        bad.unb = address(usdc); // 6 decimals
        vm.expectRevert(
            bytes("DeployCoins: COINS_UNB must count in 18 decimals (route_coin numbers are in 18-decimal units)")
        );
        script.validate(bad);

        bad = _inputs();
        bad.usdc = address(new MockUSDC());
        vm.expectRevert(bytes("DeployCoins: COINS_UNB_POOL must trade COINS_USDC for COINS_UNB"));
        script.validate(bad);

        bad = _inputs();
        bad.settlement = stranger;
        vm.expectRevert(bytes("DeployCoins: COINS_SETTLEMENT has no code on this chain"));
        script.validate(bad);

        bad = _inputs();
        bad.settlement = address(unb); // code, but no Settlement
        vm.expectRevert();
        script.validate(bad);

        bad = _inputs();
        bad.poolManager = makeAddr("no PoolManager here");
        vm.expectRevert(bytes("DeployCoins: COINS_POOL_MANAGER has no code on this chain"));
        script.validate(bad);

        // A UNB pool without its mean (audit round 2 M-1: the bounties value their cap at it).
        bad = _inputs();
        bad.unbPool = address(new PoolWithoutMean(address(unb), address(usdc)));
        vm.expectRevert(bytes("DeployCoins: COINS_UNB_POOL must answer meanQuoteUnbOut (IUnbPoolMean)"));
        script.validate(bad);
    }

    /// @notice The one test that reads the environment (it is process-wide and tests run side by side): every address
    ///         comes from it, a missing one is named, and a chain that isn't a devnet is refused without the
    ///         acknowledgement, dry-run with it, and deployed only with the second flag.
    function test_run_reads_the_environment_and_guards_a_live_chain() public {
        _setEnv(address(0));
        vm.setEnv("COINS_LIVE_CHAIN_ID", "0");
        vm.setEnv("COINS_LIVE_EXECUTE", "false");

        // Each address is required, by name.
        vm.setEnv("COINS_UNB", vm.toString(address(0)));
        vm.expectRevert(bytes("DeployCoins: set COINS_UNB to UNB, the coins' quote token"));
        script.readInputs();
        vm.setEnv("COINS_UNB", vm.toString(address(unb)));
        vm.setEnv("COINS_FEE_RECIPIENT", vm.toString(address(0)));
        vm.expectRevert(bytes("DeployCoins: set COINS_FEE_RECIPIENT to the curve trade fee's recipient"));
        script.readInputs();
        vm.setEnv("COINS_FEE_RECIPIENT", vm.toString(platform));

        // A devnet runs, and may deploy its own PoolManager.
        vm.chainId(31337);
        assertTrue(script.mayExecute());
        DeployCoins.Inputs memory read = script.readInputs();
        assertEq(read.unb, address(unb));
        assertEq(read.usdc, address(usdc));
        assertEq(read.settlement, address(settlement));
        assertEq(read.unbPool, address(pool));
        assertEq(read.feeRecipient, platform);
        assertEq(read.poolManager, address(0));

        // Any other chain must name its PoolManager...
        vm.chainId(5042002);
        vm.expectRevert(
            bytes("DeployCoins: set COINS_POOL_MANAGER, the chain's own Uniswap v4 PoolManager (arc.v4-poolmanager)")
        );
        script.readInputs();
        address manager = deployCode(PM, abi.encode(makeAddr("v4 owner")));
        vm.setEnv("COINS_POOL_MANAGER", vm.toString(manager));
        // ...and is refused without the acknowledgement, or with one for another chain, from every entry point:
        // `deploy` itself too (audit round 2 L-4: it used to send six transactions here, PoolManager included).
        string memory refused =
            "DeployCoins: chain 5042002 is not a devnet; set COINS_LIVE_CHAIN_ID=5042002 to acknowledge a live deployment";
        vm.expectRevert(bytes(refused));
        script.mayExecute();
        vm.expectRevert(bytes(refused));
        script.runFrom(deployer);
        DeployCoins.Inputs memory live = _inputs();
        live.poolManager = manager;
        uint64 before = vm.getNonce(deployer);
        vm.expectRevert(bytes(refused));
        script.deploy(live, deployer);
        live.poolManager = address(0);
        vm.expectRevert(bytes(refused));
        script.deploy(live, deployer);
        assertEq(vm.getNonce(deployer), before, "deploy sent nothing");
        vm.setEnv("COINS_LIVE_CHAIN_ID", "1");
        vm.expectRevert(bytes(refused));
        script.mayExecute();

        // Acknowledged: a dry run, which sends nothing, whichever function is called.
        vm.setEnv("COINS_LIVE_CHAIN_ID", "5042002");
        assertFalse(script.mayExecute());
        vm.expectRevert(
            bytes("DeployCoins: a dry run sends nothing; set COINS_LIVE_EXECUTE=true to deploy on this chain")
        );
        script.deploy(live, deployer);
        // A dry run checks what the deployment would: the PoolManager pinned by its code (audit round 2 I-3).
        vm.expectRevert(bytes("DeployCoins: set COINS_POOL_MANAGER_CODEHASH, the PoolManager pinned for this chain"));
        script.runFrom(deployer);
        vm.setEnv("COINS_POOL_MANAGER_CODEHASH", vm.toString(manager.codehash));
        uint64 n = vm.getNonce(deployer);
        DeployCoins.Deployment memory none = script.runFrom(deployer);
        assertEq(address(none.routeCoins), address(0));
        assertEq(vm.getNonce(deployer), n, "a dry run sends nothing");
        assertFalse(_madeAny(deployer, 16), "and creates nothing");

        // With the second flag, only the PoolManager the operator pinned by its code (audit round 2 I-3): a contract
        // that answers `extsload` and nothing else is refused, and so is a live chain that names no PoolManager.
        vm.setEnv("COINS_LIVE_EXECUTE", "true");
        assertTrue(script.mayExecute());
        DeployCoins.Inputs memory fake = _inputs();
        fake.poolManager = address(new NotAPoolManager());
        vm.expectRevert(
            bytes(
                "DeployCoins: COINS_POOL_MANAGER's code is not COINS_POOL_MANAGER_CODEHASH, the PoolManager pinned for this chain"
            )
        );
        script.deploy(fake, deployer);
        vm.expectRevert(bytes("DeployCoins: set COINS_POOL_MANAGER (a live chain deploys none)"));
        script.deploy(live, deployer);
        assertEq(vm.getNonce(deployer), before, "nothing sent by any refused call");

        // And the deployment, checked by the script itself.
        DeployCoins.Deployment memory d = script.runFrom(deployer);
        assertEq(vm.getNonce(deployer), n + 5, "five contracts, nothing else");
        assertEq(d.poolManager, manager);
        assertFalse(d.poolManagerDeployed);
        assertGt(address(d.graduation).code.length, 0);
        script.check(d, script.readInputs());

        vm.chainId(31337);
        _setEnv(address(0));
        vm.setEnv("COINS_UNB", vm.toString(address(0)));
        vm.setEnv("COINS_FEE_RECIPIENT", vm.toString(address(0)));
        vm.setEnv("COINS_LIVE_CHAIN_ID", "0");
        vm.setEnv("COINS_LIVE_EXECUTE", "false");
        vm.setEnv("COINS_POOL_MANAGER_CODEHASH", vm.toString(bytes32(0)));
    }

    // ─────────────────────────────────────────────── an unplanned transaction

    /// @notice A transaction before the first of the five is harmless: the addresses are planned after it.
    function test_a_transaction_before_the_set_moves_it_whole() public {
        script.sendUnplannedAt(0);
        DeployCoins.Inputs memory inputs = _inputs();
        DeployCoins.Deployment memory d = script.deploy(inputs, deployer);
        script.check(d, inputs);
    }

    function test_an_unplanned_transaction_after_route_coins_is_caught() public {
        _expectCaught(1, "CoinStakes");
    }

    function test_an_unplanned_transaction_after_coin_stakes_is_caught() public {
        _expectCaught(2, "CoinFetch");
    }

    function test_an_unplanned_transaction_after_coin_fetch_is_caught() public {
        _expectCaught(3, "CoinBounties");
    }

    function test_an_unplanned_transaction_after_coin_bounties_is_caught() public {
        _expectCaught(4, "CoinGraduation");
    }

    /// @notice With the script's own nonce check off, the contracts' constructors still refuse to be mis-wired: each
    ///         later one checks it is the one the earlier ones name.
    // With the script's own nonce check off, the contracts' constructors still refuse to be mis-wired: each later one
    // checks it is the one the earlier ones name. (One reverted deployment per test: a reverted broadcast stays open.)

    /// @notice After RouteCoins: CoinStakes lands where CoinFetch was planned, so CoinFetch is not the fetch it names.
    function test_unchecked_a_transaction_after_route_coins_is_refused_by_coin_fetch() public {
        _expectRefused(1, abi.encodeWithSelector(CoinFetch.NotWired.selector, _planned(deployer, 2)));
    }

    /// @notice After CoinStakes: CoinFetch lands one past where CoinStakes names it.
    function test_unchecked_a_transaction_after_coin_stakes_is_refused_by_coin_fetch() public {
        _expectRefused(2, abi.encodeWithSelector(CoinFetch.NotWired.selector, _planned(deployer, 2)));
    }

    /// @notice After CoinFetch: CoinBounties lands where RouteCoins named graduation, not bounties.
    function test_unchecked_a_transaction_after_coin_fetch_is_refused_by_coin_bounties() public {
        _expectRefused(3, abi.encodeWithSelector(CoinBounties.NotWired.selector, _planned(deployer, 3)));
    }

    /// @notice After CoinBounties: graduation lands past the address RouteCoins names.
    function test_unchecked_a_transaction_after_coin_bounties_is_refused_by_coin_graduation() public {
        _expectRefused(4, abi.encodeWithSelector(CoinGraduation.NotWired.selector, _planned(deployer, 4)));
    }

    // ─────────────────────────────────────────────── the post-deploy checks bite

    function test_the_checks_refuse_a_set_that_is_not_wired_to_itself() public {
        DeployCoins.Inputs memory inputs = _inputs();
        DeployCoins.Deployment memory a = script.deploy(inputs, deployer);
        DeployCoins.Deployment memory b = script.deploy(inputs, makeAddr("another deployer"));
        script.check(a, inputs);
        script.check(b, inputs);

        DeployCoins.Deployment memory mixed = _copy(a);
        mixed.bounties = b.bounties;
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: RouteCoins.BOUNTIES is ",
                    vm.toString(address(a.bounties)),
                    ", not ",
                    vm.toString(address(b.bounties))
                )
            )
        );
        script.check(mixed, inputs);

        mixed = _copy(a);
        mixed.graduation = b.graduation;
        mixed.hook = b.hook;
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: RouteCoins.GRADUATION is ",
                    vm.toString(address(a.graduation)),
                    ", not ",
                    vm.toString(address(b.graduation))
                )
            )
        );
        script.check(mixed, inputs);

        // Each set's own PoolManager: a's graduation does not name b's.
        mixed = _copy(a);
        mixed.poolManager = b.poolManager;
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: CoinGraduation.POOL_MANAGER is ",
                    vm.toString(a.poolManager),
                    ", not ",
                    vm.toString(b.poolManager)
                )
            )
        );
        script.check(mixed, inputs);

        DeployCoins.Inputs memory other = inputs;
        other.feeRecipient = stranger;
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: RouteCoins.FEE_RECIPIENT is ", vm.toString(platform), ", not ", vm.toString(stranger)
                )
            )
        );
        script.check(a, other);
    }

    /// @notice The admin probe finds an owner where one is: the devnet's test UNB (faucet owner) and v4's PoolManager
    ///         (protocol-fee owner) both fail it, and none of the set does.
    function test_the_admin_probe_finds_an_owner_where_there_is_one() public {
        DeployCoins.Deployment memory d = script.deploy(_inputs(), deployer);
        vm.expectRevert(bytes("DeployCoins: UNB answers owner()"));
        script.noAdmin(address(unb), "UNB");
        vm.expectRevert(bytes("DeployCoins: PoolManager answers owner()"));
        script.noAdmin(d.poolManager, "PoolManager");
        script.noAdmin(address(d.routeCoins), "RouteCoins");
        script.noAdmin(address(d.graduation), "CoinGraduation");
    }

    function test_the_hook_salt_mined_in_script_lands_on_the_permission_bit() public view {
        for (uint256 i; i < 3; ++i) {
            address graduation = address(uint160(uint256(keccak256(abi.encode("graduation", i)))));
            address manager = address(uint160(uint256(keccak256(abi.encode("manager", i)))));
            (, address hook) = script.mineHookSalt(graduation, manager);
            assertEq(uint160(hook) & ((1 << 14) - 1), 1 << 13);
        }
    }

    // ─────────────────────────────────────────────── end to end

    /// @notice The deployed set, once through: launch, buys, the filling buy and graduation, a pool trade, fee
    ///         collection, a stake that earns, a fetch through Settlement (a mock), and the holder's claim.
    function test_the_deployed_set_works_end_to_end() public {
        DeployCoins.Deployment memory d = script.deploy(_inputs(), deployer);
        settlement.setEntry(ENTRY, lister, true);

        // Launch, a buy after the snipe window, and the buy that sells the curve out and graduates it.
        _unb(lister, 3_000_000 ether, address(d.routeCoins));
        vm.prank(lister);
        (address coin,) = d.routeCoins.launch(ENTRY, 3_000_000 ether, 0, block.timestamp, lister);
        vm.warp(block.timestamp + 10 minutes);
        _unb(bob, 1_000_000 ether, address(d.routeCoins));
        vm.prank(bob);
        d.routeCoins.buy(coin, 1_000_000 ether, 0, block.timestamp, bob);
        (,,, uint256 left) = d.routeCoins.curveOf(coin);
        uint256 fill = d.routeCoins.quoteUnbForCoins(coin, left - d.routeCoins.HELD()) + 1 ether;
        _unb(alice, fill, address(d.routeCoins));
        vm.prank(alice);
        d.routeCoins.buy(coin, fill, 0, block.timestamp, alice);
        assertEq(uint8(d.routeCoins.stateOf(coin)), uint8(CoinState.Graduated), "graduated in the filling buy");
        (uint128 seeded,) = d.graduation.seededOf(coin);
        assertGt(seeded, 0);

        // A pool trade both ways, and fees collected while nobody earns: they wait in CoinStakes.
        _poolTrades(d, coin);
        vm.prank(stranger);
        d.graduation.collectFees(coin);
        assertGt(unb.balanceOf(address(d.stakes)), 0, "the pool's UNB fees, waiting");

        // Alice stakes most of her coins and is checked by a counting line another identity served.
        uint256 staked = IERC20(coin).balanceOf(alice) / 2;
        vm.startPrank(alice);
        IERC20(coin).approve(address(d.stakes), staked);
        d.stakes.stake(coin, staked, 1 days);
        vm.stopPrank();
        uint64 ep = settlement.epoch();
        vm.prank(address(settlement));
        d.stakes.noteLine(ENTRY, alice, lister, ep, true, true);
        assertTrue(d.stakes.checked(ENTRY, alice));
        vm.roll(block.number + 7200); // the next epoch: the stake earns
        vm.warp(block.timestamp + 1 days);

        // A fetch: Settlement sends the route's share and calls the fetch. Earlier stake is paid its share of the
        // fixed supply; the rest buys for the payer or waits parked.
        uint256 route = 1000e6;
        usdc.mint(address(d.fetch), route);
        vm.prank(address(settlement));
        d.fetch.onLine(ENTRY, carol, route);
        uint256 holdersPart = route * d.stakes.earningOf(coin) / d.routeCoins.SUPPLY();
        assertGt(holdersPart, 0);
        assertTrue(
            d.fetch.parked(coin, carol) > 0 || d.stakes.totalStaked(coin) > staked,
            "the payer's part bought staked coins or waits parked"
        );

        // More pool trades, their fees collected now that alice earns, and alice's claim.
        _poolTrades(d, coin);
        vm.prank(stranger);
        d.graduation.collectFees(coin);
        vm.prank(alice);
        (uint256 gotUsdc, uint256 gotUnb, uint256 gotCoins) = d.stakes.claim(coin);
        assertApproxEqAbs(gotUsdc, holdersPart, 1, "alice's part of the fetch");
        assertGt(gotUnb, 0, "pool fees in UNB, including those that waited");
        assertGt(gotCoins, 0, "pool fees in coins");
        assertEq(usdc.balanceOf(alice), gotUsdc);
        (uint128 still,) = d.graduation.seededOf(coin);
        assertEq(d.graduation.liquidityOf(coin), still, "the locked liquidity, untouched");
    }

    // ─────────────────────────────────────────────── helpers

    /// @dev The devnet's PoolManager is the deployer's first transaction, so the five are planned from the nonce after it;
    ///      an unplanned transaction after step `step` leaves the next contract one nonce late.
    function _expectCaught(uint256 step, string memory next) private {
        script.sendUnplannedAt(step);
        uint64 base = vm.getNonce(deployer) + 1;
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: the deployer's nonce moved before ",
                    next,
                    " (expected ",
                    vm.toString(base + step),
                    ", have ",
                    vm.toString(base + step + 1),
                    "); the set would not be wired to itself"
                )
            )
        );
        script.deploy(_inputs(), deployer);
    }

    function _expectRefused(uint256 step, bytes memory reason) private {
        script.skipNonceCheck();
        script.sendUnplannedAt(step);
        vm.expectRevert(reason);
        script.deploy(_inputs(), deployer);
    }

    /// @dev Where `who`'s deployment planned contract `k` (0 RouteCoins … 4 CoinGraduation): after its devnet PoolManager.
    function _planned(address who, uint64 k) private view returns (address) {
        return vm.computeCreateAddress(who, vm.getNonce(who) + 1 + k);
    }

    function _unb(address who, uint256 amount, address spender) private {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(spender, type(uint256).max);
    }

    function _poolTrades(DeployCoins.Deployment memory d, address coin) private {
        _unb(bob, 100_000 ether, address(d.graduation));
        vm.startPrank(bob);
        uint256 got = d.graduation.buy(coin, 100_000 ether, 0, block.timestamp, bob);
        IERC20(coin).approve(address(d.graduation), got);
        d.graduation.sell(coin, got / 2, 0, block.timestamp, bob);
        vm.stopPrank();
    }

    function _copy(DeployCoins.Deployment memory d) private pure returns (DeployCoins.Deployment memory) {
        return abi.decode(abi.encode(d), (DeployCoins.Deployment));
    }

    /// @dev Whether `who` has made a contract at any of its first `n` nonces.
    function _madeAny(address who, uint64 n) private view returns (bool) {
        for (uint64 k; k < n; ++k) {
            if (vm.computeCreateAddress(who, k).code.length != 0) return true;
        }
        return false;
    }

    function _setEnv(address manager) private {
        vm.setEnv("COINS_UNB", vm.toString(address(unb)));
        vm.setEnv("COINS_USDC", vm.toString(address(usdc)));
        vm.setEnv("COINS_SETTLEMENT", vm.toString(address(settlement)));
        vm.setEnv("COINS_UNB_POOL", vm.toString(address(pool)));
        vm.setEnv("COINS_FEE_RECIPIENT", vm.toString(platform));
        vm.setEnv("COINS_POOL_MANAGER", vm.toString(manager));
    }
}
