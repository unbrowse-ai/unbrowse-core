// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IHooks} from "@uniswap/v4-core/src/interfaces/IHooks.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {Currency} from "@uniswap/v4-core/src/types/Currency.sol";
import {ModifyLiquidityParams} from "@uniswap/v4-core/src/types/PoolOperation.sol";
import {TickMath} from "@uniswap/v4-core/src/libraries/TickMath.sol";
import {Hooks} from "@uniswap/v4-core/src/libraries/Hooks.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinInitGuardHook} from "../../src/coins/CoinInitGuardHook.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";
import {CallbackAttacker, EvilHook, HookedUNB} from "./utils/GraduationMocks.sol";

/// @notice Brief Part 3 items 5 and 9 against the real PoolManager: re-entry through the token and the v4 callback, a
///         malicious hook beside the coin's pool, and every way a stranger could try to draw the locked liquidity.
contract GraduationAttacksTest is GraduationBase {
    uint8 private constant OP_SEED = 0;
    uint8 private constant OP_COLLECT = 1;
    uint8 private constant OP_BUY = 2;

    // ─────────────────────────────────────────────────────────────── a malicious token

    /// @notice A UNB that, as graduation pays the PoolManager inside its unlock callback, calls back into graduation,
    ///         RouteCoins and the PoolManager. Every call fails; the seed completes as if nothing happened.
    function test_a_reentrant_unb_inside_the_seed_callback_reaches_nothing() public {
        address coin = _soldOutHooked();
        _arm(coin, address(manager), false);
        vm.prank(stranger);
        rc.graduate(coin);

        HookedUNB h = HookedUNB(address(unb));
        assertEq(h.resultCount(), 7, "the token's calls ran inside the seed");
        for (uint256 i; i < 7; ++i) {
            assertFalse(h.ok(i), "every re-entry refused");
        }
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        (uint128 l,) = grad.seededOf(coin);
        assertEq(grad.liquidityOf(coin), l);
    }

    /// @notice The same, but the token also takes UNB from the unlocked PoolManager on its own account. The seed refuses
    ///         a payment the PoolManager credits short, so it unwinds whole: nothing taken, nothing seeded, the coin
    ///         waits sold out, and anyone graduates it once the token behaves.
    function test_a_token_that_takes_from_the_unlocked_pool_manager_unwinds_the_whole_seed() public {
        address coin = _soldOutHooked();
        _arm(coin, address(manager), true);
        vm.prank(stranger);
        // The take runs inside graduation's payment, between `sync` and `settle`, so the PoolManager credits one unit
        // short and graduation's own settle check refuses (were it not there, the unlock's debt check would).
        vm.expectPartialRevert(CoinGraduation.Unsettled.selector);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut), "graduation unwound whole");
        assertEq(unb.balanceOf(address(unb)), 0, "the token took nothing");
        assertEq(unb.balanceOf(address(manager)), 0);
        (uint128 l,) = grad.seededOf(coin);
        assertEq(l, 0);

        // The token's arming unwound with the seed, so it is still armed: disarm it, and anyone graduates.
        HookedUNB(address(unb)).arm(address(0), new address[](0), new bytes[](0));
        vm.prank(stranger);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    /// @notice Re-entry from the token while graduation pays the PoolManager for a pool buy, and while it takes fees.
    function test_a_reentrant_unb_inside_a_pool_buy_and_a_collection_reaches_nothing() public {
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, true);
        address coin = _graduatedCoin();
        HookedUNB h = HookedUNB(address(unb));
        uint256 q = grad.quoteBuy(coin, 10_000 ether);
        _arm(coin, address(manager), false);
        uint256 out = _poolBuy(bob, coin, 10_000 ether);
        assertEq(out, q, "the buy paid its quote");
        assertEq(h.resultCount(), 7);
        for (uint256 i; i < 7; ++i) {
            assertFalse(h.ok(i));
        }
        _arm(coin, address(grad), false); // fees are taken to graduation
        vm.prank(stranger);
        grad.collectFees(coin);
        assertEq(h.resultCount(), 7);
        for (uint256 i; i < 7; ++i) {
            assertFalse(h.ok(i));
        }
        assertApproxEqRel(stakes.gotUnb(coin), 100 ether, 1e12);
        (uint128 l,) = grad.seededOf(coin);
        assertEq(grad.liquidityOf(coin), l);
    }

    // ─────────────────────────────────────────────────────────────── a malicious hook beside the pool

    /// @notice An attacker's own hook, on a sibling pool of the same pair, runs on the PoolManager's every call there and
    ///         tries graduation's callback, graduation's entry points, and graduation's position. Nothing gets through,
    ///         before or after graduation.
    function test_a_malicious_hook_on_a_sibling_pool_reaches_nothing() public {
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        uint160 flags = Hooks.BEFORE_INITIALIZE_FLAG | Hooks.AFTER_INITIALIZE_FLAG | Hooks.BEFORE_ADD_LIQUIDITY_FLAG
            | Hooks.AFTER_ADD_LIQUIDITY_FLAG | Hooks.BEFORE_SWAP_FLAG | Hooks.AFTER_SWAP_FLAG;
        address evilAt = address(uint160(uint256(keccak256("evil hook"))) & ~Hooks.ALL_HOOK_MASK | flags);
        vm.etch(evilAt, address(new EvilHook()).code);
        EvilHook evil = EvilHook(evilAt);
        PoolKey memory ours = grad.keyOf(coin);
        PoolKey memory sib = PoolKey(ours.currency0, ours.currency1, 10_000, 200, IHooks(evilAt));

        // Before graduation the hook tries to open the coin's own pool from inside its own initialisation.
        evil.set(address(manager), abi.encodeCall(IPoolManager.initialize, (ours, TickMath.getSqrtPriceAtTick(0))));
        manager.initialize(sib, TickMath.getSqrtPriceAtTick(0));
        assertEq(evil.successes(), 0, "the coin's pool can't be opened from a hook either");
        vm.prank(lister);
        IERC20(coin).transfer(address(actor), 5_000_000 ether);
        _fund(address(actor), 5_000_000 ether);
        actor.modify(sib, TickMath.minUsableTick(200), TickMath.maxUsableTick(200), 1e23, bytes32(0));

        _warpBy(10 minutes);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated), "graduation unaffected");
        (uint128 l,) = grad.seededOf(coin);

        bytes[4] memory payloads = [
            abi.encodeCall(CoinGraduation.unlockCallback, (abi.encode(OP_BUY, coin, alice, evilAt, uint256(1 ether)))),
            abi.encodeCall(CoinGraduation.collectFees, (coin)),
            abi.encodeCall(CoinGraduation.buy, (coin, 1 ether, 0, type(uint256).max, evilAt)),
            abi.encodeCall(
                IPoolManager.modifyLiquidity,
                (ours, ModifyLiquidityParams(grad.TICK_LOWER(), grad.TICK_UPPER(), -int256(uint256(l)), bytes32(0)), "")
            )
        ];
        uint256 aliceUnb = unb.balanceOf(alice);
        for (uint256 i; i < payloads.length; ++i) {
            evil.set(i == 3 ? address(manager) : address(grad), payloads[i]);
            actor.swap(sib, i % 2 == 0, -int256(1000 ether));
        }
        assertEq(evil.attempts(), 12, "two at initialise, two at the add, two per swap");
        assertEq(evil.successes(), 0);
        assertEq(grad.liquidityOf(coin), l);
        assertEq(unb.balanceOf(alice), aliceUnb, "a wallet that approved graduation lost nothing");
    }

    /// @notice The v4 callback, attacked from an attacker's own unlock: graduation's callback answers only the
    ///         PoolManager, graduation's entry points can't run inside someone else's unlock, and the attacker's
    ///         liquidity calls touch only its own position.
    function test_graduations_callback_is_unreachable_from_another_unlock() public {
        address coin = _graduatedCoin();
        (uint128 l,) = grad.seededOf(coin);
        CallbackAttacker attacker = new CallbackAttacker(manager);
        bytes memory steal = abi.encode(OP_BUY, coin, alice, address(attacker), uint256(1000 ether));

        attacker.viaUnlock(address(grad), abi.encodeCall(CoinGraduation.unlockCallback, (steal)));
        assertFalse(attacker.hit());
        assertEq(bytes4(attacker.lastError()), CoinGraduation.NotPoolManager.selector);

        attacker.viaUnlock(address(grad), abi.encodeCall(CoinGraduation.collectFees, (coin)));
        assertFalse(attacker.hit());
        assertEq(bytes4(attacker.lastError()), IPoolManager.AlreadyUnlocked.selector);

        attacker.viaUnlock(
            address(manager),
            abi.encodeCall(
                IPoolManager.modifyLiquidity,
                (_key(coin), ModifyLiquidityParams(grad.TICK_LOWER(), grad.TICK_UPPER(), -1, bytes32(0)), "")
            )
        );
        assertFalse(attacker.hit(), "the attacker's own position is empty");
        assertEq(grad.liquidityOf(coin), l);
    }

    // ─────────────────────────────────────────────────────────────── a token that delivers less

    /// @notice A UNB that starts keeping a cut of transfers after the curve sold out: graduation refuses to seed with
    ///         less than it was told (balance check on receipt), and a pool buy refuses to settle short. Nothing seeds
    ///         or trades at a wrong amount; it graduates once the token behaves.
    function test_a_unb_that_delivers_less_is_refused_on_receipt() public {
        graduationGas = 300_000; // the least RouteCoins takes; too little for graduation (446,215 cold)
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, true);
        (address coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        HookedUNB(address(unb)).setFee(100);
        vm.expectPartialRevert(CoinGraduation.NotReceived.selector);
        rc.graduate(coin);
        HookedUNB(address(unb)).setFee(0);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));

        HookedUNB(address(unb)).setFee(100);
        _fund(bob, 1000 ether);
        vm.prank(bob);
        vm.expectPartialRevert(CoinGraduation.Unsettled.selector);
        grad.buy(coin, 1000 ether, 0, _now(), bob);
    }

    // ─────────────────────────────────────────────────────────────── every state-changing call, by a stranger

    /// @notice `CoinGraduation`'s state-changing functions are `seed`, `collectFees`, `buy`, `sell`, `poke` and
    ///         `unlockCallback` (`forge inspect CoinGraduation methodIdentifiers`; the rest are views), the hook's is
    ///         `beforeInitialize`, and neither has a fallback or `receive`. A stranger calling any of them with any
    ///         arguments, or any other selector, never lowers the locked liquidity or takes from a wallet that
    ///         approved graduation.
    function testFuzz_no_stranger_call_draws_the_position(uint8 which, uint256 a, uint256 b, bytes calldata junk)
        public
    {
        address coin = _graduatedCoin();
        (uint128 l,) = grad.seededOf(coin);
        uint256 aliceUnb = unb.balanceOf(alice);
        uint256 aliceCoins = IERC20(coin).balanceOf(alice);
        vm.prank(alice);
        IERC20(coin).approve(address(grad), type(uint256).max);
        _fund(stranger, 1_000_000 ether);
        vm.prank(alice);
        IERC20(coin).transfer(stranger, 1_000_000 ether);
        aliceCoins -= 1_000_000 ether;
        vm.prank(stranger);
        IERC20(coin).approve(address(grad), type(uint256).max);

        bytes memory call;
        uint256 w = which % 9;
        if (w == 0) {
            call = abi.encodeCall(CoinGraduation.seed, (coin, a, b));
        } else if (w == 1) {
            call = abi.encodeCall(CoinGraduation.collectFees, (coin));
        } else if (w == 2) {
            call = abi.encodeCall(CoinGraduation.buy, (coin, bound(a, 1, 1_000_000 ether), 0, _now(), stranger));
        } else if (w == 3) {
            call = abi.encodeCall(CoinGraduation.sell, (coin, bound(a, 1, 1_000_000 ether), 0, _now(), stranger));
        } else if (w == 4) {
            call = abi.encodeCall(CoinGraduation.poke, (coin));
        } else if (w == 5) {
            call = abi.encodeCall(CoinGraduation.unlockCallback, (abi.encode(uint8(a % 4), coin, alice, stranger, b)));
        } else if (w == 6) {
            call = abi.encodeCall(CoinInitGuardHook.beforeInitialize, (stranger, _key(coin), uint160(a)));
        } else {
            call = junk;
        }
        vm.prank(stranger);
        (bool ok,) = (w == 6 ? address(grad.HOOK()) : address(grad)).call(call);
        if (w == 0 || w == 5 || w == 6) assertFalse(ok, "only RouteCoins seeds; only the PoolManager calls back");

        assertEq(grad.liquidityOf(coin), l, "the locked liquidity");
        assertGe(_poolLiquidity(coin), l);
        assertEq(unb.balanceOf(alice), aliceUnb, "alice's UNB");
        assertEq(IERC20(coin).balanceOf(alice), aliceCoins, "alice's coins");
    }

    function test_graduation_and_the_hook_take_no_ether() public {
        vm.deal(stranger, 1 ether);
        vm.startPrank(stranger);
        (bool ok,) = address(grad).call{value: 1}("");
        assertFalse(ok);
        (ok,) = address(grad.HOOK()).call{value: 1}("");
        assertFalse(ok);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────────────────────────── helpers

    /// @dev A coin sold out on a hooked UNB, its graduation left for a separate call (so the token's calls run with a
    ///      whole transaction's gas, not the filling buy's `GRADUATION_GAS`).
    function _soldOutHooked() internal returns (address coin) {
        graduationGas = 300_000; // the least RouteCoins takes; too little for graduation (446,215 cold)
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB, true);
        (coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
    }

    /// @dev Arms the hooked UNB: on its next transfer to `trigger` it calls back into graduation, RouteCoins and the
    ///      PoolManager. With `take`, one of the calls takes UNB from the PoolManager on the token's own account.
    function _arm(address coin, address trigger, bool take) internal {
        address[] memory targets = new address[](7);
        bytes[] memory calls = new bytes[](7);
        bytes memory steal = abi.encode(OP_BUY, coin, alice, address(unb), uint256(1 ether));
        (targets[0], calls[0]) = (address(grad), abi.encodeCall(CoinGraduation.unlockCallback, (steal)));
        (targets[1], calls[1]) = (address(grad), abi.encodeCall(CoinGraduation.collectFees, (coin)));
        (targets[2], calls[2]) =
        (address(grad), abi.encodeCall(CoinGraduation.buy, (coin, 1, 0, type(uint256).max, address(unb))));
        (targets[3], calls[3]) = (address(grad), abi.encodeCall(CoinGraduation.seed, (coin, 1, 1)));
        (targets[4], calls[4]) = (address(rc), abi.encodeCall(RouteCoins.graduate, (coin)));
        (targets[5], calls[5]) =
        (
            address(manager),
            abi.encodeCall(
                IPoolManager.modifyLiquidity,
                (grad.keyOf(coin), ModifyLiquidityParams(grad.TICK_LOWER(), grad.TICK_UPPER(), -1, bytes32(0)), "")
            )
        );
        (targets[6], calls[6]) = take
            ? (address(manager), abi.encodeCall(IPoolManager.take, (Currency.wrap(address(unb)), address(unb), 1)))
            : (address(grad), abi.encodeCall(CoinGraduation.poke, (coin)));
        HookedUNB(address(unb)).arm(trigger, targets, calls);
    }
}
