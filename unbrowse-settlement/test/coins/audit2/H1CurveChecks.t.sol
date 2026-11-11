// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IUnlockCallback} from "@uniswap/v4-core/src/interfaces/callback/IUnlockCallback.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {RouteCoin} from "../../../src/coins/RouteCoin.sol";
import {CoinState} from "../../../src/coins/ICoins.sol";
import {GraduationBase} from "../utils/GraduationBase.sol";

/// @notice Runs a list of calls from inside its own PoolManager unlock (so graduation cannot unlock).
contract H1UnlockRunner is IUnlockCallback {
    IPoolManager public immutable manager;
    address[] private _t;
    bytes[] private _p;

    constructor(IPoolManager m) {
        manager = m;
    }

    function run(address[] calldata t, bytes[] calldata p) external {
        delete _t;
        delete _p;
        for (uint256 i; i < t.length; ++i) {
            _t.push(t[i]);
            _p.push(p[i]);
        }
        manager.unlock("");
    }

    function unlockCallback(bytes calldata) external returns (bytes memory) {
        for (uint256 i; i < _t.length; ++i) {
            (bool ok, bytes memory ret) = _t[i].call(_p[i]);
            if (!ok) {
                assembly ("memory-safe") {
                    revert(add(ret, 32), mload(ret))
                }
            }
        }
        return "";
    }
}

/// @notice h1-curve bounded checks of the owner-named RouteCoins targets on the real v4 stack.
contract H1CurveChecks is GraduationBase {
    using StateLibrary for IPoolManager;

    H1UnlockRunner private runner;
    address private coin;

    function setUp() public override {
        super.setUp();
        (coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        runner = new H1UnlockRunner(manager);
        _fund(address(runner), 200_000_000 ether);
        vm.prank(address(runner));
        unb.approve(address(rc), type(uint256).max);
    }

    function _sellable() private view returns (uint256) {
        (,,, uint256 c) = rc.curveOf(coin);
        return c - rc.HELD();
    }

    /// Fill-and-reopen with a dust sale inside one's own unlock: what it costs per loop, and whether it holds
    /// graduation off past the next outside trade. Also checks `observe` is continuous across graduation.
    function test_dust_fill_reopen_cost_and_graduation_on_next_outside_trade() public {
        uint256 dust = 1e6; // coin base units
        // Run 1: the real fill (buys every coin left), approve, reopen with a dust sale.
        {
            address[] memory t = new address[](3);
            bytes[] memory p = new bytes[](3);
            (t[0], p[0]) =
            (
                address(rc),
                abi.encodeCall(RouteCoins.buy, (coin, _fillAmount(coin) + 1 ether, 0, _now(), address(runner)))
            );
            (t[1], p[1]) = (coin, abi.encodeCall(IERC20.approve, (address(rc), type(uint256).max)));
            (t[2], p[2]) = (address(rc), abi.encodeCall(RouteCoins.sell, (coin, dust, 0, _now(), address(runner))));
            runner.run(t, p);
        }
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading), "reopened by the dust sale");
        assertEq(_sellable(), dust);
        (uint160 sp,,,) = manager.getSlot0(grad.poolIdOf(coin));
        assertEq(uint256(sp), 0, "no pool opened by the failed try");
        assertTrue(grad.seedable(coin, rc.TERMINAL_UNB(), rc.HELD()), "still seedable");

        // Run 2: N dust refill+reopen loops inside one unlock; measure the attacker's UNB cost.
        uint256 n = 10;
        uint256 unbBefore = unb.balanceOf(address(runner));
        uint256 coinsBefore = IERC20(coin).balanceOf(address(runner));
        {
            address[] memory t = new address[](2 * n);
            bytes[] memory p = new bytes[](2 * n);
            for (uint256 i; i < n; ++i) {
                (t[2 * i], p[2 * i]) =
                (address(rc), abi.encodeCall(RouteCoins.buy, (coin, 1e15, 0, _now(), address(runner))));
                (t[2 * i + 1], p[2 * i + 1]) =
                (address(rc), abi.encodeCall(RouteCoins.sell, (coin, dust, 0, _now(), address(runner))));
            }
            runner.run(t, p);
        }
        uint256 cost = unbBefore - unb.balanceOf(address(runner));
        assertEq(IERC20(coin).balanceOf(address(runner)), coinsBefore, "coins unchanged over the loops");
        emit log_named_uint("dust loops", n);
        emit log_named_uint("attacker UNB cost over all loops (wei)", cost);
        emit log_named_uint("cost per loop (wei)", cost / n);
        assertLt(cost, 1e9, "each loop costs dust, not two meaningful fees");

        // The next honest trade outside an unlock fills the dust and graduates. observe is continuous at that second.
        uint256 obsBefore = rc.observe(coin);
        uint256 bobUnb0 = 1000 ether;
        _fund(bob, bobUnb0);
        vm.prank(bob);
        uint256 got = rc.buy(coin, bobUnb0, 0, _now(), bob);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated), "graduated at the next outside trade");
        assertEq(got, dust, "the honest buy took only the dust left");
        emit log_named_uint("honest buyer UNB used for the dust fill (wei)", bobUnb0 - unb.balanceOf(bob));
        assertEq(rc.observe(coin), obsBefore, "observe continuous across graduation");
        assertEq(uint256(rc.lastTradeAt(coin)), _now(), "lastTradeAt = graduation second");
        _warpBy(100);
        assertGt(rc.observe(coin), obsBefore, "pool record carries on");
        // Curve fully emptied into the pool; RouteCoins keeps only accrued fees.
        (,, uint256 u, uint256 c) = rc.curveOf(coin);
        assertEq(u + c, 0);
        assertEq(unb.balanceOf(address(rc)), rc.feesOf(platform), "RouteCoins holds only fees");
    }

    /// Many round trips before the fill: how far the terminal UNB the fill leaves drifts from TERMINAL_UNB.
    function test_terminal_unb_drift_after_many_round_trips() public {
        _fund(alice, 500_000_000 ether);
        vm.startPrank(alice);
        IERC20(coin).approve(address(rc), type(uint256).max);
        uint256 size = 7_777_777 ether + 13;
        for (uint256 i; i < 60; ++i) {
            uint256 got = rc.buy(coin, size, 0, _now(), alice);
            rc.sell(coin, got - (i % 3), 0, _now(), alice); // odd remainders to stress rounding
            size = size * 13 / 11 + 7;
            if (size > 40_000_000 ether) size = 1_234_567 ether + i;
        }
        vm.stopPrank();
        (,, uint256 u, uint256 c) = rc.curveOf(coin);
        uint256 ur = u + rc.VIRTUAL_UNB();
        uint256 cr = c + rc.VIRTUAL_COINS();
        uint256 s = c - rc.HELD();
        uint256 net = Math.mulDiv(ur, s, cr - s, Math.Rounding.Ceil);
        uint256 terminal = u + net;
        emit log_named_uint("TERMINAL_UNB", rc.TERMINAL_UNB());
        emit log_named_uint("terminal UNB after 60 round trips", terminal);
        emit log_named_uint("drift (wei)", terminal - rc.TERMINAL_UNB());
        assertLt(terminal - rc.TERMINAL_UNB(), 1e9, "drift is wei-scale");
        // And it graduates at those reserves.
        uint256 fill = _fillAmount(coin);
        _fund(bob, fill + 5 ether);
        uint256 b0 = unb.balanceOf(bob);
        vm.prank(bob);
        rc.buy(coin, fill + 5 ether, 0, _now(), bob);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(b0 - unb.balanceOf(bob), fill, "the filling buy takes exactly the least UNB, not the offer");
    }

    /// The filling buy's minCoins is a price: scaled by used/unbIn (rounded up). A limit one wei too tight still reverts.
    function test_filling_buy_min_coins_scaling_is_a_price_bound() public {
        uint256 s = _sellable();
        uint256 used = _fillAmount(coin);
        uint256 offer = used * 2;
        // The tightest price-equivalent minimum the scaled check accepts: least = ceil(minCoins*used/offer) <= s.
        uint256 okMin = s * 2; // ceil(2s * used / 2used) = s
        _fund(alice, offer);
        vm.prank(alice);
        vm.expectRevert();
        rc.buy(coin, offer, okMin + 2, _now(), alice); // ceil((2s+2)/2) = s+1 > s
        vm.prank(alice);
        uint256 got = rc.buy(coin, offer, okMin, _now(), alice);
        assertEq(got, s);
        assertEq(unb.balanceOf(alice), offer - used, "unused UNB stays with the buyer");
    }

    /// Launcher, self-call and factory gates.
    function test_launch_self_and_factory_gates() public {
        bytes32 other = keccak256("h1/other");
        settlement.setEntry(other, lister2, true);
        _fund(stranger, 10 ether);
        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        rc.launch(other, 1 ether, 0, _now(), stranger);

        bytes32 dead = keccak256("h1/dead");
        settlement.setEntry(dead, lister2, false);
        vm.prank(lister2);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotLive.selector, dead));
        rc.launch(dead, 1 ether, 0, _now(), lister2);

        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NotSelf.selector);
        rc.graduateFromTrade(coin);

        vm.prank(stranger);
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(coin).initialize(1);
        address impl = rc.IMPLEMENTATION(); // read before the prank
        vm.prank(stranger);
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(impl).initialize(1);
        vm.prank(address(rc));
        vm.expectRevert(RouteCoin.AlreadyMinted.selector);
        RouteCoin(coin).initialize(1);
        assertEq(IERC20(coin).totalSupply(), SUPPLY);

        // A second launch of the same entry by the bounty contract is refused.
        _fund(bounties, 10 ether);
        vm.prank(bounties);
        vm.expectRevert(RouteCoins.AlreadyLaunched.selector);
        rc.launch(ENTRY, 1 ether, 0, _now(), bounties);
    }

    /// Graduated trades through RouteCoins leave no allowance and no tokens behind.
    function test_pool_routing_leaves_nothing_behind() public {
        _fill(alice, coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        uint256 fees = rc.feesOf(platform);
        uint256 got = _buyCurve(bob, coin, 12_345 ether);
        vm.startPrank(bob);
        IERC20(coin).approve(address(rc), got);
        rc.sell(coin, got, 0, _now(), bob);
        vm.stopPrank();
        assertEq(unb.allowance(address(rc), address(grad)), 0);
        assertEq(IERC20(coin).allowance(address(rc), address(grad)), 0);
        assertEq(unb.balanceOf(address(rc)), fees);
        assertEq(IERC20(coin).balanceOf(address(rc)), 0);
    }
}
