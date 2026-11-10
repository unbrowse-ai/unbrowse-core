// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {RouteCoin} from "../../src/coins/RouteCoin.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {TestUNB} from "../utils/TestUNB.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {FeeOnTransferUNB, MockGraduation, ReentrantUNB, SilentReceiver} from "./utils/CoinsMocks.sol";

/// @notice An attacker's own factory: clones RouteCoin's implementation at the same salt and arguments.
contract SquatFactory {
    function squat(address implementation, bytes32 entryId) external returns (address) {
        return Clones.cloneDeterministicWithImmutableArgs(implementation, abi.encode(entryId), entryId);
    }
}

/// @notice Brief Part 3 items 5, 7, 10 and 15, and the paths around graduation (items 2 and 8), against `RouteCoins`.
contract RouteCoinsAttacksTest is CoinsBase {
    // ─────────────────────────────────────────────────────────────── item 5: reentrancy

    /// A UNB that calls back into `RouteCoins` in the middle of a buy and of a sale gets nowhere: every entry point is
    /// behind one transient lock.
    function test_reentry_through_the_token_is_refused_everywhere() public {
        ReentrantUNB r = new ReentrantUNB();
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.unb = IERC20(address(r));
        rc = new RouteCoins(c);
        graduation.wire(address(rc), IERC20(address(r)));
        r.mint(lister, 1_000_000 ether);
        r.mint(address(r), 1_000_000 ether); // the token's own funds, to re-enter with
        vm.prank(lister);
        r.approve(address(rc), type(uint256).max);
        vm.prank(lister);
        (address coin, uint256 coins) = rc.launch(ENTRY, 100_000 ether, 0, _now(), lister);
        vm.prank(address(r));
        r.approve(address(rc), type(uint256).max);

        bytes[] memory calls = new bytes[](6);
        calls[0] = abi.encodeCall(RouteCoins.buy, (coin, 1 ether, 0, type(uint256).max, address(r)));
        calls[1] = abi.encodeCall(RouteCoins.sell, (coin, 1 ether, 0, type(uint256).max, address(r)));
        calls[2] = abi.encodeCall(RouteCoins.launch, (ENTRY2, 1 ether, 0, type(uint256).max, address(r)));
        calls[3] = abi.encodeCall(RouteCoins.graduate, (coin));
        calls[4] = abi.encodeCall(RouteCoins.withdrawFees, ());
        calls[5] = abi.encodeCall(RouteCoins.graduateFromTrade, (coin));

        // In a buy: the pull of UNB calls back.
        r.arm(address(rc), calls);
        vm.prank(lister);
        rc.buy(coin, 1000 ether, 0, _now(), lister);
        // In a sale: the payout of UNB calls back.
        r.arm(address(rc), calls);
        vm.startPrank(lister);
        IERC20(coin).approve(address(rc), coins);
        rc.sell(coin, coins / 2, 0, _now(), lister);
        vm.stopPrank();

        assertEq(r.succeeded(), 0);
        assertEq(r.errorCount(), 12);
        for (uint256 i; i < 12; ++i) {
            bytes4 expected = i % 6 == 5
                ? RouteCoins.NotSelf.selector
                : ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector;
            assertEq(bytes4(r.errors(i)), expected);
        }
    }

    /// A graduation contract that tries to re-enter during `seed` is refused; the buy stands and nothing moved.
    function test_a_graduation_that_re_enters_is_refused() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        graduation.setMode(MockGraduation.Mode.Reenter);
        _buy(alice, coin, _fillAmount(coin));
        assertFalse(graduation.reentered());
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        assertEq(IERC20(coin).balanceOf(address(graduation)), 0);
        vm.expectRevert(MockGraduation.Refused.selector); // the public retry holds the lock too
        rc.graduate(coin);
    }

    /// Route coins have no transfer hook: a contract receives them without being called.
    function test_coins_reach_a_contract_without_calling_it() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        SilentReceiver s = new SilentReceiver();
        _fund(alice, 1000 ether);
        vm.prank(alice);
        uint256 out = rc.buy(coin, 1000 ether, 0, _now(), address(s));
        assertEq(IERC20(coin).balanceOf(address(s)), out);
    }

    // ─────────────────────────────────────────────────────────────── item 10: fee-on-transfer UNB

    function test_a_fee_on_transfer_unb_is_refused_on_the_first_pull() public {
        FeeOnTransferUNB f = new FeeOnTransferUNB();
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.unb = IERC20(address(f));
        rc = new RouteCoins(c);
        f.mint(lister, 1000 ether);
        vm.startPrank(lister);
        f.approve(address(rc), type(uint256).max);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.UnbNotReceived.selector, 1000 ether, 990 ether));
        rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        vm.stopPrank();
        assertEq(rc.coinOf(ENTRY), address(0));
    }

    // ─────────────────────────────────────────────────────────────── item 7: donations

    /// UNB and coins sent to `RouteCoins` unasked change no quote, no reserve, no price, no sale cap, and not what
    /// graduation seeds: reserves are counted, never read from balances.
    function test_donations_change_nothing() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 100_000 ether);
        _warpBy(SNIPE_WINDOW);
        (uint256 u0, uint256 c0) = _reserves(coin);
        (uint256 qb,,,) = rc.quoteBuy(coin, 5000 ether);
        (uint256 qs,) = rc.quoteSell(coin, coins / 2);
        uint256 p0 = rc.priceOf(coin);
        uint256 fill0 = rc.quoteUnbForCoins(coin, c0 - rc.HELD());

        _fund(stranger, 50_000_000 ether);
        vm.prank(stranger);
        unb.transfer(address(rc), 50_000_000 ether);
        vm.prank(lister);
        IERC20(coin).transfer(address(rc), coins / 2);

        (uint256 u1, uint256 c1) = _reserves(coin);
        assertEq(u1, u0);
        assertEq(c1, c0);
        (uint256 qb1,,,) = rc.quoteBuy(coin, 5000 ether);
        assertEq(qb1, qb);
        (uint256 qs1,) = rc.quoteSell(coin, coins / 2);
        assertEq(qs1, qs);
        assertEq(rc.priceOf(coin), p0);
        assertEq(rc.quoteUnbForCoins(coin, c0 - rc.HELD()), fill0);

        (, uint256 used, uint256 fee, uint256 tax) = rc.quoteBuy(coin, fill0);
        _buy(alice, coin, fill0);
        assertEq(graduation.seededUnb(coin), u0 + used - fee - tax);
        assertEq(graduation.seededCoins(coin), rc.HELD());
        // The donations stay where they were sent, nobody's.
        assertEq(unb.balanceOf(address(rc)), rc.feesOf(platform) + 50_000_000 ether);
        assertEq(IERC20(coin).balanceOf(address(rc)), coins / 2);
    }

    // ─────────────────────────────────────────────────────────────── item 15: CREATE2 squatting and front-running

    function test_the_coin_lands_where_predicted_and_nowhere_else() public {
        address predicted = rc.predict(ENTRY);
        address predicted2 = rc.predict(ENTRY2);
        assertTrue(predicted != predicted2);
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _fund(bounties, 1000 ether);
        vm.prank(bounties);
        (address coin2,) = rc.launch(ENTRY2, 1000 ether, 0, _now(), bounties);
        assertEq(coin, predicted); // the same address whoever launches
        assertEq(coin2, predicted2);
    }

    /// A front-runner who copies the contributor's launch reverts, and the contributor's launch still lands.
    function test_a_front_run_launch_reverts_and_the_contributor_still_launches() public {
        _fund(stranger, 1000 ether);
        vm.prank(stranger);
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        rc.launch(ENTRY, 1000 ether, 0, _now(), stranger);
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        assertEq(coin, rc.predict(ENTRY));
    }

    /// Cloning the same implementation at the same salt from another factory lands elsewhere, and that clone can never
    /// mint: nobody but `RouteCoins` can occupy an entry's coin address or hold a supply of its coin.
    function test_a_squatters_clone_lands_elsewhere_and_cannot_mint() public {
        SquatFactory sf = new SquatFactory();
        address squat = sf.squat(rc.IMPLEMENTATION(), ENTRY);
        assertTrue(squat != rc.predict(ENTRY));
        assertEq(RouteCoin(squat).entryId(), ENTRY);
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(squat).initialize(SUPPLY);
        vm.prank(address(sf));
        vm.expectRevert(RouteCoin.NotFactory.selector);
        RouteCoin(squat).initialize(SUPPLY);
        assertEq(IERC20(squat).totalSupply(), 0);
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        assertEq(coin, rc.predict(ENTRY));
        assertEq(rc.entryOf(squat), bytes32(0)); // and RouteCoins knows nothing of it
    }

    /// Tokens sent to the predicted address before launch neither block the launch nor enter the curve.
    function test_funds_sent_to_the_coin_address_first_do_not_block_its_launch() public {
        address predicted = rc.predict(ENTRY);
        _fund(stranger, 1 ether);
        vm.prank(stranger);
        unb.transfer(predicted, 1 ether);
        vm.deal(predicted, 1 ether);
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        assertEq(coin, predicted);
        (uint256 u,) = _reserves(coin);
        assertEq(u, 990 ether);
    }

    // ─────────────────────────────────────────────────────────────── items 2 and 8: forcing graduation

    /// Filling the curve buys every coin left at the curve's own price and nothing more: graduation pays its caller
    /// nothing, and the filler cannot sell back into the curve to unwind (the pool's side is the graduation stage's).
    function test_a_forced_fill_gains_nothing_from_graduation() public {
        (address coin,) = _launch(lister, ENTRY, 1000 ether);
        _warpBy(SNIPE_WINDOW);
        uint256 fill = _fillAmount(coin);
        (uint256 q, uint256 used,,) = rc.quoteBuy(coin, fill);
        graduation.setMode(MockGraduation.Mode.Revert);
        _fund(alice, fill);
        vm.prank(alice);
        uint256 out = rc.buy(coin, fill, 0, _now(), alice);
        assertEq(out, q);
        assertEq(unb.balanceOf(alice), fill - used);

        graduation.setMode(MockGraduation.Mode.Ok);
        uint256 unbBefore = unb.balanceOf(alice);
        vm.prank(alice);
        rc.graduate(coin);
        assertEq(unb.balanceOf(alice), unbBefore);
        assertEq(IERC20(coin).balanceOf(alice), out);
        // Brief Part 3 item 2: unwinding in the pool at once returns less than the fill cost: the forced fill nets < 0.
        vm.startPrank(alice);
        IERC20(coin).approve(address(rc), out);
        uint256 back = rc.sell(coin, out, 0, _now(), alice);
        vm.stopPrank();
        assertLt(back, used);
    }

    // ─────────────────────────────────────────────────────────────── the snipe tax with a UNB that cannot burn

    function test_a_unb_without_burn_sends_the_tax_to_the_dead_address() public {
        TestUNB plain = new TestUNB(1_000_000 ether);
        RouteCoins.Config memory c = _config(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
        c.unb = IERC20(address(plain));
        rc = new RouteCoins(c);
        plain.transfer(lister, 1000 ether);
        plain.transfer(alice, 1000 ether);
        vm.prank(lister);
        plain.approve(address(rc), type(uint256).max);
        vm.prank(alice);
        plain.approve(address(rc), type(uint256).max);
        vm.prank(lister);
        (address coin,) = rc.launch(ENTRY, 1000 ether, 0, _now(), lister);
        vm.prank(alice);
        rc.buy(coin, 1000 ether, 0, _now(), alice);
        assertEq(plain.balanceOf(0x000000000000000000000000000000000000dEaD), 500 ether);
        assertEq(plain.balanceOf(address(rc)), 990 ether + 490 ether + rc.feesOf(platform));
    }

    // ─────────────────────────────────────────────────────────────── item 23: nothing taken at another's call

    /// No call by a stranger moves a holder's coins or UNB: the only pulls are from `msg.sender`.
    function test_no_call_takes_from_a_wallet_but_its_own() public {
        (address coin, uint256 coins) = _launch(lister, ENTRY, 100_000 ether);
        _fund(lister, 1000 ether); // lister has approved RouteCoins for UNB and holds coins
        vm.prank(lister);
        IERC20(coin).approve(address(rc), type(uint256).max);
        vm.startPrank(stranger);
        vm.expectRevert();
        rc.buy(coin, 1000 ether, 0, _now(), stranger); // pulls from the stranger, who has nothing
        vm.expectRevert();
        rc.sell(coin, coins, 0, _now(), stranger); // pulls the stranger's coins, not the lister's
        vm.stopPrank();
        assertEq(unb.balanceOf(lister), 1000 ether);
        assertEq(IERC20(coin).balanceOf(lister), coins);
    }
}
