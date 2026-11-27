// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {ICoinBounties, ICoinStakes} from "../../src/coins/ICoins.sol";
import {StackBase} from "./utils/StackBase.sol";
import {MockUnbPool} from "./utils/StackMocks.sol";
import {IUnbPoolMean} from "../../src/coins/IUnbPoolMean.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";

/// @notice Every function of `CoinBounties` and every revert; the limit fill; release by use and its cap (brief Part 3
///         items 19 and 20).
contract CoinBountiesTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant OTHER_SITE = keccak256("other.example");
    bytes32 private constant E = keccak256("entry");
    bytes32 private constant E2 = keccak256("entry two");
    bytes32 private constant E3 = keccak256("entry three");
    uint256 private constant AMOUNT = 1_000_000 ether;
    uint64 private constant TERM = 3 days;

    address private lister = makeAddr("lister");
    address private lister2 = makeAddr("lister2");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private mallory = makeAddr("mallory");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _list(E2, lister2, SITE);
        _list(E3, lister, OTHER_SITE);
    }

    function _post(uint256 amount, uint256 limit) private returns (uint256 id) {
        _fundUnb(poster, amount);
        vm.prank(poster);
        id = bounties.post(SITE, amount, limit, uint64(_now() + TERM));
    }

    function _confirm(uint256 id, bytes32 entryId) private {
        vm.prank(poster);
        bounties.confirm(id, entryId, _now(), type(uint256).max);
    }

    // ─────────────────────────────────────────────────────────────── constructor, post

    function test_constructor_checks_it_is_the_bounty_contract_named() public {
        vm.expectRevert(abi.encodeWithSelector(CoinBounties.NotWired.selector, address(bounties)));
        new CoinBounties(rc, stakes, settlement, pool, 5000, 500);
        vm.expectRevert(CoinBounties.ZeroAddress.selector);
        new CoinBounties(rc, ICoinStakes(address(0)), settlement, pool, 5000, 500);
        assertEq(bounties.LISTER_SHARE_BPS(), 5000);
        assertEq(bounties.USE_CAP_BPS(), 500);
    }

    function test_post_takes_the_posters_unb() public {
        _fundUnb(poster, AMOUNT);
        vm.expectEmit(true, true, true, true, address(bounties));
        emit ICoinBounties.Posted(0, poster, SITE, AMOUNT, 7, uint64(_now() + TERM));
        vm.prank(poster);
        assertEq(bounties.post(SITE, AMOUNT, 7, uint64(_now() + TERM)), 0);
        assertEq(unb.balanceOf(address(bounties)), AMOUNT);
        ICoinBounties.Bounty memory b = bounties.bountyOf(0);
        assertEq(b.poster, poster);
        assertEq(b.amount, AMOUNT);
        assertEq(b.limitPrice, 7);
        assertEq(bounties.openUntil(SITE), _now() + TERM);
        assertEq(bounties.bountyCount(), 1);
    }

    function test_post_refuses_bad_terms() public {
        _fundUnb(poster, AMOUNT);
        vm.startPrank(poster);
        vm.expectRevert(CoinBounties.ZeroAmount.selector);
        bounties.post(SITE, 0, 0, uint64(_now() + 1));
        vm.expectRevert(CoinBounties.BadDeadline.selector);
        bounties.post(SITE, 1, 0, uint64(_now()));
        vm.expectRevert(CoinBounties.ZeroAddress.selector);
        bounties.post(bytes32(0), 1, 0, uint64(_now() + 1));
        vm.stopPrank();
    }

    // ─────────────────────────────────────────────────────────────── confirm

    /// `coin.bounty-confirm`: a confirmed bounty buys the entry's coin and stakes half of what it bought for the
    /// credited contributor and half for the poster, each in its own fetch-delay lot.
    function test_a_confirmation_splits_the_coins() public {
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 id = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        uint256 listerBefore = _staked(coin, lister);
        uint256 posterBefore = _staked(coin, poster);
        vm.expectEmit(true, true, false, false, address(bounties));
        emit ICoinBounties.Released(id, E, false, 0, 0);
        _confirm(id, E);
        uint256 toLister = _staked(coin, lister) - listerBefore;
        uint256 got = toLister + _staked(coin, poster) - posterBefore;
        assertEq(toLister, got / 2);
        assertEq(_lot(coin, lister, 1 days).pending, toLister);
        assertEq(bounties.refundableOf(id), 0); // the whole bounty bought
        assertTrue(bounties.bountyOf(id).confirmed);
    }

    function test_a_confirmation_buys_a_coin_that_already_trades() public {
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 id = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        uint256 posterBefore = _staked(coin, poster);
        (uint256 q,,,) = rc.quoteBuy(coin, AMOUNT);
        _confirm(id, E);
        assertEq(_staked(coin, poster) - posterBefore + _staked(coin, lister), q);
    }

    /// A bounty never launches a coin by confirmation (Lewis, PR #549 review item 2): the contributor launches its own,
    /// keeping the untaxed first buy and, until then, the route share in USDC. The refusal moves nothing and leaves the
    /// bounty open, so the poster may confirm once the coin trades, or take it back after the deadline.
    function test_a_confirmation_refuses_an_entry_with_no_coin() public {
        uint256 id = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        uint256 owed = fetch.owedOf(lister);
        assertGt(owed, 0); // no coin: the line's route share is owed to the lister
        uint256 held = unb.balanceOf(address(bounties));
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NoCoin.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        assertEq(rc.coinOf(E), address(0));
        assertEq(unb.balanceOf(address(bounties)), held);
        assertEq(unb.balanceOf(poster), 0);
        assertEq(fetch.owedOf(lister), owed);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertEq(b.amount, AMOUNT);
        assertFalse(b.confirmed);
        assertEq(bounties.refundableOf(id), 0);
        // Once the contributor launches, the same bounty confirms.
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        _confirm(id, E);
        assertEq(rc.coinOf(E), coin);
        assertTrue(bounties.bountyOf(id).confirmed);
    }

    /// A confirmation waits out its coin's snipe window (Amit, 14 Nov): inside it the confirm reverts `Unsteady` and
    /// burns nothing; once the tax has fallen to zero the same bounty confirms.
    function test_a_confirmation_waits_out_the_snipe_window() public {
        uint256 id = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        address coin = _launch(lister, E, 1 ether);
        uint256 supply = unb.totalSupply();
        vm.prank(poster);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        _warpBy(rc.SNIPE_WINDOW() - 1);
        assertGt(rc.snipeTaxBps(coin), 0);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        _warpBy(1);
        assertEq(rc.snipeTaxBps(coin), 0);
        _confirm(id, E);
        assertTrue(bounties.bountyOf(id).confirmed);
        assertEq(unb.totalSupply(), supply, "no snipe tax burned");
    }

    function test_confirm_refuses_without_the_posters_own_counting_line() public {
        uint256 id = _post(AMOUNT, 0);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        _pay(E, alice, lister, 1); // someone else's line doesn't do
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
    }

    function test_a_line_before_posting_does_not_confirm() public {
        _post(1, 0); // opens the site's count
        _pay(E, poster, lister, 1);
        _warpBy(1);
        uint256 id = _post(AMOUNT, 0);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
    }

    function test_confirm_refuses_bad_terms() public {
        _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours); // past the snipe window
        uint256 id = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        _pay(E3, poster, lister, 1);
        vm.prank(mallory);
        vm.expectRevert(CoinBounties.NotPoster.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        vm.startPrank(poster);
        vm.expectRevert(CoinBounties.PastDeadline.selector);
        bounties.confirm(id, E, _now() - 1, type(uint256).max);
        vm.expectRevert(CoinBounties.WrongSite.selector);
        bounties.confirm(id, E3, _now(), type(uint256).max);
        vm.stopPrank();
        settlement.setEntry(E, lister, false);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotLive.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        settlement.setEntry(E, lister, true);
        _confirm(id, E);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.Closed.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        uint256 id2 = _post(AMOUNT, 0);
        _pay(E, poster, lister, 1);
        _warpBy(TERM + 1);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.Closed.selector);
        bounties.confirm(id2, E, _now(), type(uint256).max);
    }

    // ─────────────────────────────────────────────────────────────── the limit (item 19)

    /// `coin.bounty-limit`: a release buys the most coins whose average price, fee and tax included, is at most the
    /// limit; what doesn't fill is the poster's.
    function test_a_limit_fills_only_what_its_price_allows() public {
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 limit = rc.priceOf(coin) * 115 / 100; // room for part of the bounty only
        uint256 id = _post(AMOUNT * 10, limit);
        _pay(E, poster, lister, 1);
        uint256 posterBefore = _staked(coin, poster);
        _confirm(id, E);
        uint256 got = _staked(coin, poster) - posterBefore + _staked(coin, lister);
        uint256 spent = AMOUNT * 10 - bounties.refundableOf(id);
        assertGt(spent, 0);
        assertLt(spent, AMOUNT * 10);
        assertLe(spent * 1e18, limit * got); // the average is within the limit
        // and a little more would have been over it
        (uint256 more,,,) = rc.quoteBuy(coin, AMOUNT / 1000);
        assertGt((AMOUNT / 1000) * 1e18, rc.priceOf(coin) * more * 99 / 100);
        assertGt(rc.priceOf(coin) * 101 / 100, limit);
        vm.prank(poster);
        assertEq(bounties.refund(id), AMOUNT * 10 - spent);
    }

    /// A lister that launches ahead of a limited bounty, pushing the price over the limit, gets nothing filled into
    /// it: the confirmation buys nothing, reverts, and the bounty stays open (the model's `limit_report.limited`).
    function test_a_front_run_above_the_limit_fills_nothing() public {
        uint256 opening = scale.virtualUnb * 1e18 / scale.supply;
        uint256 id = _post(AMOUNT, 2 * opening);
        _launch(lister, E, 30_000_000 ether); // the front-run: four times the opening price
        _warpBy(1 hours);
        _pay(E, poster, lister, 1);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingFills.selector);
        bounties.confirm(id, E, _now(), type(uint256).max);
        assertEq(bounties.bountyOf(id).amount, AMOUNT);
    }

    /// `coin.bounty-limit` as a fuzz: the fill's average, fee and tax included, is within the limit, and a ten-
    /// thousandth more coins would have cost more than the limit or the bounty.
    function testFuzz_a_limited_fill_is_the_most_within_the_limit(uint256 markup, uint256 amount) public {
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 limit = rc.priceOf(coin) * bound(markup, 1001, 4000) / 1000;
        amount = bound(amount, 1 ether, 50_000_000 ether);
        uint256 id = _post(amount, limit);
        _pay(E, poster, lister, 1);
        uint256 before = _staked(coin, poster);
        uint256 snap = vm.snapshotState();
        vm.prank(poster);
        try bounties.confirm(id, E, _now(), type(uint256).max) {}
        catch {
            return; // nothing filled: the next check is the unit test's
        }
        uint256 got = _staked(coin, poster) - before + _staked(coin, lister);
        uint256 spent = amount - bounties.refundableOf(id);
        assertLe(spent * 1e18, limit * got);
        vm.revertToState(snap);
        uint256 more = got + got / 10_000 + 1;
        uint256 cost = rc.quoteUnbForCoins(coin, more);
        assertTrue(cost > amount || cost * 1e18 > limit * more);
    }

    // ─────────────────────────────────────────────────────────────── use (item 20)

    function test_only_settlement_reports_counting_lines_and_only_while_a_bounty_is_open() public {
        vm.prank(mallory);
        vm.expectRevert(CoinBounties.NotSettlement.selector);
        bounties.onCountingLine(E, mallory, 1);
        _pay(E, alice, lister, 1); // no bounty open: not counted
        assertEq(bounties.lastCounted(E, alice), 0);
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        assertEq(bounties.lastCounted(E, alice), _now());
        assertEq(bounties.useOf(id, E), scale.linePrice);
        _warpBy(TERM);
        _pay(E, alice, lister, 1); // after the deadline: not this bounty's
        assertEq(bounties.useOf(id, E), scale.linePrice);
    }

    /// F16's bound: lines from the entry's own party (linked by `controllerOf`) release nothing by use.
    function test_lines_from_the_contributors_own_party_release_nothing() public {
        settlement.join(mallory, lister);
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, mallory, lister, 50);
        _warpBy(TERM);
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).reserved, 0);
        assertEq(bounties.refundableOf(id), AMOUNT);
    }

    /// `decide.bounty-cap-five` with the model's numbers: a poster and a lister that are one party the chain can't
    /// link pay 100 lines of 100 on the lister's entry to drain the poster's own bounty back by use. The release is
    /// at most 5% of the 10,000 they paid (500 USDC units, in UNB at the pool's steady quote); the 35% the site and the
    /// burn took never comes back.
    function test_a_one_party_drain_by_use_is_held_to_five_percent() public {
        _deployStack(_modelScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _launch(lister, E, 300);
        _warpBy(1 hours);
        _fundUnb(poster, 3000);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 3000, 0, uint64(_now() + TERM));
        _warpBy(1);
        _pay(E, poster, lister, 100); // the poster pays its own party's entry
        _warpBy(TERM);
        uint256 cap = pool.steadyQuoteUnbOut(500); // 5% of 10,000, in UNB on the pool the 100 lines moved
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertEq(b.useUsdc, 10_000);
        assertEq(b.reserved, cap);
        assertLe(cap, 500); // UNB opened at one USDC unit per unit and the lines' buys only raised it
        assertEq(bounties.refundableOf(id), 3000 - cap);
        // What comes back by use is worth at most 500 of the 10,000 paid; the site's and the burn's 3,500 never do.
        assertLe(cap * pool.reserveUsdc() / pool.reserveUnb(), 500);
    }

    function test_settle_refuses_while_open_and_after_confirmation() public {
        _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours); // past the snipe window
        uint256 id = _post(AMOUNT, 0);
        vm.expectRevert(CoinBounties.StillOpen.selector);
        bounties.settle(id);
        _pay(E, poster, lister, 1);
        _confirm(id, E);
        _warpBy(TERM + 1);
        vm.expectRevert(CoinBounties.Closed.selector);
        bounties.settle(id);
    }

    /// @notice Audit round 2 M-1: the cap is valued at the lower of the pool's steady quote and its mean, so a price
    ///         pushed to make UNB cheap (more UNB per USDC now than over the window) reserves no more than the mean.
    function test_settle_values_the_cap_at_the_lower_of_the_steady_quote_and_the_mean() public {
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, alice, lister, 1000);
        _warpBy(TERM);
        uint256 cap = 1000 * scale.linePrice * 500 / 10_000;
        uint256 steady = pool.steadyQuoteUnbOut(cap);
        // UNB at a third of what it bought over the window: the mean values the cap at a third.
        pool.setMean(pool.reserveUnb() * 1e18 / pool.reserveUsdc() / 3);
        uint256 mean = IUnbPoolMean(address(pool)).meanQuoteUnbOut(cap);
        assertLt(mean, steady);
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).reserved, mean);
    }

    /// @notice Audit round 2 M-1: a pool that can't answer its mean is refused at construction, not at a refund.
    function test_constructor_refuses_a_pool_without_a_mean() public {
        IUnbPool meanless = IUnbPool(address(new PoolWithoutMean(address(unb))));
        vm.expectRevert(CoinBounties.BadConfig.selector);
        new CoinBounties(rc, stakes, settlement, meanless, 5000, 500);
    }

    function test_settle_waits_for_a_steady_pool() public {
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        _warpBy(TERM);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.settle(id);
        pool.setMode(MockUnbPool.Mode.Ok);
        bounties.settle(id);
        assertTrue(bounties.bountyOf(id).settled);
    }

    /// `coin.bounty-by-use`: shares follow the USDC each entry's lines paid, and add up to exactly what was reserved.
    function test_release_by_use_shares_add_up_to_the_reserve() public {
        address c1 = _launch(lister, E, 1_000_000 ether);
        address c2 = _launch(lister2, E2, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 id = _post(0.1 ether, 0); // small enough that the 5% cap doesn't bind
        _warpBy(1);
        _pay(E, alice, lister, 2);
        _pay(E2, bob, lister2, 1);
        _warpBy(TERM);
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertEq(b.reserved, 0.1 ether);
        assertEq(b.useUsdc, 3 * scale.linePrice);
        vm.prank(mallory); // anyone
        bounties.releaseByUse(id, E2);
        bounties.releaseByUse(id, E);
        assertEq(bounties.bountyOf(id).amount, 0);
        assertGt(_staked(c1, lister), 0);
        assertGt(_staked(c2, lister2), 0);
        assertEq(bounties.refundableOf(id), 0);
        assertEq(unb.balanceOf(address(bounties)), 0);
    }

    function test_release_by_use_refuses_bad_calls() public {
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        vm.expectRevert(CoinBounties.NotSettled.selector);
        bounties.releaseByUse(id, E);
        _warpBy(TERM);
        bounties.settle(id);
        vm.expectRevert(CoinBounties.NoUse.selector);
        bounties.releaseByUse(id, E2);
        bounties.releaseByUse(id, E);
        vm.expectRevert(CoinBounties.AlreadyReleased.selector);
        bounties.releaseByUse(id, E);
    }

    /// An entry that has gone (delisted, no coin launched) gives its share back to the poster instead of locking it.
    function test_a_share_for_an_entry_that_cannot_buy_goes_to_the_poster() public {
        uint256 id = _post(AMOUNT, 0);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        _warpBy(TERM);
        bounties.settle(id);
        uint256 reserved = bounties.bountyOf(id).reserved;
        settlement.setEntry(E, lister, false);
        assertEq(bounties.releaseByUse(id, E), 0);
        assertEq(bounties.refundableOf(id), AMOUNT);
        assertGt(reserved, 0);
    }

    /// A release by use never launches a coin either (Amit, 14 Nov, option B): an entry with no coin gives its share to
    /// the poster, exactly, once. An entry of the same bounty whose coin trades releases as before.
    function test_a_release_by_use_gives_the_share_of_an_entry_with_no_coin_to_the_poster() public {
        address c2 = _launch(lister2, E2, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 id = _post(0.1 ether, 0); // small enough that the 5% cap doesn't bind
        _warpBy(1);
        _pay(E, alice, lister, 2); // E has no coin
        _pay(E2, bob, lister2, 1);
        _warpBy(TERM);
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertEq(b.reserved, 0.1 ether);
        assertEq(bounties.refundableOf(id), 0);

        // E2 first, so E's share is the last one and takes the rounding.
        bounties.releaseByUse(id, E2);
        assertGt(_staked(c2, lister2), 0);
        uint256 shareE = b.reserved - Math.mulDiv(b.reserved, bounties.useOf(id, E2), b.useUsdc);
        uint256 left = bounties.shareLeftOf(id, E2);
        uint256 held = unb.balanceOf(address(bounties));
        uint256 curve = unb.balanceOf(address(rc));
        uint256 owed = fetch.owedOf(lister);

        vm.prank(mallory); // anyone
        assertEq(bounties.releaseByUse(id, E), 0);
        assertEq(rc.coinOf(E), address(0));
        assertEq(unb.balanceOf(address(bounties)), held);
        assertEq(unb.balanceOf(address(rc)), curve);
        assertEq(fetch.owedOf(lister), owed);
        assertEq(bounties.refundableOf(id), shareE);
        assertEq(bounties.bountyOf(id).amount, left);
        assertEq(bounties.shareLeftOf(id, E), 0);
        vm.expectRevert(CoinBounties.AlreadyReleased.selector);
        bounties.releaseByUse(id, E);

        vm.prank(poster);
        assertEq(bounties.refund(id), shareE);
        assertEq(unb.balanceOf(poster), shareE);
        assertEq(unb.balanceOf(address(bounties)), left); // nothing stuck: only what E2 may still fill
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingToRefund.selector);
        bounties.refund(id);
    }

    /// A dust share fills nothing and goes back: no dust fills.
    function test_a_dust_share_fills_nothing() public {
        address coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        uint256 id = _post(1, rc.priceOf(coin) * 2);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        _warpBy(TERM);
        bounties.settle(id);
        uint256 refundable = bounties.refundableOf(id);
        vm.expectRevert(CoinBounties.NothingFills.selector);
        bounties.releaseByUse(id, E);
        // The dust stays the entry's: it is not released and not the poster's (audit round 3 H-2).
        assertFalse(bounties.releasedFor(id, E));
        assertEq(bounties.refundableOf(id), refundable);
    }

    // ─────────────────────────────────────────────────────────────── refund

    function test_refund_is_the_posters_pull_of_what_is_its_own() public {
        uint256 id = _post(AMOUNT, 0);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingToRefund.selector); // nothing before the deadline: no cancelling under a fill
        bounties.refund(id);
        _warpBy(1);
        _pay(E, alice, lister, 1);
        _warpBy(TERM);
        vm.prank(mallory);
        vm.expectRevert(CoinBounties.NotPoster.selector);
        bounties.refund(id);
        vm.prank(poster);
        uint256 back = bounties.refund(id); // settles first
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        assertTrue(b.settled);
        assertEq(back, AMOUNT - b.reserved);
        assertEq(unb.balanceOf(poster), back);
        assertEq(unb.balanceOf(address(bounties)), b.reserved); // the reserve stays for the entry's share
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingToRefund.selector);
        bounties.refund(id);
    }

    // ─────────────────────────────────────────────────────────────── bounded work

    /// Many bounties on one site cost a line nothing more: nothing loops over bounties.
    function test_a_lines_cost_does_not_grow_with_the_bounties_on_its_site() public {
        _post(AMOUNT, 0);
        uint256 g0 = _gasOfCountingLine();
        for (uint256 i; i < 50; ++i) {
            _post(1, 0);
        }
        uint256 g1 = _gasOfCountingLine();
        assertLe(g1, g0 + 1000);
    }

    function _gasOfCountingLine() private returns (uint256 used) {
        _warpBy(1);
        vm.prank(address(settlement));
        uint256 g = gasleft();
        bounties.onCountingLine(E, alice, 100);
        used = g - gasleft();
    }
}

/// @dev A UNB pool that names its UNB and has no mean price.
contract PoolWithoutMean {
    address public unb;

    constructor(address unb_) {
        unb = unb_;
    }
}
