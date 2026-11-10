// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {IUnlockCallback} from "@uniswap/v4-core/src/interfaces/callback/IUnlockCallback.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinState, IRouteCoins} from "../../src/coins/ICoins.sol";
import {GraduationBase} from "./utils/GraduationBase.sol";

/// @notice Makes a list of calls from inside one PoolManager unlock of its own, so graduation (which must unlock the
///         PoolManager itself) can't run during them.
contract InsideUnlock is IUnlockCallback {
    IPoolManager public immutable manager;
    address[] private _targets;
    bytes[] private _payloads;

    constructor(IPoolManager manager_) {
        manager = manager_;
    }

    function run(address[] calldata targets, bytes[] calldata payloads) external {
        delete _targets;
        delete _payloads;
        for (uint256 i; i < targets.length; ++i) {
            _targets.push(targets[i]);
            _payloads.push(payloads[i]);
        }
        manager.unlock("");
    }

    function unlockCallback(bytes calldata) external returns (bytes memory) {
        for (uint256 i; i < _targets.length; ++i) {
            (bool ok, bytes memory ret) = _targets[i].call(_payloads[i]);
            if (!ok) {
                assembly ("memory-safe") {
                    revert(add(ret, 32), mload(ret))
                }
            }
        }
        return "";
    }
}

/// @notice A sold-out coin, with the real graduation over v4's PoolManager (audit Medium 1, and the decision that a
///         sale reopens a sold-out curve only when graduation can't run in that same call).
///
///         Graduation fails at the filling buy only for a passing reason, since the launch and the filling buy both
///         asked it: here, a fill made from inside another contract's PoolManager unlock. Then every later trade retries
///         graduation first, with all of its gas; only a sale whose retry also fails is paid by the curve, which
///         reopens. These tests show the coin graduates at the first trade outside an unlock, nobody can starve the
///         retry to force a reopening, and an attacker who fills and reopens inside its own unlock blocks graduation for
///         nothing longer than until the next honest trade, at a loss.
contract SoldOutTest is GraduationBase {
    InsideUnlock private inside;
    address private coin;

    function setUp() public override {
        super.setUp();
        (coin,) = _launch(lister, ENTRY, 3_000_000 ether);
        _warpBy(10 minutes);
        inside = new InsideUnlock(manager);
        _fund(address(inside), 200_000_000 ether);
        vm.prank(address(inside));
        unb.approve(address(rc), type(uint256).max);
    }

    /// The attacker's fill from inside its own unlock: graduation can't unlock, so the coin is left sold out.
    function _fillInside() private returns (uint256 got) {
        uint256 amount = _fillAmount(coin) + 1 ether;
        address[] memory t = new address[](1);
        bytes[] memory p = new bytes[](1);
        (t[0], p[0]) = (address(rc), abi.encodeCall(RouteCoins.buy, (coin, amount, 0, _now(), address(inside))));
        inside.run(t, p);
        got = IERC20(coin).balanceOf(address(inside));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
    }

    function test_a_sale_into_a_sold_out_coin_graduates_it_and_sells_in_the_pool() public {
        _fillInside();
        uint256 held = IERC20(coin).balanceOf(lister);
        (uint256 curveQuote,) = rc.quoteSell(coin, held / 10);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), held / 10);
        vm.expectEmit(true, false, false, false, address(rc));
        emit IRouteCoins.Graduated(coin, 0, 0);
        uint256 out = rc.sell(coin, held / 10, 0, _now(), lister);
        vm.stopPrank();
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated)); // not reopened: graduation could run
        assertGt(out, 0);
        assertLt(out, curveQuote); // paid by the pool, whose 1% fee and depth differ from the curve's
        (,, uint256 u, uint256 c) = rc.curveOf(coin);
        assertEq(u + c, 0);
    }

    function test_a_buy_into_a_sold_out_coin_graduates_it_and_buys_in_the_pool() public {
        _fillInside();
        uint256 fees = rc.feesOf(platform);
        uint256 got = _buyCurve(bob, coin, 1000 ether);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertGt(got, 0);
        assertEq(rc.feesOf(platform), fees); // the buy ran in the pool: no curve fee
    }

    /// Nobody can send a sale with too little gas for the retry, so that the retry fails and the curve reopens: the
    /// sale is refused whole.
    function test_a_sale_cannot_starve_the_retry_to_reopen_the_curve() public {
        _fillInside();
        uint256 held = IERC20(coin).balanceOf(lister);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), held);
        vm.expectRevert(RouteCoins.LowGas.selector);
        rc.sell{gas: GRADUATION_GAS}(coin, held / 10, 0, _now(), lister);
        vm.stopPrank();
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
    }

    /// The griefing loop the decision asked about: fill, then sell a sliver, both inside the attacker's own unlock, so
    /// the coin reopens one sliver short of full. The next honest buy outside an unlock refills it and graduates it.
    /// The attacker ends with less UNB than it put in, and nobody else holds less.
    function test_fill_and_reopen_inside_one_unlock_delays_graduation_by_one_buy_at_a_loss() public {
        uint256 amount = _fillAmount(coin) + 1 ether;
        uint256 listerCoins = IERC20(coin).balanceOf(lister);
        uint256 unb0 = unb.balanceOf(address(inside));
        address[] memory t = new address[](3);
        bytes[] memory p = new bytes[](3);
        (t[0], p[0]) = (address(rc), abi.encodeCall(RouteCoins.buy, (coin, amount, 0, _now(), address(inside))));
        (t[1], p[1]) = (coin, abi.encodeCall(IERC20.approve, (address(rc), type(uint256).max)));
        (t[2], p[2]) = (address(rc), abi.encodeCall(RouteCoins.sell, (coin, 1 ether, 0, _now(), address(inside))));
        inside.run(t, p);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Trading), "reopened, a sliver short");
        (,,, uint256 c) = rc.curveOf(coin);
        assertEq(c, rc.HELD() + 1 ether);

        _buyCurve(bob, coin, 1000 ether); // the next honest buy fills and graduates
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(IERC20(coin).balanceOf(lister), listerCoins);
        // Sold back at once, the attacker's coins return less than it paid.
        uint256 attackerCoins = IERC20(coin).balanceOf(address(inside));
        vm.startPrank(address(inside));
        uint256 back = rc.sell(coin, attackerCoins, 0, _now(), address(inside));
        vm.stopPrank();
        assertLt(unb.balanceOf(address(inside)), unb0);
        assertGt(back, 0);
    }

    /// `graduate` stays open to anyone, outside any unlock.
    function test_anyone_graduates_a_sold_out_coin() public {
        _fillInside();
        vm.prank(stranger);
        rc.graduate(coin);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(unb.balanceOf(stranger), 0);
    }

    /// Audit Medium 2 and brief Part 3 item 2, end to end through `RouteCoins` with the real pool: fill, graduate in the
    /// filling buy, buy and sell in the pool with the minimum and deadline forwarded. No curve fee is charged on the
    /// pool trades, the position earns the pool's fee, and the forced fill unwound at once nets less than it cost.
    function test_fill_graduate_and_round_trip_in_the_pool_through_route_coins() public {
        uint256 amount = _fillAmount(coin) + 1 ether;
        _fund(alice, amount);
        uint256 before = unb.balanceOf(alice);
        vm.prank(alice);
        uint256 got = rc.buy(coin, amount, 0, _now(), alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        uint256 spent = before - unb.balanceOf(alice);
        uint256 fees = rc.feesOf(platform);

        (uint256 q,,,) = rc.quoteBuy(coin, 10_000 ether);
        assertEq(q, grad.quoteBuy(coin, 10_000 ether));
        vm.prank(alice);
        vm.expectRevert(); // the pool's slippage check, forwarded
        rc.buy(coin, 10_000 ether, q + 1, _now(), alice);
        _fund(bob, 10_000 ether);
        vm.prank(bob);
        assertEq(rc.buy(coin, 10_000 ether, q, _now(), bob), q);
        assertEq(rc.lastTradeAt(coin), _now());

        vm.startPrank(alice);
        IERC20(coin).approve(address(rc), got);
        (uint256 s,) = rc.quoteSell(coin, got);
        uint256 back = rc.sell(coin, got, s, _now(), alice);
        vm.stopPrank();
        assertEq(back, s);
        assertLt(back, spent); // the forced fill unwound in the pool nets less than it cost
        assertEq(rc.feesOf(platform), fees); // no curve fee on pool trades
        assertEq(unb.allowance(address(rc), address(grad)), 0);
        assertEq(IERC20(coin).allowance(address(rc), address(grad)), 0);
        assertEq(unb.balanceOf(address(rc)), fees);

        grad.collectFees(coin);
        assertGt(stakes.gotUnb(coin) + stakes.gotCoins(coin), 0); // the pool's fee, to the stakers' contract
        uint128 seeded;
        (seeded,) = grad.seededOf(coin);
        assertEq(grad.liquidityOf(coin), seeded); // and the position never moved
    }
}
