// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Errors} from "@openzeppelin/contracts/interfaces/IERC6093.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinState, ICoinBounties, ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../src/coins/ICoins.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {StackBase} from "./utils/StackBase.sol";
import {MockGraduation} from "./utils/CoinsMocks.sol";
import {MockUSDC} from "./utils/StackMocks.sol";

/// @notice The staking, fetch and bounty contracts against the first audit's untested list: a hostile Settlement, the
///         largest and smallest amounts, every constructor bound and wiring check, graduated coins through the fetch and
///         bounties, and a by-use share that waits while its poster refunds.
contract StackHardeningTest is StackBase {
    bytes32 private constant E = keccak256("entry");
    bytes32 private constant E2 = keccak256("entry two");
    bytes32 private constant SITE = keccak256("site.example");

    address private lister = makeAddr("lister");
    address private lister2 = makeAddr("lister2");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _list(E2, lister2, SITE);
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        _buy(alice, coin, 1_000_000 ether);
        _buy(bob, coin, 1_000_000 ether);
    }

    function _check(address who) private {
        uint64 ep = settlement.epoch();
        vm.prank(address(settlement));
        stakes.noteLine(E, who, lister, ep, true, true);
    }

    function _stake(address who, uint256 amount) private {
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), amount);
        stakes.stake(coin, amount, 1 days);
        vm.stopPrank();
    }

    function _payHolders(uint256 r) private returns (uint256 paid) {
        usdc.mint(address(this), r);
        usdc.approve(address(stakes), r);
        paid = stakes.payHolders(coin, r);
    }

    // ─────────────────────────────────────────────────────────────── a hostile Settlement

    /// A Settlement whose epoch runs backwards can't make a stake earn before the epoch after it was staked, and can't
    /// leave a position that reverts: the stakes contract never lets its clock run back.
    function test_an_epoch_running_backwards_bricks_nothing_and_pays_nothing_early() public {
        settlement.forceEpoch(100);
        _check(alice);
        _check(bob);
        _stake(alice, 1000 ether);
        settlement.forceEpoch(101);
        assertGt(_payHolders(1e12), 0); // alice earns from 101
        settlement.forceEpoch(50); // the lie
        _stake(bob, 1000 ether); // staked "in epoch 50": the contract still says 101, so it earns from 102
        uint256 paid = _payHolders(1e12);
        assertEq(paid, 1e12 * 1000 ether / scale.supply); // alice only
        (uint256 owedBob,,) = stakes.owedOf(coin, bob);
        assertEq(owedBob, 0);
        vm.prank(alice);
        stakes.claim(coin);
        vm.prank(alice);
        stakes.requestUnstake(coin, 1 days, 1);
        settlement.forceEpoch(102);
        _payHolders(1e12);
        (owedBob,,) = stakes.owedOf(coin, bob);
        assertGt(owedBob, 0);
        vm.prank(bob);
        stakes.claim(coin);
    }

    /// A Settlement that names one controller for everyone checks nobody, so no stake earns and every fetch buys with
    /// the whole share; nothing reverts and nothing is lost.
    function test_one_controller_for_everyone_checks_nobody() public {
        settlement.joinEveryone(makeAddr("one party"));
        _stake(alice, 1000 ether);
        _pay(E, alice, lister, 1);
        _warpBy(1 days);
        _pay(E, bob, lister, 1);
        assertFalse(stakes.checked(E, alice));
        assertEq(usdc.balanceOf(address(stakes)), 0);
        assertGt(_staked(coin, bob), 0);
    }

    /// The contributor a Settlement names is trusted: a line on a coinless entry is owed to whoever it names at the
    /// time, and a launch follows its live flag.
    function test_a_settlement_that_changes_its_answer_is_followed() public {
        bytes32 e3 = keccak256("e3");
        _list(e3, lister, SITE);
        _pay(e3, alice, lister, 1);
        settlement.setEntry(e3, lister2, true);
        _pay(e3, alice, lister2, 1);
        uint256 route = scale.linePrice * ROUTE_BPS / 10_000;
        assertEq(fetch.owedOf(lister), route);
        assertEq(fetch.owedOf(lister2), route);
        settlement.setEntry(e3, lister2, false);
        _fundUnb(lister2, 1 ether);
        vm.prank(lister2);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.NotLive.selector, e3));
        rc.launch(e3, 1 ether, 0, _now(), lister2);
    }

    // ─────────────────────────────────────────────────────────────── the largest and smallest amounts

    function test_the_largest_amounts_are_refused_cleanly_everywhere() public {
        uint256 max = type(uint256).max;
        vm.startPrank(alice);
        IERC20(coin).approve(address(stakes), max);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.MoreThanSupply.selector, max));
        stakes.stake(coin, max, 1 days);
        stakes.stake(coin, 1 ether, 1 days);
        vm.expectRevert(CoinStakes.MoreThanStaked.selector);
        stakes.requestUnstake(coin, 1 days, max);
        vm.expectRevert(CoinStakes.BadDelay.selector);
        stakes.setFetchDelay(type(uint64).max);
        vm.stopPrank();
        _check(alice);
        _warpBy(1 days);
        vm.expectRevert(); // pays the caller's own money: a share this large is more than it holds
        stakes.payHolders(coin, max);

        vm.prank(address(settlement));
        vm.expectRevert(CoinFetch.NotFunded.selector); // checked without overflowing
        fetch.onLine(E, alice, max);

        _fundUnb(poster, 1 ether);
        vm.prank(poster);
        vm.expectRevert(abi.encodeWithSelector(IERC20Errors.ERC20InsufficientBalance.selector, poster, 1 ether, max));
        bounties.post(SITE, max, 0, uint64(_now() + 1 days));
        // The largest limit is no limit at all, and fills the whole bounty.
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1 ether, max, uint64(_now() + 1 days));
        _pay(E, poster, lister, 1);
        vm.prank(poster);
        bounties.confirm(id, E, max);
        assertEq(bounties.refundableOf(id), 0);
    }

    function test_one_wei_everywhere_is_refused_or_harmless() public {
        _check(alice);
        _stake(alice, 1);
        vm.prank(alice);
        stakes.requestUnstake(coin, 1 days, 1);
        _warpBy(1 days);
        vm.prank(alice);
        assertEq(stakes.withdraw(coin, 1 days), 1);
        assertEq(_payHolders(1), 0); // a one-unit share pays nobody and takes nothing
        // A one-unit route share never reverts a claim.
        usdc.mint(address(fetch), 1);
        vm.prank(address(settlement));
        fetch.onLine(E, alice, 1);
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted());
        // A one-wei bounty buys nothing, and its confirmation leaves it open.
        _fundUnb(poster, 1);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1, 0, uint64(_now() + 1 days));
        _pay(E, poster, lister, 1);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingFills.selector);
        bounties.confirm(id, E, _now());
    }

    // ─────────────────────────────────────────────────────────────── constructors: bounds and wiring

    function test_the_stakes_constructor_bounds_and_wiring() public {
        IERC20 u = IERC20(address(usdc));
        ICoinSettlement st = ICoinSettlement(address(settlement));
        vm.expectRevert(CoinStakes.BadDelay.selector);
        new CoinStakes(rc, u, st, address(fetch), 0);
        vm.expectRevert(CoinStakes.ZeroAddress.selector); // a USDC with no code
        new CoinStakes(rc, IERC20(makeAddr("no code")), st, address(fetch), 1 days);
        address other = address(new MockSettlementLike());
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.NotWired.selector, address(settlement)));
        new CoinStakes(rc, u, ICoinSettlement(other), address(fetch), 1 days);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.NotWired.selector, address(rc)));
        new CoinStakes(rc, u, st, address(rc), 1 days);
        vm.expectRevert(abi.encodeWithSelector(CoinStakes.NotWired.selector, address(bounties)));
        new CoinStakes(rc, u, st, address(bounties), 1 days);
    }

    function test_the_fetch_constructor_bounds_and_wiring() public {
        CoinFetch.Config memory c = _fetchConfig(_freshStakes());
        c.maxDriftBps = 0;
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        c = _fetchConfig(_freshStakes());
        c.maxDriftBps = 1001;
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        c = _fetchConfig(_freshStakes());
        c.fetchGas = 299_999;
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        c = _fetchConfig(_freshStakes());
        c.fetchGas = 10_000_001;
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        c = _fetchConfig(_freshStakes());
        c.window = 1 days + 1;
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        // Another USDC than the stakes contract's (and the pool's): refused.
        c = _fetchConfig(_freshStakes());
        c.usdc = IERC20(address(new MockUSDC()));
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.BadConfig.selector));
        // A stakes contract that names another fetch.
        c = _fetchConfig(stakes);
        _expectFetch(c, abi.encodeWithSelector(CoinFetch.NotWired.selector, address(fetch)));
        new CoinFetch(_fetchConfig(_freshStakes())); // and right, it deploys
    }

    function test_the_bounty_constructor_bounds_and_wiring() public {
        vm.expectRevert(abi.encodeWithSelector(CoinBounties.NotWired.selector, address(bounties)));
        new CoinBounties(rc, stakes, settlement, pool, 5000, 500);
        _expectFreshBounties(10_001, 500, abi.encodeWithSelector(CoinBounties.BadConfig.selector));
        _expectFreshBounties(5000, 0, abi.encodeWithSelector(CoinBounties.BadConfig.selector));
        _expectFreshBounties(5000, 10_001, abi.encodeWithSelector(CoinBounties.BadConfig.selector));
    }

    /// A stakes contract naming the fetch the next create makes.
    function _freshStakes() private returns (ICoinStakes) {
        address next = vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1);
        return ICoinStakes(
            address(new CoinStakes(rc, IERC20(address(usdc)), ICoinSettlement(address(settlement)), next, 1 days))
        );
    }

    function _fetchConfig(ICoinStakes s) private view returns (CoinFetch.Config memory) {
        return CoinFetch.Config(settlement, rc, s, pool, IERC20(address(usdc)), 1_500_000, 100, 15 minutes);
    }

    function _expectFetch(CoinFetch.Config memory c, bytes memory reason) private {
        vm.expectRevert(reason);
        new CoinFetch(c);
    }

    /// A whole fresh deployment up to its bounty contract, which is then made with the numbers under test.
    function _expectFreshBounties(uint256 share, uint256 cap, bytes memory reason) private {
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        RouteCoins r = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: platform,
                graduation: ICoinGraduation(address(graduation)),
                graduationGas: 700_000,
                supply: scale.supply,
                curveShareBps: 7800,
                virtualUnb: scale.virtualUnb,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes
            })
        );
        CoinStakes s = new CoinStakes(r, IERC20(address(usdc)), settlement, fetchAt, 1 days);
        new CoinFetch(CoinFetch.Config(settlement, r, s, pool, IERC20(address(usdc)), 1_500_000, 100, 15 minutes));
        vm.expectRevert(reason);
        new CoinBounties(r, s, settlement, IUnbPool(address(pool)), share, cap);
    }

    // ─────────────────────────────────────────────────────────────── graduated coins through the fetch and bounties

    function _graduate() private {
        uint256 fill = rc.quoteUnbForCoins(coin, _curveCoins() - rc.HELD()) + 1 ether;
        _buy(bob, coin, fill);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    function _curveCoins() private view returns (uint256 c) {
        (, c) = _reserves(coin);
    }

    /// Audit Medium 2: a fetch on a graduated coin buys in its pool through `RouteCoins`, staked for the payer, with no
    /// curve fee.
    function test_a_fetch_on_a_graduated_coin_buys_in_its_pool() public {
        _graduate();
        _warpBy(1 hours);
        uint256 fees = rc.feesOf(platform);
        _pay(E, alice, lister, 1);
        assertGt(_lot(coin, alice, 1 days).pending, 0);
        assertEq(rc.feesOf(platform), fees);
        assertEq(fetch.accounted(), 0);
    }

    /// The drift bound holds in the pool: a push in the pool between the coin's marks parks the fetch.
    function test_a_pushed_pool_price_parks_the_fetch() public {
        _graduate();
        _warpBy(1 hours);
        _pay(E, alice, lister, 1); // marks the reference
        _warpBy(20 minutes);
        fetch.poke(coin);
        _buy(bob, coin, 50_000_000 ether); // pushes the pool price
        _warpBy(2);
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        assertGt(spot * 10_000, mean * 10_100);
        _pay(E, alice, lister, 1);
        assertGt(fetch.parked(coin, alice), 0);
    }

    /// Audit Medium 2: a bounty fills a graduated coin in its pool at the largest of the whole, a half … a sixteenth
    /// that buys at least `amount · 1e18 / limit` coins, never above the limit; with no limit, the whole.
    function test_a_bounty_fills_a_graduated_coin_in_its_pool_within_its_limit() public {
        _graduate();
        _warpBy(1 hours);
        uint256 price = rc.priceOf(coin);
        uint256 limit = price * 102 / 100;
        _fundUnb(poster, 8_000_000 ether);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 8_000_000 ether, limit, uint64(_now() + 1 days));
        _pay(E, poster, lister, 1);
        uint256 posterCoins = _staked(coin, poster);
        vm.prank(poster);
        bounties.confirm(id, E, _now());
        uint256 got = _staked(coin, poster) - posterCoins + _staked(coin, lister);
        uint256 spent = 8_000_000 ether - bounties.refundableOf(id);
        assertGt(spent, 0);
        assertLt(spent, 8_000_000 ether); // a fraction filled
        assertLe(spent * 1e18, limit * got); // never above the limit

        _fundUnb(poster, 1000 ether);
        vm.prank(poster);
        uint256 id2 = bounties.post(SITE, 1000 ether, 0, uint64(_now() + 1 days));
        _warpBy(1);
        _pay(E, poster, lister, 1);
        vm.prank(poster);
        bounties.confirm(id2, E, _now());
        assertEq(bounties.refundableOf(id2), 0); // no limit: the whole
    }

    // ─────────────────────────────────────────────────────────────── a share that waits while its poster refunds

    /// The poster's refund after the deadline never takes a share that use has earned; the share can be released by
    /// anyone at any time after, a year later included; and neither blocks the other, in either order.
    function test_an_earned_share_waits_for_anyone_while_the_poster_refunds() public {
        _fundUnb(poster, 2 ether);
        vm.startPrank(poster);
        uint256 a = bounties.post(SITE, 1 ether, 0, uint64(_now() + 3 days));
        uint256 b = bounties.post(SITE, 1 ether, 0, uint64(_now() + 3 days));
        vm.stopPrank();
        _warpBy(1);
        _pay(E, alice, lister, 1);
        _warpBy(3 days);

        // Bounty a: the poster refunds first, then a year later anyone releases the entry's share.
        vm.prank(poster);
        uint256 back = bounties.refund(a);
        uint256 reserved = bounties.bountyOf(a).reserved;
        assertGt(reserved, 0);
        assertEq(back, 1 ether - reserved);
        assertEq(bounties.bountyOf(a).amount, reserved); // the share is still there
        _warpBy(365 days);
        uint256 listerBefore = _staked(coin, lister);
        vm.prank(makeAddr("anyone"));
        bounties.releaseByUse(a, E);
        assertGt(_staked(coin, lister), listerBefore);
        assertEq(bounties.bountyOf(a).amount, 0);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingToRefund.selector); // it all filled: nothing more is the poster's
        bounties.refund(a);

        // Bounty b: released first, then the poster refunds the rest.
        bounties.settle(b);
        bounties.releaseByUse(b, E);
        vm.prank(poster);
        assertEq(bounties.refund(b), 1 ether - bounties.bountyOf(b).reserved);
        assertEq(unb.balanceOf(address(bounties)), 0);
    }
}

/// @notice A Settlement other than the one the coins read: for the stakes constructor's wiring check.
contract MockSettlementLike {
    function epoch() external pure returns (uint64) {
        return 0;
    }
}
