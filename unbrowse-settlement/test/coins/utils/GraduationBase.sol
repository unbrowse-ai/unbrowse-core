// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinMath} from "../../../src/coins/CoinMath.sol";
import {CoinGraduation} from "../../../src/coins/CoinGraduation.sol";
import {CoinInitGuardHook} from "../../../src/coins/CoinInitGuardHook.sol";
import {CoinState, ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../../src/coins/ICoins.sol";
import {MockSettlement} from "./CoinsMocks.sol";
import {CallbackAttacker, GradStakesMock, HookedUNB, PoolActor} from "./GraduationMocks.sol";

/// @notice Deploys the curve and graduation against a real v4-core PoolManager (vendored under `lib/v4-core`, BUSL-1.1
///         core built for tests only), in the order a deploy script must follow:
///         1. the PoolManager (on a live network: Arc's, from the environment),
///         2. the stakes contract (here a mock that pulls fees as `CoinStakes` does),
///         3. `RouteCoins`, naming as its graduation the address the next deployment from this deployer will get,
///         4. the hook salt, mined for that address as deployer and the hook's init code over the PoolManager,
///         5. `CoinGraduation` at that address, which deploys the hook at the salt and checks the wiring.
abstract contract GraduationBase is Test {
    using StateLibrary for IPoolManager;

    // `protocol/params.toml [route_coin]`, in base units and seconds.
    uint256 internal constant SUPPLY = 1_000_000_000 ether;
    uint256 internal constant CURVE_SHARE_BPS = 7800;
    uint256 internal constant VIRTUAL_UNB = 30_000_000 ether;
    uint256 internal constant TRADE_FEE_BPS = 100;
    uint256 internal constant SNIPE_START_BPS = 5000;
    uint256 internal constant SNIPE_WINDOW = 5 minutes;
    /// @dev The pool's LP fee (1%, v4's 1% tier, the model's `POOL_FEE`) and its tick spacing.
    uint24 internal constant LP_FEE = 10_000;
    int24 internal constant TICK_SPACING = 200;
    uint256 internal constant OBSERVE_STEP_BPS = 100;
    /// @dev The recommended `GRADUATION_GAS` (`test_gas_of_graduation_measured_cold`).
    uint256 internal constant GRADUATION_GAS = 700_000;

    /// @dev v4-core's PoolManager, built by `FOUNDRY_PROFILE=v4 forge build` (it pins solc 0.8.26).
    string internal constant POOL_MANAGER_ARTIFACT = "out/v4/PoolManager.sol/PoolManager.json";

    bytes32 internal constant ENTRY = keccak256(abi.encodePacked("unbrowse/content/", "bafy-entry-one"));
    bytes32 internal constant ENTRY2 = keccak256(abi.encodePacked("unbrowse/content/", "bafy-entry-two"));

    IPoolManager internal manager;
    IERC20 internal unb;
    bool internal hookedUnb;
    MockSettlement internal settlement;
    GradStakesMock internal stakes;
    RouteCoins internal rc;
    CoinGraduation internal grad;
    PoolActor internal actor;
    uint256 internal graduationGas = GRADUATION_GAS;
    uint24 internal lpFee = LP_FEE;
    int24 internal tickSpacing = TICK_SPACING;

    address internal lister = makeAddr("lister");
    address internal lister2 = makeAddr("lister2");
    address internal bounties = makeAddr("bounties");
    address internal platform = makeAddr("platform");
    address internal alice = makeAddr("alice");
    address internal bob = makeAddr("bob");
    address internal stranger = makeAddr("stranger");

    function setUp() public virtual {
        vm.warp(1_800_000_000);
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, false);
    }

    function _deploy(uint256 supply, uint256 curveShareBps, uint256 virtualUnb, bool hooked) internal {
        manager = IPoolManager(deployCode(POOL_MANAGER_ARTIFACT, abi.encode(address(this))));
        hookedUnb = hooked;
        unb = hooked ? IERC20(address(new HookedUNB())) : IERC20(address(new UNB()));
        settlement = new MockSettlement();
        address predicted = _freshStakes();
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(address(settlement)),
                bounties: bounties,
                feeRecipient: platform,
                graduation: ICoinGraduation(predicted),
                graduationGas: graduationGas,
                supply: supply,
                curveShareBps: curveShareBps,
                virtualUnb: virtualUnb,
                tradeFeeBps: TRADE_FEE_BPS,
                snipeStartBps: SNIPE_START_BPS,
                snipeWindow: SNIPE_WINDOW
            })
        );
        grad = new CoinGraduation(_gradConfig(_mineHookSalt(predicted, address(manager))));
        assertEq(address(grad), predicted, "graduation at the address RouteCoins names");
        stakes.wire(address(grad), address(unb));
        actor = new PoolActor(manager);
        settlement.setEntry(ENTRY, lister, true);
        settlement.setEntry(ENTRY2, lister2, true);
        for (uint256 i; i < 6; ++i) {
            address who = [lister, lister2, bounties, alice, bob, stranger][i];
            vm.startPrank(who);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(grad), type(uint256).max);
            vm.stopPrank();
        }
    }

    /// @dev A stakes mock naming the RouteCoins and graduation the next two creates make (top-level calls bump the
    ///      test contract's nonce, so nothing may be called between them). Returns the graduation's address.
    function _freshStakes() internal returns (address graduationAt) {
        return _freshStakes(address(0), address(0));
    }

    /// @dev `_freshStakes`, but the mock names `otherGraduation` or `otherCoins` instead wherever one is non-zero.
    function _freshStakes(address otherGraduation, address otherCoins) internal returns (address graduationAt) {
        uint256 n = vm.getNonce(address(this));
        graduationAt = vm.computeCreateAddress(address(this), n + 2);
        address coinsAt = vm.computeCreateAddress(address(this), n + 1);
        stakes = new GradStakesMock(
            otherGraduation == address(0) ? graduationAt : otherGraduation,
            otherCoins == address(0) ? coinsAt : otherCoins
        );
    }

    function _gradConfig(bytes32 salt) internal view returns (CoinGraduation.Config memory) {
        return CoinGraduation.Config({
            poolManager: manager,
            routeCoins: rc,
            stakes: ICoinStakes(address(stakes)),
            lpFee: lpFee,
            tickSpacing: tickSpacing,
            observeStepBps: OBSERVE_STEP_BPS,
            hookSalt: salt
        });
    }

    /// @dev The first salt at which `deployer` CREATE2-deploys `CoinInitGuardHook(manager_)` to an address whose 14
    ///      permission bits are exactly `beforeInitialize`. About 2^14 tries on average.
    function _mineHookSalt(address deployer, address manager_) internal pure returns (bytes32 salt) {
        bytes32 initHash = keccak256(abi.encodePacked(type(CoinInitGuardHook).creationCode, abi.encode(manager_)));
        assembly ("memory-safe") {
            let ptr := mload(0x40)
            mstore8(ptr, 0xff)
            mstore(add(ptr, 0x01), shl(96, deployer))
            mstore(add(ptr, 0x35), initHash)
            for { let i := 0 } 1 { i := add(i, 1) } {
                mstore(add(ptr, 0x15), i)
                if eq(and(keccak256(ptr, 0x55), 0x3fff), 0x2000) {
                    salt := i
                    break
                }
            }
        }
    }

    // ─────────────────────────────────────────────────────────────── time

    function _now() internal view returns (uint256) {
        return vm.getBlockTimestamp();
    }

    /// @dev Time passes a block a second (at least one), as on a chain: the fetch's settled price is block-based.
    function _warpBy(uint256 dt) internal {
        vm.warp(_now() + dt);
        vm.roll(block.number + (dt == 0 ? 1 : dt));
    }

    // ─────────────────────────────────────────────────────────────── money

    function _fund(address who, uint256 amount) internal {
        if (hookedUnb) HookedUNB(address(unb)).mint(who, amount);
        else UNB(address(unb)).faucet(who, amount);
    }

    // ─────────────────────────────────────────────────────────────── the curve

    function _launch(address who, bytes32 entryId, uint256 unbIn) internal returns (address coin, uint256 out) {
        _fund(who, unbIn);
        vm.prank(who);
        (coin, out) = rc.launch(entryId, unbIn, 0, _now(), who);
    }

    function _buyCurve(address who, address coin, uint256 unbIn) internal returns (uint256 out) {
        _fund(who, unbIn);
        vm.prank(who);
        out = rc.buy(coin, unbIn, 0, _now(), who);
    }

    function _sellCurve(address who, address coin, uint256 coinsIn) internal returns (uint256 out) {
        vm.startPrank(who);
        IERC20(coin).approve(address(rc), coinsIn);
        out = rc.sell(coin, coinsIn, 0, _now(), who);
        vm.stopPrank();
    }

    /// @dev The UNB that buys every coin left for sale now (fee and tax included), exactly.
    function _fillAmount(address coin) internal view returns (uint256) {
        (,,, uint256 c) = rc.curveOf(coin);
        return rc.quoteUnbForCoins(coin, c - rc.HELD());
    }

    /// @dev Buys the curve out (graduation runs inside that buy) and returns the coins bought.
    function _fill(address who, address coin) internal returns (uint256 out) {
        out = _buyCurve(who, coin, _fillAmount(coin) + 1 ether);
    }

    /// @dev Buys the curve out from inside another contract's PoolManager unlock, where graduation can't run (v4 allows
    ///      one unlock at a time): the coin is left `SoldOut`, for a test that graduates it separately. (Every
    ///      `GRADUATION_GAS` RouteCoins accepts covers graduation, so starving it is no longer a way to do this.)
    function _fillSoldOut(address coin) internal returns (address buyer) {
        uint256 amount = _fillAmount(coin) + 1 ether;
        CallbackAttacker inside = new CallbackAttacker(manager);
        buyer = address(inside);
        _fund(buyer, amount);
        vm.prank(buyer);
        unb.approve(address(rc), type(uint256).max);
        inside.viaUnlock(address(rc), abi.encodeCall(RouteCoins.buy, (coin, amount, 0, _now(), buyer)));
        require(inside.hit(), "the filling buy ran");
    }

    /// @dev A coin launched by the lister and bought out by alice ten minutes later, graduated.
    function _graduatedCoin() internal returns (address coin) {
        (coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated), "graduated in the filling buy");
    }

    /// @dev The curve's price as its last coin sells: its effective reserves at sold-out.
    function _curveLastPrice(uint256 unbReserve, uint256 coinReserve) internal view returns (uint256) {
        return CoinMath.price(unbReserve + rc.VIRTUAL_UNB(), coinReserve + rc.VIRTUAL_COINS());
    }

    // ─────────────────────────────────────────────────────────────── the pool

    function _poolBuy(address who, address coin, uint256 unbIn) internal returns (uint256 out) {
        _fund(who, unbIn);
        vm.prank(who);
        out = grad.buy(coin, unbIn, 0, _now(), who);
    }

    function _poolSell(address who, address coin, uint256 coinsIn) internal returns (uint256 out) {
        vm.startPrank(who);
        IERC20(coin).approve(address(grad), coinsIn);
        out = grad.sell(coin, coinsIn, 0, _now(), who);
        vm.stopPrank();
    }

    function _key(address coin) internal view returns (PoolKey memory) {
        return grad.keyOf(coin);
    }

    function _sqrtPrice(address coin) internal view returns (uint160 sqrtP) {
        (sqrtP,,,) = manager.getSlot0(grad.poolIdOf(coin));
    }

    function _poolLiquidity(address coin) internal view returns (uint128) {
        return manager.getLiquidity(grad.poolIdOf(coin));
    }

    /// @dev Funds the pool actor (any other router or LP) with both tokens.
    function _fundActor(address coin, uint256 unbAmount, uint256 coinAmount) internal {
        _fund(address(actor), unbAmount);
        if (coinAmount != 0) {
            vm.prank(alice);
            IERC20(coin).transfer(address(actor), coinAmount);
        }
    }
}
