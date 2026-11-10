// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";
import {GradStakesMock, PoolActor} from "./utils/GraduationMocks.sol";

/// @notice Drives a graduated coin's pool with everything anyone can do to it.
contract GraduationHandler is Test {
    using StateLibrary for IPoolManager;

    CoinGraduation public immutable grad;
    RouteCoins public immutable rc;
    IPoolManager public immutable manager;
    GradStakesMock public immutable stakes;
    PoolActor public immutable router;
    address public immutable coin;
    IERC20 public immutable unb;
    address[3] public traders;

    int256 public routerLiquidity; // the other LP's own position
    int24 public routerLower;
    int24 public routerUpper;
    uint256 public collectedUnb;
    uint256 public collectedCoins;
    uint256 public lastObserve;
    bool public observeFell;
    bool public attackLanded;
    mapping(bytes32 => uint256) public calls;

    constructor(
        CoinGraduation grad_,
        RouteCoins rc_,
        GradStakesMock stakes_,
        PoolActor router_,
        address coin_,
        address[3] memory traders_
    ) {
        (grad, rc, stakes, router, coin, traders) = (grad_, rc_, stakes_, router_, coin_, traders_);
        manager = grad_.POOL_MANAGER();
        unb = IERC20(grad_.UNB());
    }

    // ───────────────────────────────────────────────────────── trades through graduation

    function buy(uint256 who, uint256 amount, uint256 minOut) external {
        address t = traders[who % 3];
        amount = bound(amount, 1 ether, _min(unb.balanceOf(t), 20_000_000 ether));
        if (amount < 1 ether) return;
        uint256 q = grad.quoteBuy(coin, amount);
        minOut = bound(minOut, 0, q);
        vm.prank(t);
        grad.buy(coin, amount, minOut, block.timestamp, t);
        _note("buy");
    }

    function sell(uint256 who, uint256 amount) external {
        address t = traders[who % 3];
        uint256 bal = IERC20(coin).balanceOf(t);
        if (bal < 1 ether) return;
        amount = bound(amount, 1 ether, _min(bal, 50_000_000 ether));
        vm.prank(t);
        grad.sell(coin, amount, 0, block.timestamp, t);
        _note("sell");
    }

    // ───────────────────────────────────────────────────────── anyone else, straight at the PoolManager

    function routerSwap(bool unbIn, uint256 amount) external {
        address inToken = unbIn ? address(unb) : coin;
        uint256 bal = IERC20(inToken).balanceOf(address(router));
        if (bal < 1 ether) return;
        amount = bound(amount, 1 ether, _min(bal, 20_000_000 ether));
        bool zeroForOne = unbIn == (address(unb) < coin);
        router.swap(grad.keyOf(coin), zeroForOne, -int256(amount));
        _note("routerSwap");
    }

    function routerAddLiquidity(int24 lowerSteps, int24 widthSteps, uint256 liquidity) external {
        if (routerLiquidity != 0) return;
        int24 spacing = grad.TICK_SPACING();
        (, int24 tick,,) = manager.getSlot0(grad.poolIdOf(coin));
        int24 base = (tick / spacing) * spacing;
        routerLower = base + int24(bound(lowerSteps, -20, 5)) * spacing;
        routerUpper = routerLower + int24(bound(widthSteps, 1, 20)) * spacing;
        routerLiquidity = int256(bound(liquidity, 1e18, 2e25));
        try router.modify(grad.keyOf(coin), routerLower, routerUpper, routerLiquidity, bytes32(0)) {
            _note("routerAdd");
        } catch {
            routerLiquidity = 0;
        }
    }

    function routerRemoveLiquidity() external {
        if (routerLiquidity == 0) return;
        router.modify(grad.keyOf(coin), routerLower, routerUpper, -routerLiquidity, bytes32(0));
        routerLiquidity = 0;
        _note("routerRemove");
    }

    function donateToPool(uint256 a0, uint256 a1) external {
        a0 = bound(a0, 1, 1000 ether);
        a1 = bound(a1, 1, 1000 ether);
        router.donate(grad.keyOf(coin), a0, a1);
        _note("donate");
    }

    function donateToGraduation(uint256 amount, bool coins) external {
        address token = coins ? coin : address(unb);
        uint256 bal = IERC20(token).balanceOf(traders[0]);
        amount = bound(amount, 0, _min(bal, 1000 ether));
        vm.prank(traders[0]);
        IERC20(token).transfer(address(grad), amount);
        _note("donateGrad");
    }

    // ───────────────────────────────────────────────────────── fees, samples, time

    function collect(uint8 mode) external {
        stakes.setMode(GradStakesMock.Mode(mode % 5)); // Ok, Revert, PullHalf, PullNothing, Spin
        // A fee lands here, then goes to the stakers or waits here; one held earlier may leave for the stakers. So
        // what was collected is the rise in (held here + paid).
        uint256 unbBefore = unb.balanceOf(address(grad)) + stakes.gotUnb(coin);
        uint256 coinsBefore = IERC20(coin).balanceOf(address(grad)) + stakes.gotCoins(coin);
        vm.prank(traders[2]);
        grad.collectFees{gas: 20_000_000}(coin);
        collectedUnb += unb.balanceOf(address(grad)) + stakes.gotUnb(coin) - unbBefore;
        collectedCoins += IERC20(coin).balanceOf(address(grad)) + stakes.gotCoins(coin) - coinsBefore;
        stakes.setMode(GradStakesMock.Mode.Ok);
        _note("collect");
    }

    function poke() external {
        grad.poke(coin);
        _note("poke");
    }

    function warp(uint256 dt) external {
        vm.warp(block.timestamp + bound(dt, 1, 1 days));
        vm.roll(block.number + 1);
        uint256 o = grad.observe(coin);
        if (o < lastObserve) observeFell = true;
        lastObserve = o;
        _note("warp");
    }

    // ───────────────────────────────────────────────────────── attacks that must all fail

    function attack(uint8 which, uint256 a) external {
        (uint128 l,) = grad.seededOf(coin);
        PoolKey memory key = grad.keyOf(coin);
        bool ok;
        uint256 w = which % 4;
        if (w == 0) {
            vm.prank(traders[1]);
            (ok,) = address(grad).call(abi.encodeCall(CoinGraduation.seed, (coin, a, a)));
        } else if (w == 1) {
            vm.prank(address(manager));
            (ok,) = address(grad)
                .call(
                    abi.encodeCall(
                        CoinGraduation.unlockCallback, (abi.encode(uint8(a % 4), coin, traders[0], traders[1], a))
                    )
                );
        } else if (w == 2) {
            try router.modify(key, grad.TICK_LOWER(), grad.TICK_UPPER(), -int256(uint256(bound(a, 1, l))), bytes32(0)) {
                ok = true;
            } catch {}
        } else {
            vm.prank(address(rc));
            (ok,) = address(grad).call(abi.encodeCall(CoinGraduation.seed, (coin, 1, 1)));
        }
        if (ok) attackLanded = true;
        _note("attack");
    }

    function _note(string memory what) private {
        ++calls[keccak256(bytes(what))];
        uint256 o = grad.observe(coin);
        if (o < lastObserve) observeFell = true;
        lastObserve = o;
    }

    function _min(uint256 a, uint256 b) private pure returns (uint256) {
        return a < b ? a : b;
    }
}

/// @notice `the_lp_lock_is_never_withdrawn` and the books around it, under everything the handler does.
contract GraduationInvariantsTest is GraduationBase {
    using StateLibrary for IPoolManager;

    GraduationHandler internal handler;
    address internal coin;
    uint128 internal seeded;

    function setUp() public override {
        super.setUp();
        coin = _graduatedCoin();
        (seeded,) = grad.seededOf(coin);
        address[3] memory traders = [alice, bob, stranger];
        handler = new GraduationHandler(grad, rc, stakes, actor, coin, traders);
        for (uint256 i; i < 3; ++i) {
            _fund(traders[i], 200_000_000 ether);
            vm.startPrank(traders[i]);
            unb.approve(address(grad), type(uint256).max);
            IERC20(coin).approve(address(grad), type(uint256).max);
            vm.stopPrank();
        }
        vm.startPrank(alice);
        IERC20(coin).transfer(bob, 100_000_000 ether);
        IERC20(coin).transfer(address(actor), 200_000_000 ether);
        vm.stopPrank();
        _fund(address(actor), 500_000_000 ether);
        targetContract(address(handler));
    }

    /// @notice The locked position's liquidity is what graduation seeded, for ever (`the_lp_lock_is_never_withdrawn`:
    ///         its reserve product is `L²` at every price, so it never falls below what was seeded).
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 200
    function invariant_the_locked_liquidity_never_falls() public view {
        assertEq(grad.liquidityOf(coin), seeded);
        (uint128 l,) = grad.seededOf(coin);
        assertEq(l, seeded);
    }

    /// @notice Full range is always in range: the pool's active liquidity never falls below the seeded position's.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 200
    function invariant_the_pool_keeps_at_least_the_seeded_liquidity() public view {
        assertGe(manager.getLiquidity(grad.poolIdOf(coin)), seeded);
    }

    /// @notice Every fee collected is either with the stakers or held for them here, and what is held is here.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 200
    function invariant_every_collected_fee_is_paid_or_held() public view {
        (uint256 pu, uint256 pc) = grad.parkedOf(coin);
        assertEq(stakes.gotUnb(coin) + pu, handler.collectedUnb());
        assertEq(stakes.gotCoins(coin) + pc, handler.collectedCoins());
        assertGe(unb.balanceOf(address(grad)), pu);
        assertGe(IERC20(coin).balanceOf(address(grad)), pc);
        assertEq(unb.allowance(address(grad), address(stakes)), 0);
        assertEq(IERC20(coin).allowance(address(grad), address(stakes)), 0);
    }

    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 200
    function invariant_no_attack_lands_and_the_record_never_falls() public view {
        assertFalse(handler.attackLanded());
        assertFalse(handler.observeFell());
    }

    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 200
    function invariant_the_coin_supply_is_fixed() public view {
        assertEq(IERC20(coin).totalSupply(), rc.SUPPLY());
    }
}
