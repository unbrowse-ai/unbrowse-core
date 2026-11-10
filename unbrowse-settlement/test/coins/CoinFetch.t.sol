// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinState, ICoinFetch, ICoinSettlement, ICoinStakes} from "../../src/coins/ICoins.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {StackBase} from "./utils/StackBase.sol";
import {MockGraduation} from "./utils/CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./utils/StackMocks.sol";

/// @notice Every function of `CoinFetch` and every revert; a claim's line under every state of the pool and the
///         curve; the sandwich bound (brief Part 3 items 4 and 24).
contract CoinFetchTest is StackBase {
    struct LineEvent {
        bytes32 entryId;
        address payer;
        uint256 usdc;
        uint256 toHolders;
        uint256 coins;
    }

    bytes32 private constant E = keccak256("entry");
    bytes32 private constant E2 = keccak256("entry two");
    bytes32 private constant SITE = keccak256("site.example");

    address private lister = makeAddr("lister");
    address private lister2 = makeAddr("lister2");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private mallory = makeAddr("mallory");
    address private keeper = makeAddr("keeper");
    address private coin;
    uint256 private route;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _list(E2, lister2, SITE);
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours); // older than a window: its price has stood since launch
        route = scale.linePrice * ROUTE_BPS / 10_000;
    }

    // ─────────────────────────────────────────────────────────────── constructor

    function test_constructor_wires_and_checks() public {
        assertEq(address(fetch.SETTLEMENT()), address(settlement));
        assertEq(address(fetch.COINS()), address(rc));
        assertEq(address(fetch.STAKES()), address(stakes));
        assertEq(address(fetch.POOL()), address(pool));
        assertEq(address(fetch.UNB()), address(unb));
        assertEq(fetch.FETCH_GAS(), 1_500_000);
        assertEq(fetch.MAX_DRIFT_BPS(), 100);
        assertEq(fetch.WINDOW(), 15 minutes);

        CoinFetch.Config memory c = _config();
        c.pool = IUnbPool(address(0));
        vm.expectRevert(CoinFetch.ZeroAddress.selector);
        new CoinFetch(c);
        c = _config();
        c.pool = new MockUnbPool(IERC20(address(new MockUSDC())), IERC20(address(unb))); // another USDC
        _expectBadConfig(c);
        _expectBadConfig(_config()); // the stakes contract names another fetch
        c = _configForFreshStakes();
        c.window = 4 minutes; // under the snipe window: a fetch could pay the snipe tax
        _expectBadConfig(c);
        c = _configForFreshStakes();
        c.maxDriftBps = 10_000;
        _expectBadConfig(c);
        c = _configForFreshStakes();
        c.fetchGas = 0;
        _expectBadConfig(c);
        new CoinFetch(_configForFreshStakes()); // and with everything right, it deploys
    }

    // ─────────────────────────────────────────────────────────────── onLine

    function test_only_settlement_calls_on_line_and_it_must_be_funded() public {
        vm.prank(mallory);
        vm.expectRevert(CoinFetch.NotSettlement.selector);
        fetch.onLine(E, alice, route);
        vm.startPrank(address(settlement));
        vm.expectRevert(CoinFetch.ZeroAddress.selector);
        fetch.onLine(E, address(0), route);
        fetch.onLine(E, alice, 0); // nothing to do
        vm.expectRevert(CoinFetch.NotFunded.selector); // Settlement sends the USDC first
        fetch.onLine(E, alice, route);
        vm.stopPrank();
    }

    /// `coin.fetch-pays`, `coin.fetch-buys`, `coin.fetch-stakes`: earlier stake is paid its part of the fixed supply,
    /// and the rest buys the coin for the payer, staked in its fetch-delay lot.
    function test_a_line_pays_earlier_stake_then_buys_and_stakes_for_the_payer() public {
        _buy(bob, coin, 10_000_000 ether);
        _stakeAll(bob, coin, 7 days);
        _checkAs(bob);
        _warpBy(1 days);
        uint256 earning = stakes.earningOf(coin);
        uint256 toHolders = route * earning / scale.supply;
        assertGt(toHolders, 0);
        uint256 unbOut = pool.quoteUnbOut(route - toHolders);
        (uint256 coins,,,) = rc.quoteBuy(coin, unbOut);
        _onLine(E, alice, LineEvent(E, alice, route, toHolders, coins));
        _checkAs(alice);
        assertEq(usdc.balanceOf(address(stakes)), toHolders);
        assertEq(_lot(coin, alice, 1 days).pending, coins);
        assertEq(usdc.balanceOf(address(fetch)), 0);
        assertEq(unb.balanceOf(address(fetch)), 0);
        assertEq(IERC20(coin).balanceOf(address(fetch)), 0);
        assertTrue(stakes.checked(E, alice)); // the line's own check comes after its payout
        (uint256 owedAlice,,) = stakes.owedOf(coin, alice);
        assertEq(owedAlice, 0);
    }

    /// `coin.split`: an entry with no coin pays the route's share to its credited contributor, by pull.
    function test_an_entry_with_no_coin_owes_its_contributor() public {
        usdc.mint(address(fetch), route);
        vm.expectEmit(true, true, false, true, address(fetch));
        emit ICoinFetch.ContributorOwed(E2, lister2, route);
        vm.prank(address(settlement));
        fetch.onLine(E2, alice, route);
        assertEq(fetch.owedOf(lister2), route);
        assertEq(fetch.accounted(), route);
        vm.prank(lister2);
        assertEq(fetch.withdraw(), route);
        assertEq(usdc.balanceOf(lister2), route);
        assertEq(fetch.accounted(), 0);
        vm.prank(lister2);
        vm.expectRevert(CoinFetch.NothingOwed.selector);
        fetch.withdraw();
    }

    function test_an_entry_with_no_contributor_waits_at_its_coins_address() public {
        bytes32 orphan = keccak256("orphan");
        settlement.setEntry(orphan, address(0), false);
        _pay(orphan, alice, lister, 1);
        assertEq(fetch.parked(rc.predict(orphan), alice), route);
    }

    /// The claim goes on whatever the pool does: it reverts, it quotes nothing steady, it burns every unit of gas it
    /// is given, or it pays less than it promised. The USDC parks for (coin, payer).
    function test_a_line_never_reverts_on_the_pools_state() public {
        MockUnbPool.Mode[4] memory modes =
            [MockUnbPool.Mode.Revert, MockUnbPool.Mode.Unsteady, MockUnbPool.Mode.Spin, MockUnbPool.Mode.Short];
        for (uint256 i; i < modes.length; ++i) {
            pool.setMode(modes[i]);
            uint256 parkedBefore = fetch.parked(coin, alice);
            uint256 g = gasleft();
            _pay(E, alice, lister, 1);
            assertLt(g - gasleft(), 1_500_000 + 400_000); // the pool can cost a claim its allowance and no more
            assertEq(fetch.parked(coin, alice), parkedBefore + route);
            assertEq(_staked(coin, alice), 0);
        }
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted());
    }

    /// A part too small to buy anything (the pool gives no UNB for it, even unsteadily) goes to the contributor.
    function test_a_part_too_small_to_buy_is_owed_to_the_contributor() public {
        pool.setMode(MockUnbPool.Mode.Dry);
        _pay(E, alice, lister, 1);
        assertEq(fetch.owedOf(lister), route);
        assertEq(fetch.parked(coin, alice), 0);
    }

    function test_a_line_never_reverts_on_the_curves_state() public {
        graduation.setMode(MockGraduation.Mode.Revert);
        _buy(bob, coin, 90_000_000 ether); // sells the curve out; graduation fails
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        _pay(E, alice, lister, 1);
        assertEq(fetch.parked(coin, alice), route);
        graduation.setMode(MockGraduation.Mode.Ok);
        rc.graduate(coin);
        _pay(E, alice, lister, 1); // graduated: until RouteCoins trades in the pool, the buy waits
        assertEq(fetch.parked(coin, alice), 2 * route);
    }

    /// Brief Part 3 item 24: a claim that can't give the buy its whole allowance reverts whole, so an estimate always
    /// covers the buy (as Settlement's own swap does); a claim with enough runs.
    function test_a_claim_without_gas_for_the_buy_reverts_low_gas() public {
        usdc.mint(address(fetch), route);
        vm.prank(address(settlement));
        vm.expectRevert(CoinFetch.LowGas.selector);
        fetch.onLine{gas: 1_500_000}(E, alice, route);
        vm.prank(address(settlement));
        fetch.onLine{gas: 2_200_000}(E, alice, route);
        assertGt(_staked(coin, alice), 0);
    }

    // ─────────────────────────────────────────────────────────────── the sandwich bound (item 4)

    /// A coin younger than a window has no reference price, so a fetch on it waits; it also never pays the snipe tax.
    function test_a_young_coin_parks_until_it_has_a_window() public {
        address c2 = _launch(lister2, E2, 1_000_000 ether);
        _warpBy(10 minutes);
        _pay(E2, alice, lister2, 1);
        assertEq(fetch.parked(c2, alice), route);
        _warpBy(5 minutes);
        vm.prank(keeper);
        uint256 coins = fetch.completeBuy(c2, alice);
        assertEq(_lot(c2, alice, 1 days).pending, coins);
        assertEq(unb.balanceOf(keeper) + usdc.balanceOf(keeper) + IERC20(c2).balanceOf(keeper), 0);
    }

    /// Brief Part 3 item 4's test: a push in one block and the claim in the next. The price stands more than the drift
    /// above its time-weighted mean, so nothing is bought and the USDC parks; the pusher only pays fees.
    function test_fetch_buy_rejects_cross_block_manipulation() public {
        _pay(E, bob, lister, 1); // a normal fetch marks the coin's price
        _warpBy(20 minutes);
        fetch.poke(coin);
        uint256 got = _buy(mallory, coin, 2_000_000 ether); // block N: the push
        _warpBy(2);
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        assertGt(spot * 10_000, mean * 10_100);
        _pay(E, alice, lister, 1); // block N + 1: the claim
        assertEq(fetch.parked(coin, alice), route);
        assertEq(_staked(coin, alice), 0);
        _warpBy(2);
        uint256 back = _sellAll(mallory, coin); // block N + 2
        assertLt(back, 2_000_000 ether); // the round trip lost the curve's fees and gained nothing from alice
        assertGt(got, 0);
        _warpBy(15 minutes);
        fetch.completeBuy(coin, alice); // at the price that held
        assertGt(_staked(coin, alice), 0);
    }

    /// A push inside the drift lets the fetch buy, and it still doesn't pay: the fetch is too small to move the price
    /// as far as the pusher's fees, so the pusher ends with less UNB than it started with.
    function test_a_push_inside_the_drift_buys_and_still_costs_the_pusher() public {
        _pay(E, bob, lister, 1);
        _warpBy(20 minutes);
        fetch.poke(coin);
        _buy(mallory, coin, 100_000 ether);
        _warpBy(2);
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        assertLe(spot * 10_000, mean * 10_100);
        _pay(E, alice, lister, 1);
        assertGt(_staked(coin, alice), 0);
        uint256 back = _sellAll(mallory, coin);
        assertLt(back, 100_000 ether);
    }

    /// The same at a young coin: a sniper that buys right after launch pays the snipe tax, the fetch waits for a
    /// window, and the sniper's round trip loses.
    function test_a_sniper_gains_nothing_from_a_young_coins_fetch() public {
        address c2 = _launch(lister2, E2, 1_000_000 ether);
        _buy(mallory, c2, 1_000_000 ether); // half of it burned as snipe tax
        _pay(E2, alice, lister2, 1);
        assertEq(fetch.parked(c2, alice), route);
        _warpBy(1);
        assertLt(_sellAll(mallory, c2), 600_000 ether);
    }

    // ─────────────────────────────────────────────────────────────── completeBuy, poke

    function test_complete_buy_refuses_nothing_and_keeps_what_still_cant_buy() public {
        vm.expectRevert(CoinFetch.NothingParked.selector);
        fetch.completeBuy(coin, alice);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        _pay(E, alice, lister, 1);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Unsteady));
        fetch.completeBuy(coin, alice);
        assertEq(fetch.parked(coin, alice), route);
        pool.setMode(MockUnbPool.Mode.Ok);
        vm.expectEmit(true, true, false, false, address(fetch));
        emit ICoinFetch.BuyCompleted(coin, alice, route, 0);
        vm.prank(keeper);
        fetch.completeBuy(coin, alice);
        assertEq(fetch.parked(coin, alice), 0);
        assertGt(_staked(coin, alice), 0);
        assertEq(_staked(coin, keeper) + IERC20(coin).balanceOf(keeper), 0);
        assertEq(fetch.accounted(), 0);
    }

    function test_only_this_contract_runs_its_own_buy() public {
        vm.prank(mallory);
        vm.expectRevert(CoinFetch.NotSelf.selector);
        fetch.buyFor(coin, mallory, 1);
    }

    function test_poke_marks_a_reference_a_window_on() public {
        address c2 = _launch(lister2, E2, 1_000_000 ether);
        fetch.poke(c2);
        _buy(bob, c2, 1000 ether);
        (uint256 mean,) = fetch.referenceOf(c2);
        assertEq(mean, 0); // no mark a window old yet
        _warpBy(15 minutes);
        _buy(bob, c2, 1000 ether);
        (mean,) = fetch.referenceOf(c2);
        assertGt(mean, 0);
        fetch.poke(address(0xBEEF)); // not a coin: nothing to mark
    }

    // ─────────────────────────────────────────────────────────────── self-payment, re-entry

    /// The model's rule: a payer that is the lister's own party still pays a whole line and gets its buy; it gives up
    /// the site's and the burn's 35%, and its own line checks nobody.
    function test_a_lister_paying_its_own_entry_is_an_ordinary_line() public {
        settlement.join(mallory, lister);
        _pay(E, mallory, lister, 1);
        assertGt(_staked(coin, mallory), 0);
        assertFalse(stakes.checked(E, mallory));
        assertFalse(stakes.checked(E, lister));
    }

    function test_a_pool_that_re_enters_gets_nowhere() public {
        bytes[] memory calls = new bytes[](5);
        calls[0] = abi.encodeCall(CoinFetch.onLine, (E, mallory, 1));
        calls[1] = abi.encodeCall(CoinFetch.completeBuy, (coin, alice));
        calls[2] = abi.encodeCall(CoinFetch.buyFor, (coin, mallory, 1));
        calls[3] = abi.encodeCall(CoinFetch.poke, (coin));
        calls[4] = abi.encodeCall(CoinFetch.withdraw, ());
        pool.arm(address(fetch), calls);
        pool.setMode(MockUnbPool.Mode.Reenter);
        _pay(E, alice, lister, 1);
        assertEq(pool.reentered(), 0);
        assertEq(pool.errorCount(), 5);
        assertEq(bytes4(pool.errors(0)), ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector);
        assertEq(bytes4(pool.errors(1)), ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector);
        assertEq(bytes4(pool.errors(2)), CoinFetch.NotSelf.selector);
        assertEq(bytes4(pool.errors(3)), ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector);
        assertGt(_staked(coin, alice), 0); // and the line's own buy went through
    }

    // ─────────────────────────────────────────────────────────────── helpers

    /// Settlement's call, expecting `LinePaid` with the given values.
    function _onLine(bytes32 entryId, address payer, LineEvent memory ev) private {
        usdc.mint(address(fetch), route);
        vm.expectEmit(true, true, false, true, address(fetch));
        emit ICoinFetch.LinePaid(ev.entryId, ev.payer, ev.usdc, ev.toHolders, ev.coins);
        vm.prank(address(settlement));
        fetch.onLine(entryId, payer, route);
    }

    function _checkAs(address who) private {
        uint64 ep = settlement.epoch();
        vm.prank(address(settlement));
        stakes.noteLine(E, who, lister, ep, true, true);
    }

    function _config() private view returns (CoinFetch.Config memory) {
        return CoinFetch.Config(settlement, rc, stakes, pool, IERC20(address(usdc)), 1_500_000, 100, 15 minutes);
    }

    /// A config whose stakes contract names the fetch about to be deployed, so only the field under test can fail.
    function _configForFreshStakes() private returns (CoinFetch.Config memory c) {
        address next = vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1);
        CoinStakes s = new CoinStakes(rc, IERC20(address(usdc)), ICoinSettlement(address(settlement)), next, 1 days);
        c = _config();
        c.stakes = ICoinStakes(address(s));
    }

    function _expectBadConfig(CoinFetch.Config memory c) private {
        vm.expectRevert(CoinFetch.BadConfig.selector);
        new CoinFetch(c);
    }
}

/// @notice The buy that sells a curve out, at the model's small numbers: it can't run inside a claim (graduation needs
///         more gas than a fetch has), so it parks; a keeper with the gas completes it, the coin graduates, and the UNB
///         the buy didn't need goes back to the payer.
contract CoinFetchFillTest is StackBase {
    bytes32 private constant E = keccak256("entry");

    function test_a_buy_that_sells_the_curve_out_parks_then_completes_and_returns_the_rest() public {
        vm.warp(1_799_971_200);
        _deployStack(_modelScale());
        address lister = makeAddr("lister");
        address alice = makeAddr("alice");
        _list(E, lister, keccak256("r1"));
        address coin = _launch(lister, E, 300);
        _warpBy(1 hours);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        uint256 big = 10_000 * 10_000 / ROUTE_BPS; // lines whose route share is 10,000 USDC units
        scale.linePrice = big;
        _pay(E, alice, lister, 1); // parks: no steady quote
        uint256 parked = fetch.parked(coin, alice);
        assertGt(parked, 9900);
        pool.setMode(MockUnbPool.Mode.Ok);
        fetch.completeBuy(coin, alice);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
        assertEq(_staked(coin, alice), rc.SUPPLY() - rc.HELD() - IERC20(coin).balanceOf(lister));
        assertGt(unb.balanceOf(alice), 0); // what the filling buy did not need
        assertEq(unb.balanceOf(address(fetch)), 0);
    }
}
