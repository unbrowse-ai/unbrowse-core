// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinState, ICoinStakes} from "../../src/coins/ICoins.sol";
import {DeployCoins} from "../../script/DeployCoins.s.sol";
import {DeployLean} from "../../script/DeployLean.s.sol";

/// @dev A contract the deployer makes when it shouldn't.
contract Unplanned {}

/// @notice The deployment with three test levers: send an unplanned transaction from the deployer at one of its
///         steps (0 before Domains, 5 after it, 1 to 4 between the coin contracts, 6 before LeanSettlement), switch off
///         its own nonce check to show the contracts' wiring checks still catch that, and call its devnet guard alone.
contract DeployLeanHarness is DeployLean {
    uint256 public unplannedAt = type(uint256).max;
    bool public trustNonces;

    function sendUnplannedAt(uint256 step) external {
        unplannedAt = step;
    }

    function skipNonceCheck() external {
        trustNonces = true;
    }

    function devnetOnly() external view {
        requireDevnet();
    }

    function _between(uint256 step) internal override {
        if (step == unplannedAt) new Unplanned();
    }

    function _expectNonce(address deployer, uint64 expected, string memory what) internal view override {
        if (!trustNonces) super._expectNonce(deployer, expected, what);
    }
}

/// @notice `script/DeployLean.s.sol` run in-test on a fresh local chain: the whole set it deploys passes its own
///         checks, it runs on a devnet only, the open values have no default, an unplanned transaction from the
///         deployer can't leave a mis-wired set, the checks bite, and the set it deploys works end to end through
///         Settlement.
/// @dev The run reads the open values from the environment, which is the process's and shared by every test running
///      beside this one. So the runs that leave one unset or zero are made in `setUp`, which runs once before any test
///      of this contract starts, and the values every other run uses are set last there. No other suite reads them; a
///      test here must never set them.
contract DeployLeanTest is LeanClaims {
    // The test tokens, the pool, its two faucets, two approvals and liquidity, and the PoolManager: nine transactions
    // from a fresh deployer before the set, so Domains lands at its nonce 9 and LeanSettlement at 15.
    uint64 private constant PREFIX = 9;
    // The open values the tests run with: test fixtures in the devnet's 18-decimal USDC, not protocol values.
    uint256 private constant OPEN_DEPOSIT = 100e18;
    uint256 private constant OPEN_WITNESS_FEE = 1e18;
    uint256 private constant OPEN_MINORITY_LOSS_BPS = 2_500;
    bytes4 private constant CHEATCODE_ERROR = bytes4(keccak256("CheatcodeError(string)"));
    uint256 private constant FEE = 1e18; // one USDC, the devnet's 18 decimals
    uint256 private constant PRICE = 10 * FEE;

    DeployLeanHarness private script;

    address private deployer = makeAddr("deployer");
    address private payer = makeAddr("payer");
    address private server = makeAddr("server");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private carol = makeAddr("carol");
    address private stranger = makeAddr("stranger");

    /// @dev What each refused run in `setUp` reverted with: each open value absent (when the shell set none), empty,
    ///      and zero.
    bool private shellSetOne;
    bytes[3] private absent;
    bytes[3] private empty;
    bytes[3] private zero;

    function setUp() public {
        vm.warp(1_800_000_000);
        vm.roll(1_000_000);
        script = new DeployLeanHarness();
        for (uint256 i; i < 3; ++i) {
            (string memory name,) = _open(i);
            shellSetOne = shellSetOne || vm.envExists(name);
        }
        // Absent: each in turn, the ones the run reads before it (it reads them in this order) set.
        if (!shellSetOne) {
            for (uint256 i; i < 3; ++i) {
                absent[i] = _refusal();
                (string memory name, uint256 value) = _open(i);
                vm.setEnv(name, vm.toString(value));
            }
        }
        // Empty, then zero: each in turn, the others set.
        for (uint256 i; i < 3; ++i) {
            _setOpenValues();
            (string memory name,) = _open(i);
            vm.setEnv(name, "");
            empty[i] = _refusal();
            vm.setEnv(name, "0");
            zero[i] = _refusal();
        }
        // What every test of this contract runs with.
        _setOpenValues();
    }

    // ─────────────────────────────────────────────── the chain and the open values

    /// The script deploys test tokens with open faucets and a stand-in pool: it runs on a local devnet only, and a run
    /// anywhere else is refused before it sends anything.
    function test_theDeployScriptRunsOnADevnetOnly() public {
        vm.chainId(31337);
        script.devnetOnly();
        vm.chainId(1337);
        script.devnetOnly();
        vm.chainId(5042002);
        vm.expectRevert(bytes("DeployLean deploys test tokens: devnets only"));
        script.devnetOnly();
        vm.chainId(1);
        vm.expectRevert(bytes("DeployLean deploys test tokens: devnets only"));
        script.devnetOnly();

        vm.chainId(5042002);
        vm.expectRevert(bytes("DeployLean deploys test tokens: devnets only"));
        script.runFrom(deployer);
        assertEq(vm.getNonce(deployer), 0, "nothing sent");
        assertEq(vm.computeCreateAddress(deployer, 0).code.length, 0, "nothing created");
    }

    /// @notice The open values (R10.11) DOMAIN_DEPOSIT, DOMAIN_WITNESS_FEE and DOMAIN_MINORITY_LOSS_BPS have no
    ///         default: a run with any of them unset (absent or empty) or zero is refused. The runs are made in
    ///         `setUp`.
    function test_the_open_values_have_no_default() public view {
        for (uint256 i; i < 3; ++i) {
            (string memory name,) = _open(i);
            // An absent one can be shown only when the shell running the tests set none of the three.
            if (!shellSetOne) {
                assertEq(
                    _cheatMessage(absent[i]),
                    string.concat("vm.envUint: environment variable \"", name, "\" not found"),
                    string.concat(name, " absent")
                );
            }
            assertEq(
                vm.indexOf(_cheatMessage(empty[i]), string.concat("vm.envUint: failed parsing $", name, " as type")),
                0,
                string.concat(name, " empty")
            );
        }
        assertEq(
            zero[0], abi.encodeWithSelector(Domains.FeesOverDeposit.selector), "a zero deposit covers no witness fee"
        );
        assertEq(zero[1], abi.encodeWithSelector(Domains.ZeroAmount.selector), "a zero witness fee");
        assertEq(zero[2], abi.encodeWithSelector(Domains.ZeroAmount.selector), "a zero minority loss");
    }

    // ─────────────────────────────────────────────── a clean deployment

    function test_the_script_deploys_a_set_that_passes_every_check() public {
        DeployLean.Lean memory l = script.runFrom(deployer); // which ran `check`, `checkLean` and the admin probe
        DeployCoins.Plan memory p = script.planCoins(deployer, PREFIX + 1, l.coins.poolManager);

        assertTrue(l.coins.poolManagerDeployed, "a devnet's PoolManager from out/v4");
        assertEq(l.coins.poolManager, _at(deployer, PREFIX - 1), "the PoolManager, the last before the set");
        assertEq(address(l.domains), _at(deployer, PREFIX), "Domains at n");
        assertEq(address(l.coins.routeCoins), p.routeCoins);
        assertEq(address(l.coins.stakes), p.stakes);
        assertEq(address(l.coins.fetch), p.fetch);
        assertEq(address(l.coins.bounties), p.bounties);
        assertEq(address(l.coins.graduation), p.graduation);
        assertEq(p.graduation, _at(deployer, PREFIX + 5), "the five coin contracts at n+1 to n+5");
        assertEq(address(l.settlement), _at(deployer, PREFIX + 6), "LeanSettlement at n+6");
        assertEq(address(l.coins.hook), p.hook, "the hook where the mined salt put it");
        assertEq(l.coins.hookSalt, p.hookSalt);
        assertEq(uint160(address(l.coins.hook)) & ((1 << 14) - 1), 1 << 13, "beforeInitialize only");
        assertEq(vm.getNonce(deployer), PREFIX + 7, "seven contracts after the prefix, nothing else");

        // The checks pass again when a deployer runs them on what it was handed.
        script.check(l.coins, _inputsOf(l, deployer));
        script.checkLean(l);

        // The devnet's tokens and pool, the open values as set, and the DNSSEC verifier's owner given up.
        assertEq(l.usdc.decimals(), 18);
        assertEq(l.pool.usdc(), address(l.usdc));
        assertEq(l.pool.unb(), address(l.unb));
        assertEq(l.domains.deposit(), OPEN_DEPOSIT);
        assertEq(l.domains.witnessFee(), OPEN_WITNESS_FEE);
        assertEq(l.domains.minorityLossBps(), OPEN_MINORITY_LOSS_BPS);
        assertEq(l.domains.epochBlocks(), l.settlement.epochBlocks());
        assertEq(FixedDNSSEC(l.settlement.dnssec()).owner(), address(0), "no one can change the oracle's algorithms");

        // The network file's `deployment.coins`.
        string memory json = script.artifact(l.coins);
        assertEq(vm.parseJsonAddress(json, ".route_coins"), address(l.coins.routeCoins));
        assertEq(vm.parseJsonAddress(json, ".coin_stakes"), address(l.coins.stakes));
        assertEq(vm.parseJsonAddress(json, ".coin_fetch"), address(l.coins.fetch));
        assertEq(vm.parseJsonAddress(json, ".coin_bounties"), address(l.coins.bounties));
        assertEq(vm.parseJsonAddress(json, ".coin_graduation"), address(l.coins.graduation));
        assertEq(vm.parseJsonAddress(json, ".coin_init_guard_hook"), address(l.coins.hook));
        assertEq(vm.parseJsonAddress(json, ".route_coin_implementation"), l.coins.implementation);
        assertEq(vm.parseJsonAddress(json, ".pool_manager"), l.coins.poolManager);
        assertEq(vm.parseJsonBytes32(json, ".hook_salt"), l.coins.hookSalt);
        assertEq(vm.parseJsonUint(json, ".chain_id"), block.chainid);
    }

    // ─────────────────────────────────────────────── an unplanned transaction

    /// @notice A transaction before Domains is harmless: the set's addresses are planned after it.
    function test_a_transaction_before_the_set_moves_it_whole() public {
        script.sendUnplannedAt(0);
        DeployLean.Lean memory l = script.runFrom(deployer);
        assertEq(address(l.domains), _at(deployer, PREFIX + 1), "Domains one later");
        assertEq(address(l.settlement), _at(deployer, PREFIX + 7), "and LeanSettlement");
        script.check(l.coins, _inputsOf(l, deployer));
        script.checkLean(l);
    }

    function test_an_unplanned_transaction_after_domains_is_caught() public {
        _expectCaught(5, 1, "RouteCoins");
    }

    function test_an_unplanned_transaction_after_route_coins_is_caught() public {
        _expectCaught(1, 2, "CoinStakes");
    }

    function test_an_unplanned_transaction_after_coin_stakes_is_caught() public {
        _expectCaught(2, 3, "CoinFetch");
    }

    function test_an_unplanned_transaction_after_coin_fetch_is_caught() public {
        _expectCaught(3, 4, "CoinBounties");
    }

    function test_an_unplanned_transaction_after_coin_bounties_is_caught() public {
        _expectCaught(4, 5, "CoinGraduation");
    }

    function test_an_unplanned_transaction_before_lean_settlement_is_caught() public {
        _expectCaught(6, 6, "LeanSettlement");
    }

    // With the script's own nonce check off, the contracts' constructors still refuse to be mis-wired: each later one
    // checks it is the one the earlier ones name. (One reverted run per test: a reverted broadcast stays open.)

    /// @notice After Domains: RouteCoins and CoinStakes land one late, CoinStakes where CoinFetch was planned, so
    ///         CoinFetch is not the fetch CoinStakes names.
    function test_unchecked_a_transaction_after_domains_is_refused_by_coin_fetch() public {
        _expectRefused(5, abi.encodeWithSelector(CoinFetch.NotWired.selector, _at(deployer, PREFIX + 3)));
    }

    /// @notice After RouteCoins: CoinStakes lands where CoinFetch was planned, so CoinFetch is not the fetch it names.
    function test_unchecked_a_transaction_after_route_coins_is_refused_by_coin_fetch() public {
        _expectRefused(1, abi.encodeWithSelector(CoinFetch.NotWired.selector, _at(deployer, PREFIX + 3)));
    }

    /// @notice After CoinStakes: CoinFetch lands one past where CoinStakes names it.
    function test_unchecked_a_transaction_after_coin_stakes_is_refused_by_coin_fetch() public {
        _expectRefused(2, abi.encodeWithSelector(CoinFetch.NotWired.selector, _at(deployer, PREFIX + 3)));
    }

    /// @notice After CoinFetch: CoinBounties lands where RouteCoins named graduation, not bounties.
    function test_unchecked_a_transaction_after_coin_fetch_is_refused_by_coin_bounties() public {
        _expectRefused(3, abi.encodeWithSelector(CoinBounties.NotWired.selector, _at(deployer, PREFIX + 4)));
    }

    /// @notice After CoinBounties: graduation lands past the address RouteCoins names.
    function test_unchecked_a_transaction_after_coin_bounties_is_refused_by_coin_graduation() public {
        _expectRefused(4, abi.encodeWithSelector(CoinGraduation.NotWired.selector, _at(deployer, PREFIX + 5)));
    }

    /// @notice Before LeanSettlement: it lands past the address Domains and the coin contracts name.
    function test_unchecked_a_transaction_before_lean_settlement_is_refused_by_lean_settlement() public {
        _expectRefused(6, abi.encodeWithSelector(LeanSettlement.NotWired.selector));
    }

    // ─────────────────────────────────────────────── the post-deploy checks bite

    function test_the_checks_refuse_a_set_that_is_not_wired_to_itself() public {
        address other = makeAddr("another deployer");
        DeployLean.Lean memory a = script.runFrom(deployer);
        DeployLean.Lean memory b = script.runFrom(other);
        DeployCoins.Inputs memory inputs = _inputsOf(a, deployer);
        script.check(a.coins, inputs);
        script.check(b.coins, _inputsOf(b, other));
        script.checkLean(a);
        script.checkLean(b);

        DeployCoins.Deployment memory mixed = _copy(a.coins);
        mixed.bounties = b.coins.bounties;
        vm.expectRevert(bytes(_mismatch("RouteCoins.BOUNTIES", address(a.coins.bounties), address(b.coins.bounties))));
        script.check(mixed, inputs);

        mixed = _copy(a.coins);
        mixed.graduation = b.coins.graduation;
        mixed.hook = b.coins.hook;
        vm.expectRevert(
            bytes(_mismatch("RouteCoins.GRADUATION", address(a.coins.graduation), address(b.coins.graduation)))
        );
        script.check(mixed, inputs);

        // Each set's own PoolManager: a's graduation does not name b's.
        mixed = _copy(a.coins);
        mixed.poolManager = b.coins.poolManager;
        vm.expectRevert(bytes(_mismatch("CoinGraduation.POOL_MANAGER", a.coins.poolManager, b.coins.poolManager)));
        script.check(mixed, inputs);

        // The coin set names its own Settlement and fee recipient.
        DeployCoins.Inputs memory wrong = _inputsOf(a, deployer);
        wrong.settlement = address(b.settlement);
        vm.expectRevert(bytes(_mismatch("RouteCoins.SETTLEMENT", address(a.settlement), address(b.settlement))));
        script.check(a.coins, wrong);
        wrong = _inputsOf(a, deployer);
        wrong.feeRecipient = stranger;
        vm.expectRevert(bytes(_mismatch("RouteCoins.FEE_RECIPIENT", inputs.feeRecipient, stranger)));
        script.check(a.coins, wrong);

        // Settlement names its own Domains, coin contracts and tokens.
        DeployLean.Lean memory m = _copyLean(a);
        m.domains = b.domains;
        vm.expectRevert(bytes(_mismatch("LeanSettlement.domains", address(a.domains), address(b.domains))));
        script.checkLean(m);

        m = _copyLean(a);
        m.coins = b.coins;
        vm.expectRevert(bytes(_mismatch("LeanSettlement.fetch", address(a.coins.fetch), address(b.coins.fetch))));
        script.checkLean(m);

        m = _copyLean(a);
        m.settlement = b.settlement;
        vm.expectRevert(bytes(_mismatch("LeanSettlement.usdc", address(b.usdc), address(a.usdc))));
        script.checkLean(m);
    }

    /// @notice The admin probe finds an owner where one is: the devnet's test USDC and UNB (faucet owners) and v4's
    ///         PoolManager (protocol-fee owner) all fail it, and none of the set does. The DNSSEC verifier keeps ENS's
    ///         `owner` slot, given up at construction, so the probe would name it too: its owner is checked to be zero
    ///         instead (`test_the_script_deploys_a_set_that_passes_every_check`).
    function test_the_admin_probe_finds_an_owner_where_there_is_one() public {
        DeployLean.Lean memory l = script.runFrom(deployer);
        address oracle = l.settlement.dnssec();
        vm.expectRevert(bytes("DeployCoins: UNB answers owner()"));
        script.noAdmin(address(l.unb), "UNB");
        vm.expectRevert(bytes("DeployCoins: USDC answers owner()"));
        script.noAdmin(address(l.usdc), "USDC");
        vm.expectRevert(bytes("DeployCoins: PoolManager answers owner()"));
        script.noAdmin(l.coins.poolManager, "PoolManager");
        vm.expectRevert(bytes("DeployCoins: FixedDNSSEC answers owner()"));
        script.noAdmin(oracle, "FixedDNSSEC");
        script.noAdmin(address(l.coins.routeCoins), "RouteCoins");
        script.noAdmin(address(l.coins.graduation), "CoinGraduation");
        script.noAdmin(address(l.settlement), "LeanSettlement");
        script.noAdmin(address(l.domains), "Domains");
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

    /// @notice The deployed set, once through: an entry listed and its coin launched, a payer's deposit and a line
    ///         claimed through Settlement whose route share buys the coin for the payer, the filling buy and graduation
    ///         into the deployed PoolManager, pool trades and their fees, and, an epoch on, another payer's line paying
    ///         the first payer's stake, which claims it with the pool fees.
    function test_the_deployed_set_works_end_to_end() public {
        _adopt(script.runFrom(deployer));
        vm.roll(block.number + 2 * 900); // a price window on the pool, so its steady quotes answer
        address lister = _wallet("lister");
        bytes32 entry = _list(lister, "bafy-deploy-entry", "shop.example", FEE);

        // The credited contributor launches the entry's coin. Past the snipe window and a price window, a payer's line
        // another identity served is claimed through Settlement: 30% to the site, 5% to the burn, and the route share
        // buys UNB in the pool and the coin with it, staked for the payer, who has checked the entry.
        address coin = _launch(entry, lister, 3_000_000 ether);
        vm.warp(block.timestamp + 16 minutes);
        _deposit(payer, 1_000 * FEE);
        _authorize(payer, agent, 1_000 * FEE);
        uint256 poolUsdc = usdc.balanceOf(address(pool));
        _claimLines(payer, _one(_line(0, entry, PRICE, true, server)));
        (, bytes32 site,,) = s.entry(entry);
        assertEq(s.escrow(site), PRICE * 30 / 100, "30% to the site's escrow");
        assertEq(s.burnBuffer(), PRICE * 5 / 100, "5% to the burn buffer");
        assertEq(usdc.balanceOf(address(pool)) - poolUsdc, PRICE * 65 / 100, "the route share bought UNB in the pool");
        assertEq(usdc.balanceOf(address(coinFetch)), 0, "the fetch keeps nothing");
        assertEq(coinFetch.owedOf(lister), 0, "a launched coin's route share is not the contributor's");
        assertEq(coinFetch.parked(coin, payer), 0, "nothing parked");
        ICoinStakes.Lot[] memory lots = coinStakes.lotsOf(coin, payer);
        assertEq(lots.length, 1, "the payer's coins, staked");
        assertGt(lots[0].pending, 0, "earning from the next epoch");
        assertTrue(coinStakes.checked(entry, payer), "checked by a line another identity served");

        // A buy, and the buy that sells the curve out and graduates it into the deployed PoolManager's pool.
        _unb(bob, 1_000_000 ether, address(coins));
        vm.prank(bob);
        coins.buy(coin, 1_000_000 ether, 0, block.timestamp, bob);
        (,,, uint256 left) = coins.curveOf(coin);
        uint256 fill = coins.quoteUnbForCoins(coin, left - coins.HELD()) + 1 ether;
        _unb(alice, fill, address(coins));
        vm.prank(alice);
        coins.buy(coin, fill, 0, block.timestamp, alice);
        assertEq(uint8(coins.stateOf(coin)), uint8(CoinState.Graduated), "graduated in the filling buy");
        (uint128 seeded,) = coinGraduation.seededOf(coin);
        assertGt(seeded, 0);

        // Pool trades both ways, and fees collected while nobody earns yet: they wait in CoinStakes.
        _poolTrades(coin);
        vm.prank(stranger);
        coinGraduation.collectFees(coin);
        (uint256 waitingUnb,) = coinStakes.waitingOf(coin);
        assertGt(waitingUnb, 0, "the pool's UNB fees, waiting");

        // An epoch on, the payer's stake earns. Another payer's line pays it its part of the route share, at the part
        // per coin of the fixed supply; the rest buys for that payer or waits parked.
        vm.roll(block.number + s.epochBlocks());
        vm.warp(block.timestamp + 1 days);
        assertEq(coinStakes.earningOf(coin), lots[0].pending, "the payer's stake, the only one earning");
        _deposit(carol, 1_000 * FEE);
        _authorize(carol, agent, 1_000 * FEE);
        uint256 holdersPart = (PRICE * 65 / 100) * coinStakes.earningOf(coin) / coins.SUPPLY();
        assertGt(holdersPart, 0);
        _claimLines(carol, _one(_line(0, entry, PRICE, true, server)));
        assertTrue(
            coinFetch.parked(coin, carol) > 0 || coinStakes.lotsOf(coin, carol).length == 1,
            "carol's part bought her staked coins or waits parked"
        );

        // More pool trades, their fees collected now that the payer earns, and the payer's claim.
        _poolTrades(coin);
        vm.prank(stranger);
        coinGraduation.collectFees(coin);
        vm.prank(payer);
        (uint256 gotUsdc, uint256 gotUnb, uint256 gotCoins) = coinStakes.claim(coin);
        assertApproxEqAbs(gotUsdc, holdersPart, 1, "the payer's part of carol's line");
        assertGt(gotUnb, 0, "pool fees in UNB, including those that waited");
        assertGt(gotCoins, 0, "pool fees in coins");
        assertEq(usdc.balanceOf(payer), gotUsdc);
        (uint128 still,) = coinGraduation.seededOf(coin);
        assertEq(coinGraduation.liquidityOf(coin), still, "the locked liquidity, untouched");
    }

    // ─────────────────────────────────────────────── helpers

    /// @dev Open value `i`, in the order the run reads them, and the value the tests run with.
    function _open(uint256 i) private pure returns (string memory name, uint256 value) {
        if (i == 0) return ("DOMAIN_DEPOSIT", OPEN_DEPOSIT);
        if (i == 1) return ("DOMAIN_WITNESS_FEE", OPEN_WITNESS_FEE);
        return ("DOMAIN_MINORITY_LOSS_BPS", OPEN_MINORITY_LOSS_BPS);
    }

    function _setOpenValues() private {
        for (uint256 i; i < 3; ++i) {
            (string memory name, uint256 value) = _open(i);
            vm.setEnv(name, vm.toString(value));
        }
    }

    /// @dev A run that must be refused, and what it reverted with (empty when it was not refused). A refused run leaves
    ///      its broadcast open; it is closed here.
    function _refusal() private returns (bytes memory why) {
        try script.runFrom(makeAddr("refused")) {
            return "";
        } catch (bytes memory e) {
            why = e;
        }
        vm.stopBroadcast();
    }

    /// @dev The message of a cheatcode's revert, or "" for any other revert.
    function _cheatMessage(bytes memory why) private pure returns (string memory) {
        if (why.length < 4 || bytes4(why) != CHEATCODE_ERROR) return "";
        bytes memory body = new bytes(why.length - 4);
        for (uint256 i; i < body.length; ++i) {
            body[i] = why[i + 4];
        }
        return abi.decode(body, (string));
    }

    /// @dev Where `who` creates a contract at `nonce`: a fresh deployer's Domains at `PREFIX`, LeanSettlement at
    ///      `PREFIX + 6`.
    function _at(address who, uint64 nonce) private pure returns (address) {
        return vm.computeCreateAddress(who, nonce);
    }

    /// @dev An unplanned transaction at `step` leaves contract `k` of the set (0 Domains to 6 LeanSettlement) one
    ///      late.
    function _expectCaught(uint256 step, uint64 k, string memory next) private {
        script.sendUnplannedAt(step);
        vm.expectRevert(
            bytes(
                string.concat(
                    "DeployCoins: the deployer's nonce moved before ",
                    next,
                    " (expected ",
                    vm.toString(PREFIX + k),
                    ", have ",
                    vm.toString(PREFIX + k + 1),
                    "); the set would not be wired to itself"
                )
            )
        );
        script.runFrom(deployer);
    }

    function _expectRefused(uint256 step, bytes memory reason) private {
        script.skipNonceCheck();
        script.sendUnplannedAt(step);
        vm.expectRevert(reason);
        script.runFrom(deployer);
    }

    function _inputsOf(DeployLean.Lean memory l, address who) private view returns (DeployCoins.Inputs memory) {
        return DeployCoins.Inputs({
            unb: address(l.unb),
            usdc: address(l.usdc),
            settlement: address(l.settlement),
            unbPool: address(l.pool),
            feeRecipient: vm.envOr("COINS_FEE_RECIPIENT", who),
            poolManager: l.coins.poolManager
        });
    }

    function _mismatch(string memory what, address have, address want) private pure returns (string memory) {
        return string.concat("DeployCoins: ", what, " is ", vm.toString(have), ", not ", vm.toString(want));
    }

    function _copy(DeployCoins.Deployment memory d) private pure returns (DeployCoins.Deployment memory) {
        return abi.decode(abi.encode(d), (DeployCoins.Deployment));
    }

    function _copyLean(DeployLean.Lean memory l) private pure returns (DeployLean.Lean memory) {
        return abi.decode(abi.encode(l), (DeployLean.Lean));
    }

    /// @dev The claim harness (`LeanClaims`) on the deployed set, its tokens' faucets handed to this test.
    function _adopt(DeployLean.Lean memory l) private {
        (unb, usdc, pool, s, dm) = (l.unb, l.usdc, l.pool, l.settlement, l.domains);
        (coins, coinStakes, coinFetch, coinBounties, coinGraduation) =
        (l.coins.routeCoins, l.coins.stakes, l.coins.fetch, l.coins.bounties, l.coins.graduation);
        poolManager = IPoolManager(l.coins.poolManager);
        agent = vm.addr(agentPk);
        vm.startPrank(deployer);
        usdc.transferOwnership(address(this));
        unb.transferOwnership(address(this));
        vm.stopPrank();
    }

    function _unb(address who, uint256 amount, address spender) private {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(spender, type(uint256).max);
    }

    function _poolTrades(address coin) private {
        _unb(bob, 100_000 ether, address(coinGraduation));
        vm.startPrank(bob);
        uint256 got = coinGraduation.buy(coin, 100_000 ether, 0, block.timestamp, bob);
        IERC20(coin).approve(address(coinGraduation), got);
        coinGraduation.sell(coin, got / 2, 0, block.timestamp, bob);
        vm.stopPrank();
    }
}
