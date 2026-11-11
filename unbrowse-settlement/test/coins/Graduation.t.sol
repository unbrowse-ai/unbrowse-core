// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {PoolId, PoolIdLibrary} from "@uniswap/v4-core/src/types/PoolId.sol";
import {Currency} from "@uniswap/v4-core/src/types/Currency.sol";
import {TickMath} from "@uniswap/v4-core/src/libraries/TickMath.sol";
import {FullMath} from "@uniswap/v4-core/src/libraries/FullMath.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {CustomRevert} from "@uniswap/v4-core/src/libraries/CustomRevert.sol";
import {Hooks} from "@uniswap/v4-core/src/libraries/Hooks.sol";
// BUSL-1.1, tests only: v4's own per-tick cap and position key, to check CoinGraduation's rebuilds of them.
import {Pool} from "@uniswap/v4-core/src/libraries/Pool.sol";
import {Position} from "@uniswap/v4-core/src/libraries/Position.sol";
import {ClankMigrationMath} from "../../lib/clank/contracts/libraries/ClankMigrationMath.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {ICoinGraduationPool} from "../../src/coins/ICoins.sol";
import {CoinInitGuardHook} from "../../src/coins/CoinInitGuardHook.sol";
import {CoinState, ICoinGraduation, ICoinSettlement, ICoinStakes, IRouteCoins} from "../../src/coins/ICoins.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";
import {CallbackAttacker, GradStakesMock, HookedUNB} from "./utils/GraduationMocks.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";

/// @notice `CoinGraduation` and `CoinInitGuardHook` against a real v4-core PoolManager, at the spec's numbers
///         (`protocol/params.toml [route_coin]`; the pool's fee 1% at spacing 200).
contract GraduationTest is GraduationBase {
    using StateLibrary for IPoolManager;
    using PoolIdLibrary for PoolKey;

    // ─────────────────────────────────────────────────────────────── wiring

    function test_the_deployment_wires_curve_hook_stakes_and_pool_manager() public view {
        assertEq(address(rc.GRADUATION()), address(grad));
        assertEq(grad.ROUTE_COINS(), address(rc));
        assertEq(grad.UNB(), address(unb));
        assertEq(address(grad.STAKES()), address(stakes));
        assertEq(address(grad.POOL_MANAGER()), address(manager));
        assertEq(grad.VIRTUAL_UNB(), rc.VIRTUAL_UNB());
        assertEq(grad.VIRTUAL_COINS(), rc.VIRTUAL_COINS());
        assertEq(grad.LP_FEE(), 10_000);
        assertEq(grad.TICK_SPACING(), 200);
        assertEq(grad.TICK_LOWER(), TickMath.minUsableTick(200));
        assertEq(grad.TICK_UPPER(), TickMath.maxUsableTick(200));
        CoinInitGuardHook hook = grad.HOOK();
        assertEq(uint160(address(hook)) & Hooks.ALL_HOOK_MASK, Hooks.BEFORE_INITIALIZE_FLAG, "one permission bit");
        assertEq(hook.FLAGS(), Hooks.BEFORE_INITIALIZE_FLAG);
        assertEq(hook.GRADUATION(), address(grad));
        assertEq(hook.POOL_MANAGER(), address(manager));
        assertEq(grad.MAX_LIQUIDITY_PER_TICK(), Pool.tickSpacingToMaxLiquidityPerTick(200));
    }

    /// @notice The per-tick cap rebuilt outside v4's BUSL `Pool.sol` equals v4's at every spacing tried.
    function test_the_per_tick_cap_is_v4s_at_other_spacings() public {
        int24[4] memory spacings = [int24(1), 60, 16_384, 32_767];
        for (uint256 i; i < spacings.length; ++i) {
            tickSpacing = spacings[i];
            _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, false);
            assertEq(grad.MAX_LIQUIDITY_PER_TICK(), Pool.tickSpacingToMaxLiquidityPerTick(spacings[i]));
        }
    }

    /// @notice Graduation reads the PoolManager through its own `extsload` readers (v4's `StateLibrary` imports BUSL
    ///         code); they agree with v4's library on a pool with another LP's ticks and traded both ways.
    function test_graduations_pool_reads_agree_with_v4s_state_library() public {
        address coin = _graduatedCoin();
        PoolKey memory key = _key(coin);
        _fund(address(actor), 50_000_000 ether);
        vm.prank(alice);
        IERC20(coin).transfer(address(actor), 50_000_000 ether);
        (, int24 tick,,) = manager.getSlot0(key.toId());
        int24 lo = (tick / 200 - 5) * 200;
        actor.modify(key, lo, lo + 2000, 1e24, bytes32(0));
        _poolBuy(bob, coin, 1_000_000 ether);
        _poolSell(bob, coin, IERC20(coin).balanceOf(bob) / 3);

        assertEq(
            grad.positionId(), Position.calculatePositionKey(address(grad), grad.TICK_LOWER(), grad.TICK_UPPER(), 0)
        );
        (uint128 l,) = grad.seededOf(coin);
        assertEq(grad.liquidityOf(coin), manager.getPositionLiquidity(key.toId(), grad.positionId()));
        assertEq(grad.liquidityOf(coin), l);
        (uint160 sp,,,) = manager.getSlot0(key.toId());
        uint256 expected = coin < address(unb)
            ? FullMath.mulDiv(FullMath.mulDiv(sp, sp, 1 << 96), 1e18, 1 << 96)
            : FullMath.mulDiv(FullMath.mulDiv(1e18, 1 << 96, sp), 1 << 96, sp);
        assertEq(grad.priceOf(coin), expected);
        // The quote reads slot0, the active liquidity, the bitmap and the other LP's ticks: it matches the swap.
        uint256 q = grad.quoteBuy(coin, 20_000_000 ether);
        assertEq(_poolBuy(bob, coin, 20_000_000 ether), q);
    }

    // ─────────────────────────────────────────────────────────────── seeding

    function test_seed_happy_path_at_the_spec_numbers() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        uint256 managerUnb = unb.balanceOf(address(manager));
        (uint256 u, uint256 h) = _fillRecording(coin);

        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated), "graduated in the filling buy");
        assertEq(h, rc.HELD(), "the held-back coins");
        (uint256 tu, uint256 th) = grad.terminalReserves();
        assertApproxEqAbs(u, tu, 2, "the curve sold out at the deployment's terminal reserves");
        assertEq(th, h);

        (uint128 liquidity, uint64 seededAt) = grad.seededOf(coin);
        assertGt(liquidity, 0);
        assertEq(seededAt, _now());
        assertEq(grad.liquidityOf(coin), liquidity, "the PoolManager holds the position for graduation");
        assertEq(_poolLiquidity(coin), liquidity, "the only liquidity in range");

        // Everything sent went into the position, but for rounding dust that stays with graduation, nobody's.
        uint256 unbIn = unb.balanceOf(address(manager)) - managerUnb;
        uint256 coinsIn = IERC20(coin).balanceOf(address(manager));
        uint256 unbDust = unb.balanceOf(address(grad));
        uint256 coinDust = IERC20(coin).balanceOf(address(grad));
        assertEq(unbIn + unbDust, u);
        assertEq(coinsIn + coinDust, h);
        assertLe(unbDust, u / 1e15, "UNB dust under 1e-15 of the seed");
        assertLe(coinDust, h / 1e15, "coin dust under 1e-15 of the seed");

        // The curve is empty and the supply is where it should be.
        (,, uint256 cu, uint256 cc) = rc.curveOf(coin);
        assertEq(cu + cc, 0);
        assertEq(IERC20(coin).balanceOf(lister) + IERC20(coin).balanceOf(alice) + coinsIn + coinDust, rc.SUPPLY());
    }

    /// @notice Brief: "migration price: no arbitrage gap between the curve's last price and the pool's first". The
    ///         pool opens at the curve's effective reserves at sold-out, to the last unit of the 1e18-scaled price, and
    ///         its first unit costs what the curve's last did.
    function test_the_pools_first_price_is_the_curves_last() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        (uint256 u, uint256 h) = _fillRecording(coin);
        uint256 curveLast = _curveLastPrice(u, h);
        assertApproxEqAbs(grad.priceOf(coin), curveLast, 1, "the pool's first price is the curve's last");
        assertEq(rc.priceOf(coin), grad.priceOf(coin), "RouteCoins reads the pool once graduated");

        // In square-root form, exactly Clank's migration price of the effective reserves.
        (uint256 a0, uint256 a1) = coin < address(unb)
            ? (h + rc.VIRTUAL_COINS(), u + rc.VIRTUAL_UNB())
            : (u + rc.VIRTUAL_UNB(), h + rc.VIRTUAL_COINS());
        assertEq(_sqrtPrice(coin), ClankMigrationMath.sqrtPriceX96(a0, a1));

        // The first small buy in the pool pays the curve's last price plus the pool's 1% fee, as a last small buy on
        // the curve paid it plus the curve's 1% fee.
        uint256 unbIn = 1 ether;
        uint256 coinsOut = grad.quoteBuy(coin, unbIn);
        uint256 paid = unbIn * 1e18 / coinsOut;
        assertApproxEqRel(paid, curveLast * 100 / 99, 1e12, "pool marginal price = curve's last, plus fee");
    }

    function test_only_route_coins_seeds_and_only_once() public {
        address coin = _graduatedCoin();
        vm.prank(stranger);
        vm.expectRevert(CoinGraduation.NotRouteCoins.selector);
        grad.seed(coin, 1 ether, 1 ether);
        vm.prank(address(rc));
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.AlreadySeeded.selector, coin));
        grad.seed(coin, 1 ether, 1 ether);
        // RouteCoins naming amounts it did not send is refused on the balance.
        (address coin2,) = _launch(lister2, ENTRY2, 1_000 ether);
        uint256 held = unb.balanceOf(address(grad));
        vm.prank(address(rc));
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotReceived.selector, address(unb), held + 1, held));
        grad.seed(coin2, held + 1, 1);
    }

    // ─────────────────────────────────────────────────────────────── the init guard (brief Part 3 item 6)

    function test_nobody_but_graduation_opens_a_coins_pool_and_graduation_then_succeeds() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        uint160 wrong = TickMath.getSqrtPriceAtTick(0); // one coin per UNB: ten times too dear
        CoinInitGuardHook hook = grad.HOOK();

        PoolKey memory key = grad.keyOf(coin);
        vm.prank(stranger);
        vm.expectRevert(_wrapped(address(hook), stranger));
        manager.initialize(key, wrong);

        // The key of a coin not yet launched, and any other key that names the hook: another fee, spacing or pair.
        PoolKey memory next = grad.keyOf(rc.predict(ENTRY2));
        vm.prank(stranger);
        vm.expectRevert(_wrapped(address(hook), stranger));
        manager.initialize(next, wrong);
        PoolKey memory other = PoolKey(key.currency0, key.currency1, 3000, 60, IHooks(address(hook)));
        vm.prank(stranger);
        vm.expectRevert(_wrapped(address(hook), stranger));
        manager.initialize(other, wrong);
        PoolKey memory otherPair =
            PoolKey(Currency.wrap(address(0x1)), Currency.wrap(address(0x2)), 10_000, 200, IHooks(address(hook)));
        vm.expectRevert(_wrapped(address(hook), address(this)));
        manager.initialize(otherPair, wrong);

        _warpBy(10 minutes);
        (uint256 u, uint256 h) = _fillRecording(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertApproxEqAbs(grad.priceOf(coin), _curveLastPrice(u, h), 1);
    }

    function test_the_hook_answers_only_the_pool_manager_has_one_entry_point_and_holds_nothing() public {
        CoinInitGuardHook hook = grad.HOOK();
        PoolKey memory key = grad.keyOf(rc.predict(ENTRY));
        vm.expectRevert(CoinInitGuardHook.NotPoolManager.selector);
        hook.beforeInitialize(address(grad), key, 1);
        vm.prank(address(manager));
        vm.expectRevert(abi.encodeWithSelector(CoinInitGuardHook.NotGraduation.selector, stranger));
        hook.beforeInitialize(stranger, key, 1);
        vm.prank(address(manager));
        assertEq(hook.beforeInitialize(address(grad), key, 1), IHooks.beforeInitialize.selector);

        // No payable path, no fallback, no other hook function: the PoolManager never calls them (the address has no
        // other permission bit), and any call to them reverts.
        vm.deal(stranger, 1 ether);
        vm.prank(stranger);
        (bool ok,) = address(hook).call{value: 1}("");
        assertFalse(ok, "no ETH");
        bytes4[9] memory others = [
            IHooks.afterInitialize.selector,
            IHooks.beforeAddLiquidity.selector,
            IHooks.afterAddLiquidity.selector,
            IHooks.beforeRemoveLiquidity.selector,
            IHooks.afterRemoveLiquidity.selector,
            IHooks.beforeSwap.selector,
            IHooks.afterSwap.selector,
            IHooks.beforeDonate.selector,
            IHooks.afterDonate.selector
        ];
        for (uint256 i; i < others.length; ++i) {
            vm.prank(address(manager));
            (ok,) = address(hook).call(abi.encodePacked(others[i], new bytes(512)));
            assertFalse(ok, "no other hook entry point");
        }
    }

    /// @notice A pool for the same pair under another key (no hook, another fee or spacing) is anyone's to open, at any
    ///         price, with any liquidity. It is another pool: graduation never reads or touches it.
    function test_a_sibling_pool_neither_blocks_nor_captures_graduation() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        PoolKey memory ours = grad.keyOf(coin);
        PoolKey memory s1 = PoolKey(ours.currency0, ours.currency1, 10_000, 200, IHooks(address(0)));
        PoolKey memory s2 = PoolKey(ours.currency0, ours.currency1, 3000, 60, IHooks(address(0)));
        uint160 wrong1 = TickMath.getSqrtPriceAtTick(23_000);
        uint160 wrong2 = TickMath.getSqrtPriceAtTick(-23_000);
        vm.startPrank(stranger);
        manager.initialize(s1, wrong1);
        manager.initialize(s2, wrong2);
        vm.stopPrank();
        // Liquidity in the sibling, from coins bought on the curve.
        vm.prank(lister);
        IERC20(coin).transfer(address(actor), 10_000_000 ether);
        _fund(address(actor), 10_000_000 ether);
        actor.modify(s1, TickMath.minUsableTick(200), TickMath.maxUsableTick(200), 1e24, bytes32(0));

        _warpBy(10 minutes);
        (uint256 u, uint256 h) = _fillRecording(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertTrue(PoolId.unwrap(ours.toId()) != PoolId.unwrap(s1.toId()));
        assertApproxEqAbs(grad.priceOf(coin), _curveLastPrice(u, h), 1, "our pool at the curve's price");
        (uint160 p1,,,) = manager.getSlot0(s1.toId());
        assertEq(p1, wrong1, "the sibling untouched");
        (uint128 l,) = grad.seededOf(coin);
        assertEq(manager.getLiquidity(ours.toId()), l, "only graduation's liquidity in our pool");
    }

    // ─────────────────────────────────────────────────────────────── donations (brief Part 3 item 7)

    function test_donations_before_seeding_change_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        uint256 snap = vm.snapshotState();
        _fill(alice, coin);
        (uint128 l0,) = grad.seededOf(coin);
        uint160 p0 = _sqrtPrice(coin);
        vm.revertToState(snap);

        _fund(stranger, 2_000_000 ether);
        vm.startPrank(stranger);
        unb.transfer(address(grad), 1_000_000 ether);
        unb.transfer(address(manager), 1_000_000 ether);
        vm.stopPrank();
        vm.startPrank(lister);
        IERC20(coin).transfer(address(grad), 5_000_000 ether);
        IERC20(coin).transfer(address(manager), 5_000_000 ether);
        vm.stopPrank();

        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        (uint128 l1,) = grad.seededOf(coin);
        assertEq(l1, l0, "same liquidity");
        assertEq(_sqrtPrice(coin), p0, "same price");

        // The donations are nobody's: none of them reaches the stakers with the fees.
        _poolBuy(bob, coin, 10_000 ether);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertLe(stakes.gotUnb(coin), 100 ether, "fees only: 1% of the buy");
        assertGe(stakes.gotUnb(coin), 99.99 ether);
        assertEq(stakes.gotCoins(coin), 0);
        assertGe(unb.balanceOf(address(grad)), 1_000_000 ether, "the UNB donation stays put");
        assertGe(IERC20(coin).balanceOf(address(grad)), 5_000_000 ether, "the coin donation stays put");
    }

    // ─────────────────────────────────────────────────────────────── the lock (brief Part 3 item 9)

    function test_the_locked_position_cannot_be_drawn_through_the_pool_manager() public {
        address coin = _graduatedCoin();
        (uint128 l,) = grad.seededOf(coin);
        PoolKey memory key = _key(coin);
        (int24 lo, int24 hi) = (grad.TICK_LOWER(), grad.TICK_UPPER());
        // Removing liquidity at graduation's range and salt removes the caller's own (empty) position, never graduation's.
        vm.expectRevert();
        actor.modify(key, lo, hi, -int256(uint256(l)), bytes32(0));
        vm.expectRevert();
        actor.modify(key, lo, hi, -1, bytes32(0));
        // Graduation's callback answers only the PoolManager...
        bytes memory data = abi.encode(uint8(0), coin, stranger, stranger, uint256(l));
        vm.prank(stranger);
        vm.expectRevert(CoinGraduation.NotPoolManager.selector);
        grad.unlockCallback(data);
        // ...and only while graduation's own unlock runs: the PoolManager calling back outside it, even with
        // graduation impersonated as the unlocker, is refused.
        vm.prank(address(manager));
        vm.expectRevert(CoinGraduation.NotUnlocking.selector);
        grad.unlockCallback(data);
        bytes memory steal = abi.encode(uint8(2), coin, alice, stranger, uint256(1 ether));
        vm.prank(address(grad));
        vm.expectRevert(CoinGraduation.NotUnlocking.selector);
        manager.unlock(steal);
        assertEq(grad.liquidityOf(coin), l);
        assertEq(_poolLiquidity(coin), l);
    }

    // ─────────────────────────────────────────────────────────────── fees go to stakers, pulled

    function test_a_stranger_collects_fees_for_the_stakers_only() public {
        address coin = _graduatedCoin();
        uint256 platformFees = rc.feesOf(platform);
        uint256 got = _poolBuy(bob, coin, 100_000 ether);
        _poolSell(bob, coin, got / 2);

        uint256 strangerUnb = unb.balanceOf(stranger);
        vm.prank(stranger);
        grad.collectFees(coin);
        // The position is the pool's only liquidity, so it earned the 1% of each trade's input.
        assertApproxEqRel(stakes.gotUnb(coin), 1000 ether, 1e12, "1% of the buy, in UNB");
        assertApproxEqRel(stakes.gotCoins(coin), got / 2 / 100, 1e12, "1% of the sale, in coins");
        assertEq(unb.balanceOf(stranger), strangerUnb, "the caller gets nothing");
        assertEq(IERC20(coin).balanceOf(stranger), 0);
        assertEq(rc.feesOf(platform), platformFees, "pool trades pay the platform nothing");
        (uint256 pu, uint256 pc) = grad.parkedOf(coin);
        assertEq(pu + pc, 0);
        assertEq(unb.allowance(address(grad), address(stakes)), 0, "no allowance left behind");

        uint256 before = stakes.gotUnb(coin);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertEq(stakes.gotUnb(coin), before, "nothing collected twice");
        assertEq(grad.liquidityOf(coin), _seeded(coin), "collection leaves the principal");
    }

    function test_a_failing_stakes_contract_never_blocks_collection_or_loses_a_fee() public {
        address coin = _graduatedCoin();
        GradStakesMock.Mode[4] memory modes = [
            GradStakesMock.Mode.Revert,
            GradStakesMock.Mode.PullNothing,
            GradStakesMock.Mode.PullHalf,
            GradStakesMock.Mode.Reenter
        ];
        for (uint256 i; i < modes.length; ++i) {
            stakes.setMode(modes[i]);
            _poolBuy(bob, coin, 10_000 ether);
            vm.prank(stranger);
            grad.collectFees(coin); // never reverts
        }
        assertFalse(stakes.reentered(), "collection can't be re-entered");
        (uint256 parkedUnb,) = grad.parkedOf(coin);
        assertGt(parkedUnb, 0, "held for the stakers");
        // A stakes contract that burns all the gas it is given: still collected, and held.
        stakes.setMode(GradStakesMock.Mode.Spin);
        _poolBuy(bob, coin, 10_000 ether);
        vm.prank(stranger);
        grad.collectFees{gas: 20_000_000}(coin);
        (uint256 parkedUnb2,) = grad.parkedOf(coin);
        assertGt(parkedUnb2, parkedUnb);

        // Once it works again, the next collection pays everything that waited.
        stakes.setMode(GradStakesMock.Mode.Ok);
        uint256 paidBefore = stakes.gotUnb(coin);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertEq(stakes.gotUnb(coin) - paidBefore, parkedUnb2, "every held fee paid");
        (uint256 pu, uint256 pc) = grad.parkedOf(coin);
        assertEq(pu + pc, 0);
        assertApproxEqRel(stakes.gotUnb(coin), 500 ether, 1e12, "five buys of 10,000 earned 1% each");
        assertEq(grad.liquidityOf(coin), _seeded(coin));
    }

    /// @notice End to end with the real `CoinStakes`: it is deployed between `RouteCoins` and graduation (it reads
    ///         `RouteCoins.GRADUATION()` in its constructor), and collection hands it the pool's fees, which it pulls.
    ///         With nobody staked and checked yet they wait in it, as the model's `collect` holds them.
    function test_fees_reach_the_real_coin_stakes_which_pulls_them() public {
        IERC20 usdc = IERC20(address(new HookedUNB()));
        address predicted = vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 2);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(address(settlement)),
                bounties: bounties,
                feeRecipient: platform,
                graduation: ICoinGraduation(predicted),
                graduationGas: GRADUATION_GAS,
                supply: SUPPLY,
                curveShareBps: CURVE_SHARE_BPS,
                virtualUnb: VIRTUAL_UNB,
                tradeFeeBps: TRADE_FEE_BPS,
                snipeStartBps: SNIPE_START_BPS,
                snipeWindow: SNIPE_WINDOW
            })
        );
        CoinStakes real = new CoinStakes(rc, usdc, ICoinSettlement(address(settlement)), makeAddr("fetch"), 1 days);
        CoinGraduation.Config memory cfg = _gradConfig(_mineHookSalt(predicted, address(manager)));
        cfg.stakes = ICoinStakes(address(real));
        grad = new CoinGraduation(cfg);
        assertEq(address(grad), predicted);
        assertEq(real.GRADUATION(), address(grad));
        for (uint256 i; i < 3; ++i) {
            address who = [lister, alice, bob][i];
            vm.startPrank(who);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(grad), type(uint256).max);
            vm.stopPrank();
        }

        address coin = _graduatedCoin();
        uint256 got = _poolBuy(bob, coin, 100_000 ether);
        _poolSell(bob, coin, got / 2);
        vm.prank(stranger);
        grad.collectFees(coin);
        assertApproxEqRel(unb.balanceOf(address(real)), 1000 ether, 1e12, "1% of the buy, pulled by CoinStakes");
        assertApproxEqRel(IERC20(coin).balanceOf(address(real)), got / 200, 1e12, "1% of the sale");
        (uint256 pu, uint256 pc) = grad.parkedOf(coin);
        assertEq(pu + pc, 0, "nothing held back");
        assertEq(unb.allowance(address(grad), address(real)), 0);
    }

    // ─────────────────────────────────────────────────────────────── trading a graduated coin

    function test_pool_trades_pay_their_quote_and_honour_the_minimum_and_the_deadline() public {
        address coin = _graduatedCoin();
        uint256 unbIn = 10_000 ether;
        uint256 q = grad.quoteBuy(coin, unbIn);
        _fund(bob, unbIn);
        vm.startPrank(bob);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.Slippage.selector, q, q + 1));
        grad.buy(coin, unbIn, q + 1, _now(), bob);
        vm.expectRevert(CoinGraduation.PastDeadline.selector);
        grad.buy(coin, unbIn, 0, _now() - 1, bob);
        uint256 out = grad.buy(coin, unbIn, q, _now(), bob);
        vm.stopPrank();
        assertEq(out, q, "a buy pays its quote");
        assertEq(IERC20(coin).balanceOf(bob), out);

        uint256 qs = grad.quoteSell(coin, out);
        vm.startPrank(bob);
        IERC20(coin).approve(address(grad), out);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.Slippage.selector, qs, qs + 1));
        grad.sell(coin, out, qs + 1, _now(), bob);
        vm.expectRevert(CoinGraduation.PastDeadline.selector);
        grad.sell(coin, out, 0, _now() - 1, bob);
        uint256 back = grad.sell(coin, out, qs, _now(), bob);
        vm.stopPrank();
        assertEq(back, qs, "a sale pays its quote");
        assertLt(back, unbIn, "a round trip pays the fee twice");
        assertEq(unb.balanceOf(bob), back);
    }

    function test_pool_trades_refuse_bad_arguments_and_unknown_coins() public {
        address coin = _graduatedCoin();
        (address trading,) = _launch(lister2, ENTRY2, 1000 ether);
        _fund(bob, 1 ether);
        vm.startPrank(bob);
        vm.expectRevert(CoinGraduation.ZeroAmount.selector);
        grad.buy(coin, 0, 0, _now(), bob);
        vm.expectRevert(CoinGraduation.ZeroAddress.selector);
        grad.buy(coin, 1 ether, 0, _now(), address(0));
        uint256 tooMuch = uint256(uint128(type(int128).max)) + 1;
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.AmountTooLarge.selector, tooMuch));
        grad.buy(coin, tooMuch, 0, _now(), bob);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotSeeded.selector, address(unb)));
        grad.buy(address(unb), 1 ether, 0, _now(), bob);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotSeeded.selector, trading));
        grad.sell(trading, 1, 0, _now(), bob);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotSeeded.selector, trading));
        grad.collectFees(trading);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotSeeded.selector, trading));
        grad.poke(trading);
        vm.stopPrank();
        assertEq(grad.quoteBuy(trading, 1 ether), 0);
        assertEq(grad.priceOf(trading), 0);
        assertEq(grad.observe(trading), 0);
    }

    function test_nothing_stays_with_graduation_after_a_trade() public {
        address coin = _graduatedCoin();
        uint256 u0 = unb.balanceOf(address(grad));
        uint256 c0 = IERC20(coin).balanceOf(address(grad));
        uint256 got = _poolBuy(bob, coin, 50_000 ether);
        _poolSell(bob, coin, got);
        assertEq(unb.balanceOf(address(grad)), u0);
        assertEq(IERC20(coin).balanceOf(address(grad)), c0);
    }

    // ─────────────────────────────────────────────────────────────── the price record

    function test_observe_starts_at_graduation_and_carries_the_curves_record_on() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _fill(alice, coin);
        uint256 atGraduation = rc.observe(coin);
        assertEq(grad.observe(coin), 0, "the pool's record starts at its seeding");
        uint256 p = grad.priceOf(coin);
        (uint256 cum, uint256 held, uint256 sample, uint64 at) = grad.recordOf(coin);
        assertEq(cum, 0);
        assertEq(held, p);
        assertEq(sample, p);
        assertEq(at, _now());
        _warpBy(1 hours);
        assertEq(grad.observe(coin), p * 1 hours);
        assertEq(rc.observe(coin), atGraduation + p * 1 hours, "RouteCoins carries the curve's record into the pool's");
    }

    /// @notice A price pushed through any other router, sampled, and let go within one block weighs nothing.
    function test_a_price_pushed_and_let_go_weighs_nothing() public {
        address coin = _graduatedCoin();
        PoolKey memory key = _key(coin);
        bool unbIs0 = address(unb) < coin;
        uint256 p = grad.priceOf(coin);
        _warpBy(1 hours);
        grad.poke(coin);

        _fund(address(actor), 10_000_000 ether);
        uint256 coinsBefore = IERC20(coin).balanceOf(address(actor));
        actor.swap(key, unbIs0, -int256(10_000_000 ether)); // push: buy coins with 10M UNB
        assertGt(grad.priceOf(coin), p * 120 / 100, "pushed by more than 20%");
        grad.poke(coin); // the push is sampled
        uint256 bought = IERC20(coin).balanceOf(address(actor)) - coinsBefore;
        actor.swap(key, !unbIs0, -int256(bought)); // and let go in the same block

        _warpBy(1 hours);
        grad.poke(coin);
        // Two hours at about the opening price: the push never counted.
        // (The unwound buy leaves the price about 0.2% up, its fees; the push itself, an hour at +27%, would be +14%.)
        assertApproxEqRel(grad.observe(coin), p * 2 hours, 3e15);
    }

    /// @notice A push held across samples moves the record at most `OBSERVE_STEP_BPS` per sample, and what it shows
    ///         is what it books.
    function test_a_held_push_moves_the_record_one_percent_a_stretch() public {
        address coin = _graduatedCoin();
        PoolKey memory key = _key(coin);
        uint256 p = grad.priceOf(coin);
        _fund(address(actor), 20_000_000 ether);
        actor.swap(key, address(unb) < coin, -int256(20_000_000 ether));
        uint256 pushed = grad.priceOf(coin);
        assertGt(pushed, p * 140 / 100);
        uint256 o0 = grad.observe(coin);
        _warpBy(1 hours);
        grad.poke(coin); // books the first hour at the opening; the opening sample is nearer it than the pushed one
        _warpBy(1 hours);
        grad.poke(coin); // books the second at the opening; two pushed samples: the next hour steps 1% up
        _warpBy(1 hours);
        grad.poke(coin); // books the third 1% up; the next steps 1% more
        uint256 h1 = p + p / 100;
        uint256 h2 = h1 + h1 / 100;
        assertEq(grad.observe(coin) - o0, p * 2 hours + h1 * 1 hours);
        _warpBy(1 hours);
        assertEq(grad.observe(coin) - o0, p * 2 hours + h1 * 1 hours + h2 * 1 hours, "shown as it will be booked");
        grad.poke(coin);
        assertEq(grad.observe(coin) - o0, p * 2 hours + h1 * 1 hours + h2 * 1 hours, "and booked as shown");
    }

    // ─────────────────────────────────────────────────────────────── preflight (brief Part 3 item 8)

    function test_preflight_reads_what_seed_needs() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        (uint256 u, uint256 h) = grad.terminalReserves();
        assertTrue(grad.seedable(coin, u, h), "the terminal reserves seed");
        assertTrue(grad.seedable(rc.predict(ENTRY2), u, h), "for a coin not launched yet too");
        (uint160 sp, uint128 l) = grad.preflight(coin, u, h);
        assertGt(sp, TickMath.MIN_SQRT_PRICE);
        assertGt(l, 0);
        vm.expectRevert(CoinGraduation.ZeroAmount.selector);
        grad.preflight(coin, 0, h);
        assertFalse(grad.seedable(coin, u, 0));
        assertFalse(grad.seedable(address(unb), u, h), "UNB is no coin");
        assertFalse(grad.seedable(address(0), u, h));
        uint256 big = uint256(uint128(type(int128).max));
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.AmountTooLarge.selector, big + 1));
        grad.preflight(coin, big + 1, h);
        vm.expectPartialRevert(CoinGraduation.LiquidityAboveTickCap.selector);
        grad.preflight(coin, big, big);

        _warpBy(10 minutes);
        _fill(alice, coin);
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.PoolInitialised.selector, coin));
        grad.preflight(coin, u, h);
        assertFalse(grad.seedable(coin, u, h));
    }

    // ─────────────────────────────────────────────────────────────── a wrong deployment can't be made

    function test_graduation_refuses_a_deployment_it_could_not_serve() public {
        // RouteCoins names another graduation.
        vm.expectRevert(abi.encodeWithSelector(CoinGraduation.NotWired.selector, address(grad)));
        new CoinGraduation(_gradConfig(bytes32(0)));

        CoinGraduation.Config memory cfg = _freshWiring();
        cfg.lpFee = 1_000_000;
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.BadConfig.selector));
        cfg = _freshWiring();
        cfg.lpFee = 0x800000; // v4's dynamic-fee flag
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.BadConfig.selector));
        cfg = _freshWiring();
        cfg.tickSpacing = 0;
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.BadConfig.selector));
        cfg = _freshWiring();
        cfg.observeStepBps = 0;
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.BadConfig.selector));
        cfg = _freshWiring();
        cfg.poolManager = IPoolManager(stranger);
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.NoCode.selector, stranger));
        cfg = _freshWiring();
        cfg.poolManager = IPoolManager(address(unb)); // code, but no PoolManager
        _expectDeployRevert(cfg, "");
        // A salt that doesn't put the hook on its permission bit.
        cfg = _freshWiring();
        cfg.hookSalt = bytes32(uint256(cfg.hookSalt) + 1);
        _expectDeployRevert(cfg, "");
        // The stakes contract it pays fees to names another graduation, or reads another curve.
        cfg = _freshWiring(stranger, address(0));
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.NotWired.selector, stranger));
        cfg = _freshWiring(address(0), stranger);
        _expectDeployRevert(cfg, abi.encodeWithSelector(CoinGraduation.NotWired.selector, stranger));
        // Wired right, it deploys.
        cfg = _freshWiring();
        assertGt(address(new CoinGraduation(cfg)).code.length, 0);
    }

    /// @notice A deployment whose curves would sell out at reserves no pool can take is refused at construction, so
    ///         no coin of it can ever sell out into a graduation that cannot run.
    function test_graduation_refuses_curve_numbers_that_could_never_seed() public {
        uint256 supply = type(uint128).max;
        manager = IPoolManager(deployCode(POOL_MANAGER_ARTIFACT, abi.encode(address(this))));
        address predicted = _freshStakes();
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(address(settlement)),
                bounties: bounties,
                feeRecipient: platform,
                graduation: ICoinGraduation(predicted),
                graduationGas: GRADUATION_GAS,
                supply: supply,
                curveShareBps: CURVE_SHARE_BPS,
                virtualUnb: type(uint128).max,
                tradeFeeBps: TRADE_FEE_BPS,
                snipeStartBps: SNIPE_START_BPS,
                snipeWindow: SNIPE_WINDOW
            })
        );
        CoinGraduation.Config memory cfg = _gradConfig(_mineHookSalt(predicted, address(manager)));
        vm.expectPartialRevert(CoinGraduation.AmountTooLarge.selector);
        new CoinGraduation(cfg);
    }

    // ─────────────────────────────────────────────────────────────── gas: what GRADUATION_GAS must cover

    /// @notice The gas the filling buy's try (`RouteCoins.graduateFromTrade`) needs, every storage slot cold, found by
    ///         bisection; and `graduate` measured cold. `GRADUATION_GAS` is set at about 1.5× the first.
    function test_gas_of_graduation_measured_cold() public {
        // The coin is left sold out (filled inside another unlock), to measure graduation alone.
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _fillSoldOut(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));

        uint256 lo = 100_000;
        uint256 hi = 3_000_000;
        while (hi - lo > 1000) {
            uint256 mid = (lo + hi) / 2;
            uint256 snap = vm.snapshotState();
            _coolAll(coin);
            vm.prank(address(rc));
            (bool ok,) = address(rc).call{gas: mid}(abi.encodeCall(RouteCoins.graduateFromTrade, (coin)));
            ok = ok && rc.stateOf(coin) == CoinState.Graduated;
            vm.revertToState(snap);
            if (ok) hi = mid;
            else lo = mid;
        }
        emit log_named_uint("least gas graduateFromTrade needs, cold", hi);

        _coolAll(coin);
        uint256 g = gasleft();
        rc.graduate(coin);
        g -= gasleft();
        emit log_named_uint("graduate(coin), cold, as measured from the caller", g);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertGe(GRADUATION_GAS * 2, hi * 3, "GRADUATION_GAS is at least 1.5x the need");
    }

    /// @notice Audit round 2 L-3: the least `GRADUATION_GAS` RouteCoins accepts covers graduation inside a cold filling
    ///         buy, so no deployment within bounds leaves every coin waiting for someone's `graduate`.
    function test_the_least_graduation_gas_routecoins_takes_graduates_a_cold_fill() public {
        graduationGas = rc.MIN_GRADUATION_GAS();
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, false);
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _coolAll(coin);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    /// @notice With `GRADUATION_GAS`, the filling buy graduates in the same transaction.
    function test_the_recommended_graduation_gas_graduates_inside_the_filling_buy() public {
        assertEq(rc.GRADUATION_GAS(), GRADUATION_GAS);
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _coolAll(coin);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    /// @notice A filling buy made from inside another contract's PoolManager unlock can't seed (v4 allows one unlock at
    ///         a time), so graduation fails in that buy and the coin waits sold out; the next `graduate`, by anyone,
    ///         outside an unlock, seeds it at the same price.
    function test_a_fill_inside_another_unlock_waits_sold_out_and_anyone_graduates_it() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        uint256 amount = _fillAmount(coin) + 1 ether;
        CallbackAttacker inside = new CallbackAttacker(manager);
        _fund(address(inside), amount);
        vm.prank(address(inside));
        unb.approve(address(rc), type(uint256).max);
        inside.viaUnlock(address(rc), abi.encodeCall(RouteCoins.buy, (coin, amount, 0, _now(), address(inside))));
        assertTrue(inside.hit(), "the buy went through");
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut), "graduation could not unlock");
        (,, uint256 u, uint256 h) = rc.curveOf(coin);
        vm.prank(stranger);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertApproxEqAbs(grad.priceOf(coin), _curveLastPrice(u, h), 1);
    }

    // ─────────────────────────────────────────────────────────────── the gap, closed (audit Medium 1)

    /// @notice Regression for audit Medium 1 (this was `test_KNOWN_GAP_a_curve_wired_to_no_graduation_freezes_its_coins_sold_out`):
    ///         a RouteCoins whose graduation address has nothing at it (a nonce slip in the deploy) launches no coin, so
    ///         no coin can ever sell out into a graduation that can't run. It fails closed.
    function test_a_curve_wired_to_no_graduation_launches_nothing() public {
        address nothing = makeAddr("no graduation here");
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(address(settlement)),
                bounties: bounties,
                feeRecipient: platform,
                graduation: ICoinGraduation(nothing),
                graduationGas: GRADUATION_GAS,
                supply: SUPPLY,
                curveShareBps: CURVE_SHARE_BPS,
                virtualUnb: VIRTUAL_UNB,
                tradeFeeBps: TRADE_FEE_BPS,
                snipeStartBps: SNIPE_START_BPS,
                snipeWindow: SNIPE_WINDOW
            })
        );
        _fund(lister, 3_000_000 ether);
        vm.startPrank(lister);
        unb.approve(address(rc), type(uint256).max);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotSeedable.selector, rc.predict(ENTRY)));
        rc.launch(ENTRY, 3_000_000 ether, 0, _now(), lister);
        vm.stopPrank();
        assertEq(rc.coinOf(ENTRY), address(0));
        assertEq(unb.balanceOf(lister), 3_000_000 ether);
    }

    // ─────────────────────────────────────────────────────────────── helpers

    function _fillRecording(address coin) internal returns (uint256 u, uint256 h) {
        vm.recordLogs();
        _fill(alice, coin);
        Vm.Log[] memory logs = vm.getRecordedLogs();
        bytes32 topic = IRouteCoins.Graduated.selector;
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(rc) && logs[i].topics[0] == topic) {
                (u, h) = abi.decode(logs[i].data, (uint256, uint256));
                return (u, h);
            }
        }
        revert("no Graduated event");
    }

    function _seeded(address coin) internal view returns (uint128 l) {
        (l,) = grad.seededOf(coin);
    }

    /// @dev v4 wraps a hook's revert: `WrappedError(hook, beforeInitialize, reason, HookCallFailed)`.
    function _wrapped(address hook, address sender) internal pure returns (bytes memory) {
        return abi.encodeWithSelector(
            CustomRevert.WrappedError.selector,
            hook,
            IHooks.beforeInitialize.selector,
            abi.encodeWithSelector(CoinInitGuardHook.NotGraduation.selector, sender),
            abi.encodeWithSelector(Hooks.HookCallFailed.selector)
        );
    }

    /// @dev A fresh RouteCoins naming the next deployment, and a graduation config with a salt mined for it.
    function _freshWiring() internal returns (CoinGraduation.Config memory cfg) {
        return _freshWiring(address(0), address(0));
    }

    /// @dev `_freshWiring` with a stakes contract naming `otherGraduation` or `otherCoins` wherever one is non-zero.
    function _freshWiring(address otherGraduation, address otherCoins)
        internal
        returns (CoinGraduation.Config memory cfg)
    {
        address predicted = _freshStakes(otherGraduation, otherCoins);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(address(settlement)),
                bounties: bounties,
                feeRecipient: platform,
                graduation: ICoinGraduation(predicted),
                graduationGas: GRADUATION_GAS,
                supply: SUPPLY,
                curveShareBps: CURVE_SHARE_BPS,
                virtualUnb: VIRTUAL_UNB,
                tradeFeeBps: TRADE_FEE_BPS,
                snipeStartBps: SNIPE_START_BPS,
                snipeWindow: SNIPE_WINDOW
            })
        );
        cfg = _gradConfig(_mineHookSalt(predicted, address(manager)));
    }

    function _expectDeployRevert(CoinGraduation.Config memory cfg, bytes memory reason) internal {
        if (reason.length == 0) vm.expectRevert();
        else vm.expectRevert(reason);
        new CoinGraduation(cfg);
    }

    function _coolAll(address coin) internal {
        vm.cool(address(rc));
        vm.cool(address(grad));
        vm.cool(address(manager));
        vm.cool(address(unb));
        vm.cool(coin);
        vm.cool(address(grad.HOOK()));
    }
}
