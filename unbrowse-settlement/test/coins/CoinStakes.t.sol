// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {ICoinSettlement, ICoinStakes, IRouteCoins} from "../../src/coins/ICoins.sol";
import {StackBase} from "./utils/StackBase.sol";

/// @notice Every function of `CoinStakes` and every revert, at the spec's numbers.
contract CoinStakesTest is StackBase {
    bytes32 private constant E = keccak256("entry");
    bytes32 private constant SITE = keccak256("site.example");
    uint256 private constant R = 1_000_000; // a route share of 1 USDC

    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private stranger = makeAddr("stranger");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        _buy(alice, coin, 1_000_000 ether);
        _buy(bob, coin, 500_000 ether);
    }

    // ─────────────────────────────────────────────────────────────── helpers

    function _stake(address who, uint256 amount, uint64 delay) private {
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), amount);
        stakes.stake(coin, amount, delay);
        vm.stopPrank();
    }

    /// A counting line `payer` paid and `server` served: checks both when they are two parties.
    function _note(address payer, address server) private {
        uint64 ep = settlement.epoch();
        vm.prank(address(settlement));
        stakes.noteLine(E, payer, server, ep, true, true);
    }

    function _payHolders(uint256 routeShare) private returns (uint256 toHolders) {
        usdc.mint(address(this), routeShare);
        usdc.approve(address(stakes), routeShare);
        toHolders = stakes.payHolders(coin, routeShare);
    }

    function _nextEpoch() private {
        _warpBy(1 days);
    }

    // ─────────────────────────────────────────────────────────────── constructor

    function test_constructor_reads_the_deployment() public view {
        assertEq(address(stakes.COINS()), address(rc));
        assertEq(address(stakes.USDC()), address(usdc));
        assertEq(address(stakes.UNB()), address(unb));
        assertEq(stakes.FETCH(), address(fetch));
        assertEq(stakes.BOUNTIES(), address(bounties));
        assertEq(stakes.GRADUATION(), address(graduation));
        assertEq(stakes.SUPPLY(), scale.supply);
        assertEq(stakes.DEFAULT_DELAY(), 1 days);
        assertEq(stakes.MAX_LOTS(), 8);
    }

    function test_constructor_refuses_zero_addresses_and_a_delay_past_the_type() public {
        IERC20 u = IERC20(address(usdc));
        ICoinSettlement st = ICoinSettlement(address(settlement));
        vm.expectRevert(CoinStakes.ZeroAddress.selector);
        new CoinStakes(IRouteCoins(address(0)), u, st, address(fetch), 1);
        vm.expectRevert(CoinStakes.ZeroAddress.selector);
        new CoinStakes(rc, IERC20(address(0)), st, address(fetch), 1);
        vm.expectRevert(CoinStakes.ZeroAddress.selector);
        new CoinStakes(rc, u, ICoinSettlement(address(0)), address(fetch), 1);
        vm.expectRevert(CoinStakes.ZeroAddress.selector);
        new CoinStakes(rc, u, st, address(0), 1);
        vm.expectRevert(CoinStakes.BadDelay.selector);
        new CoinStakes(rc, u, st, address(fetch), uint64(type(uint32).max) + 1);
    }

    // ─────────────────────────────────────────────────────────────── stake

    /// `coin.stake`: staked coins earn from the next epoch close, never in the epoch they are staked.
    function test_a_stake_earns_from_the_next_epoch_only() public {
        _note(alice, lister); // checks alice (and lister, who served its own listing)
        _stake(alice, 1000 ether, 1 days);
        ICoinStakes.Lot memory l = _lot(coin, alice, 1 days);
        assertEq(l.pending, 1000 ether);
        assertEq(l.earning, 0);
        assertEq(l.pendingFrom, settlement.epoch() + 1);
        assertEq(stakes.earningOf(coin), 0);
        assertEq(_payHolders(R), 0); // a payout in the staking epoch pays it nothing
        _nextEpoch();
        assertEq(stakes.earningOf(coin), 1000 ether);
        uint256 paid = _payHolders(R);
        assertEq(paid, R * 1000 ether / scale.supply);
        (uint256 owed,,) = stakes.owedOf(coin, alice);
        assertEq(owed, paid);
        assertEq(stakes.totalStaked(coin), 1000 ether);
    }

    function test_stake_refuses_bad_terms() public {
        vm.startPrank(alice);
        IERC20(coin).approve(address(stakes), type(uint256).max);
        vm.expectRevert(CoinStakes.ZeroAmount.selector);
        stakes.stake(coin, 0, 1 days);
        vm.expectRevert(CoinStakes.BadDelay.selector);
        stakes.stake(coin, 1, uint64(type(uint32).max) + 1);
        vm.expectRevert(CoinStakes.UnknownCoin.selector);
        stakes.stake(address(unb), 1, 1 days);
        for (uint64 d = 1; d <= 8; ++d) {
            stakes.stake(coin, 1, d);
        }
        vm.expectRevert(CoinStakes.TooManyLots.selector);
        stakes.stake(coin, 1, 9);
        stakes.stake(coin, 1, 8); // an existing delay still takes more
        vm.stopPrank();
        assertEq(stakes.lotsOf(coin, alice).length, 8);
    }

    function test_lots_of_one_delay_are_one_lot() public {
        _stake(alice, 100 ether, 1 days);
        _stake(alice, 50 ether, 1 days);
        _nextEpoch();
        _stake(alice, 25 ether, 1 days);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, alice);
        assertEq(lots.length, 1);
        assertEq(lots[0].earning, 150 ether);
        assertEq(lots[0].pending, 25 ether);
    }

    // ─────────────────────────────────────────────────────────────── stakeFor and the fetch delay

    function test_only_the_fetch_and_bounty_contracts_stake_for_a_wallet() public {
        vm.prank(stranger);
        vm.expectRevert(CoinStakes.NotAllowed.selector);
        stakes.stakeFor(coin, alice, 1);
        vm.prank(alice);
        vm.expectRevert(CoinStakes.NotAllowed.selector);
        stakes.stakeFor(coin, alice, 1);
    }

    function test_stake_for_uses_the_wallets_own_fetch_delay() public {
        assertEq(stakes.fetchDelayOf(alice), 1 days);
        _stakeForAs(address(fetch), alice, 10 ether);
        assertEq(_lot(coin, alice, 1 days).pending, 10 ether);
        vm.prank(alice);
        stakes.setFetchDelay(7 days);
        assertEq(stakes.fetchDelayOf(alice), 7 days);
        _stakeForAs(address(bounties), alice, 5 ether);
        assertEq(_lot(coin, alice, 7 days).pending, 5 ether);
        vm.prank(alice);
        stakes.setFetchDelay(0);
        assertEq(stakes.fetchDelayOf(alice), 0);
        vm.prank(alice);
        vm.expectRevert(CoinStakes.BadDelay.selector);
        stakes.setFetchDelay(uint64(type(uint32).max) + 1);
    }

    function test_stake_for_a_wallet_whose_lots_are_full_sends_the_coins_unstaked() public {
        for (uint64 d = 1; d <= 8; ++d) {
            _stake(alice, 1, d);
        }
        uint256 held = IERC20(coin).balanceOf(alice);
        assertFalse(_stakeForAs(address(fetch), alice, 10 ether));
        assertEq(IERC20(coin).balanceOf(alice), held + 10 ether);
        assertEq(stakes.lotsOf(coin, alice).length, 8);
    }

    /// The model's `g_a_dust_bounty_lengthens_a_listers_exit`, designed out: a grant goes to the wallet's own fetch-delay
    /// lot and touches no lot the holder chose, staking or unstaking.
    function test_a_grant_never_lengthens_or_relocks_a_holders_lot() public {
        _stake(alice, 300 ether, 1 hours);
        _stake(alice, 200 ether, 1 hours);
        vm.prank(alice);
        stakes.requestUnstake(coin, 1 hours, 200 ether);
        ICoinStakes.Lot memory before = _lot(coin, alice, 1 hours);
        _warpBy(30 minutes);
        _stakeForAs(address(bounties), alice, 1); // a dust grant
        _stakeForAs(address(fetch), alice, 1 ether);
        ICoinStakes.Lot memory afterwards = _lot(coin, alice, 1 hours);
        assertEq(afterwards.readyAt, before.readyAt);
        assertEq(afterwards.unstaking, before.unstaking);
        assertEq(afterwards.earning + afterwards.pending, before.earning + before.pending);
        // Even a grant into that very lot (the holder made it its fetch delay) moves no clock and no coin asked back.
        vm.prank(alice);
        stakes.setFetchDelay(1 hours);
        _stakeForAs(address(bounties), alice, 1);
        assertEq(_lot(coin, alice, 1 hours).readyAt, before.readyAt);
        assertEq(_lot(coin, alice, 1 hours).unstaking, before.unstaking);
        _warpBy(30 minutes);
        vm.prank(alice);
        assertEq(stakes.withdraw(coin, 1 hours), 200 ether); // an hour after asking, as chosen
    }

    // ─────────────────────────────────────────────────────────────── unstake and withdraw

    function test_unstaking_takes_the_newest_coins_and_stops_earning_at_once() public {
        _note(alice, lister);
        _stake(alice, 600 ether, 1 days);
        _nextEpoch();
        _stake(alice, 400 ether, 1 days); // pending: earns from the next epoch
        vm.prank(alice);
        stakes.requestUnstake(coin, 1 days, 300 ether); // all from the pending 400
        ICoinStakes.Lot memory l = _lot(coin, alice, 1 days);
        assertEq(l.earning, 600 ether);
        assertEq(l.pending, 100 ether);
        assertEq(stakes.earningOf(coin), 600 ether);
        vm.prank(alice);
        stakes.requestUnstake(coin, 1 days, 300 ether); // 100 pending, then 200 earning
        l = _lot(coin, alice, 1 days);
        assertEq(l.earning, 400 ether);
        assertEq(l.pending, 0);
        assertEq(l.unstaking, 600 ether);
        assertEq(l.readyAt, _now() + 1 days);
        assertEq(stakes.earningOf(coin), 400 ether); // at once
        uint256 paid = _payHolders(R);
        assertEq(paid, R * 400 ether / scale.supply);
        (uint256 owed,,) = stakes.owedOf(coin, alice);
        assertEq(owed, paid); // the unstaking coins earned nothing
        assertEq(stakes.totalStaked(coin), 400 ether);
    }

    function test_unstake_refuses_bad_terms() public {
        _stake(alice, 100 ether, 1 days);
        vm.startPrank(alice);
        vm.expectRevert(CoinStakes.ZeroAmount.selector);
        stakes.requestUnstake(coin, 1 days, 0);
        vm.expectRevert(CoinStakes.NoLot.selector);
        stakes.requestUnstake(coin, 2 days, 1);
        vm.expectRevert(CoinStakes.MoreThanStaked.selector);
        stakes.requestUnstake(coin, 1 days, 100 ether + 1);
        vm.stopPrank();
        vm.prank(stranger); // nobody unstakes another wallet's lot
        vm.expectRevert(CoinStakes.NoLot.selector);
        stakes.requestUnstake(coin, 1 days, 1);
    }

    function test_withdraw_returns_coins_after_the_lots_own_delay() public {
        _stake(alice, 100 ether, 3 hours);
        _stake(alice, 50 ether, 1 days);
        vm.startPrank(alice);
        stakes.requestUnstake(coin, 3 hours, 100 ether);
        stakes.requestUnstake(coin, 1 days, 10 ether);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.NotReady.selector, uint64(_now() + 3 hours)));
        stakes.withdraw(coin, 3 hours);
        vm.stopPrank();
        _warpBy(3 hours);
        uint256 held = IERC20(coin).balanceOf(alice);
        vm.startPrank(alice);
        assertEq(stakes.withdraw(coin, 3 hours), 100 ether); // the day lot's longer delay doesn't hold it
        assertEq(IERC20(coin).balanceOf(alice), held + 100 ether);
        assertEq(stakes.lotsOf(coin, alice).length, 1); // the emptied lot is gone
        vm.expectRevert(CoinStakes.NoLot.selector);
        stakes.withdraw(coin, 3 hours);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.NotReady.selector, uint64(_now() - 3 hours + 1 days)));
        stakes.withdraw(coin, 1 days);
        vm.stopPrank();
    }

    function test_withdraw_with_nothing_asked_back_reverts() public {
        _stake(alice, 100 ether, 1 days);
        vm.prank(alice);
        vm.expectRevert(CoinStakes.ZeroAmount.selector);
        stakes.withdraw(coin, 1 days);
    }

    function test_asking_again_restarts_only_that_lots_clock() public {
        _stake(alice, 100 ether, 1 hours);
        _stake(alice, 100 ether, 2 hours);
        vm.startPrank(alice);
        stakes.requestUnstake(coin, 2 hours, 10 ether);
        uint64 twoReady = _lot(coin, alice, 2 hours).readyAt;
        stakes.requestUnstake(coin, 1 hours, 10 ether);
        _warpBy(30 minutes);
        stakes.requestUnstake(coin, 1 hours, 10 ether);
        vm.stopPrank();
        assertEq(_lot(coin, alice, 1 hours).readyAt, _now() + 1 hours);
        assertEq(_lot(coin, alice, 2 hours).readyAt, twoReady);
    }

    // ─────────────────────────────────────────────────────────────── noteLine and reportFailed

    function test_only_settlement_notes_lines() public {
        vm.prank(stranger);
        vm.expectRevert(CoinStakes.NotAllowed.selector);
        stakes.noteLine(E, alice, lister, 1, true, true);
    }

    /// `coin.check`: a counting passed line served by another party checks the payer, and the server when the server is
    /// the entry's credited contributor.
    function test_a_counting_line_checks_the_payer_and_a_serving_contributor() public {
        _note(alice, lister);
        assertTrue(stakes.checked(E, alice));
        assertTrue(stakes.checked(E, lister));
        _note(bob, alice); // a seeder that is not the contributor serves bob
        assertTrue(stakes.checked(E, bob));
        (bool passed, uint64 ep) = stakes.latestPassed(E, bob);
        assertTrue(passed);
        assertEq(ep, settlement.epoch());
    }

    /// `controllerOf`: a line between two wallets of one party checks nobody.
    function test_a_line_within_one_party_checks_nobody() public {
        settlement.join(alice, lister);
        _note(alice, lister);
        assertFalse(stakes.checked(E, alice));
        assertFalse(stakes.checked(E, lister));
        (bool passed,) = stakes.latestPassed(E, alice);
        assertTrue(passed); // its own latest call still passed
    }

    function test_a_line_that_does_not_count_changes_neither_flag_nor_check() public {
        vm.startPrank(address(settlement));
        stakes.noteLine(E, alice, lister, 5, false, true);
        stakes.noteLine(E, alice, lister, 6, true, false); // passed but under the route fee (R4.33)
        vm.stopPrank();
        (bool passed, uint64 ep) = stakes.latestPassed(E, alice);
        assertFalse(passed);
        assertEq(ep, 5);
        assertFalse(stakes.checked(E, alice));
    }

    function test_a_late_claim_of_an_earlier_line_never_overwrites_a_later_one() public {
        vm.startPrank(address(settlement));
        stakes.noteLine(E, alice, lister, 9, false, true);
        stakes.noteLine(E, alice, lister, 8, true, true);
        vm.stopPrank();
        (bool passed, uint64 ep) = stakes.latestPassed(E, alice);
        assertFalse(passed);
        assertEq(ep, 9);
        assertTrue(stakes.checked(E, alice)); // the counting line still checked it: a check never lapses
    }

    /// A failure report changes only the reporter's own flag.
    function test_a_report_of_failure_changes_only_the_reporters_flag() public {
        _note(alice, lister);
        _note(bob, lister);
        vm.prank(bob);
        stakes.reportFailed(E);
        (bool a,) = stakes.latestPassed(E, alice);
        (bool b,) = stakes.latestPassed(E, bob);
        assertTrue(a);
        assertFalse(b);
        assertTrue(stakes.checked(E, bob));
    }

    // ─────────────────────────────────────────────────────────────── income

    function test_pay_holders_takes_the_earning_coins_part_of_the_fixed_supply() public {
        _note(alice, lister);
        _stake(alice, 1000 ether, 1 days);
        _stake(bob, 3000 ether, 1 days); // bob unchecked: not paid, and not counted
        _nextEpoch();
        uint256 before = usdc.balanceOf(address(this));
        usdc.mint(address(this), R);
        usdc.approve(address(stakes), R);
        uint256 paid = stakes.payHolders(coin, R);
        assertEq(paid, R * 1000 ether / scale.supply);
        assertEq(usdc.balanceOf(address(this)), before + R - paid); // the rest stays with the caller to buy
        (uint256 owedB,,) = stakes.owedOf(coin, bob);
        assertEq(owedB, 0);
    }

    function test_pay_holders_with_nobody_earning_takes_nothing() public {
        assertEq(stakes.payHolders(coin, R), 0);
        assertEq(stakes.payHolders(address(0xBEEF), R), 0);
    }

    function test_a_check_starts_earning_from_then_and_never_pays_the_past() public {
        _stake(alice, 1000 ether, 1 days);
        _note(bob, lister);
        _stake(bob, 1000 ether, 1 days);
        _nextEpoch();
        _payHolders(R); // only bob is checked
        _note(alice, lister);
        (uint256 owedA,,) = stakes.owedOf(coin, alice);
        assertEq(owedA, 0);
        uint256 paid = _payHolders(R);
        assertEq(paid, R * 2000 ether / scale.supply);
        (owedA,,) = stakes.owedOf(coin, alice);
        assertEq(owedA, R * 1000 ether / scale.supply);
    }

    function test_claim_pays_what_was_earned_and_nothing_twice() public {
        _note(alice, lister);
        _stake(alice, 1000 ether, 1 days);
        _nextEpoch();
        uint256 paid = _payHolders(R);
        vm.prank(alice);
        (uint256 u,,) = stakes.claim(coin);
        assertEq(u, paid);
        assertEq(usdc.balanceOf(alice), paid);
        vm.prank(alice);
        vm.expectRevert(CoinStakes.NothingOwed.selector);
        stakes.claim(coin);
    }

    function test_pool_fees_wait_for_earning_stake_then_are_shared() public {
        _mintUnb(address(graduation), 10 ether);
        vm.prank(alice);
        IERC20(coin).transfer(address(graduation), 4 ether);
        vm.expectRevert(CoinStakes.NotAllowed.selector);
        stakes.addPoolFees(coin, 1, 1);
        graduation.payFees(address(stakes), coin, 5 ether, 2 ether); // nobody earning
        (uint256 wu, uint256 wc) = stakes.waitingOf(coin);
        assertEq(wu, 5 ether);
        assertEq(wc, 2 ether);
        _note(alice, lister);
        _stake(alice, 1000 ether, 1 days);
        _nextEpoch();
        graduation.payFees(address(stakes), coin, 5 ether, 2 ether);
        (wu, wc) = stakes.waitingOf(coin);
        assertEq(wu + wc, 0);
        (, uint256 owedUnb, uint256 owedCoins) = stakes.owedOf(coin, alice);
        assertEq(owedUnb, 10 ether);
        assertEq(owedCoins, 4 ether);
        uint256 coinsBefore = IERC20(coin).balanceOf(alice);
        vm.prank(alice);
        stakes.claim(coin);
        assertEq(unb.balanceOf(alice), 10 ether);
        assertEq(IERC20(coin).balanceOf(alice), coinsBefore + 4 ether);
    }

    function test_pool_fees_refuse_a_non_coin() public {
        vm.prank(address(graduation));
        vm.expectRevert(CoinStakes.UnknownCoin.selector);
        stakes.addPoolFees(address(0xBEEF), 0, 0);
    }

    // ─────────────────────────────────────────────────────────────── proportion (F6)

    /// The model's `a_stake_earns_in_proportion_to_its_size` (F6's fix): every staker earns its size times the
    /// per-coin rate, rounded down, however small; together they never get more than was paid in.
    function testFuzz_a_stake_earns_in_proportion_to_its_size(uint256 a, uint256 b, uint256 share, uint8 payouts)
        public
    {
        a = bound(a, 1, IERC20(coin).balanceOf(alice));
        b = bound(b, 1, IERC20(coin).balanceOf(bob));
        share = bound(share, 1, 1e12);
        uint256 n = bound(payouts, 1, 8);
        _note(alice, lister);
        _note(bob, lister);
        _stake(alice, a, 1 days);
        _stake(bob, b, 1 days);
        _nextEpoch();
        uint256 paid;
        for (uint256 i; i < n; ++i) {
            paid += _payHolders(share);
        }
        (uint256 oa,,) = stakes.owedOf(coin, alice);
        (uint256 ob,,) = stakes.owedOf(coin, bob);
        assertLe(oa + ob, paid);
        assertLe(oa, n * share * a / scale.supply);
        assertLe(ob, n * share * b / scale.supply);
        assertLe(paid - oa - ob, 2 * n); // the dust: under a unit per holder per payout
        assertEq(usdc.balanceOf(address(stakes)), paid);
    }

    // ─────────────────────────────────────────────────────────────── helpers

    /// The fetch or bounty contract stakes for `wallet` coins it bought (here: coins bob sold it).
    function _stakeForAs(address caller, address wallet, uint256 amount) private returns (bool staked) {
        vm.prank(bob);
        IERC20(coin).transfer(caller, amount);
        vm.startPrank(caller);
        IERC20(coin).approve(address(stakes), amount);
        staked = stakes.stakeFor(coin, wallet, amount);
        vm.stopPrank();
    }
}
