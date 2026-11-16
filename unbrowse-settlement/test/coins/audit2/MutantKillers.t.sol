// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {StackBase} from "../utils/StackBase.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {ICoinSettlement} from "../../../src/coins/ICoins.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {MockUnbPool} from "../utils/StackMocks.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {MockUSDC} from "../utils/StackMocks.sol";
import {FeeOnTransferUNB} from "../utils/CoinsMocks.sol";

/// @notice Audit round 2 (skills): one test per real surviving mutant of the manual campaign that still applies (RC07,
///         RC26, CB13 and CG10 were in code removed on 11 November 2026). Each passes on the unmodified source and fails on
///         its mutant.
contract MutantKillersTest is StackBase {
    bytes32 private constant E = keccak256("entry");
    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, keccak256("site.example"));
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours); // past the snipe window
    }

    /// Kills RC28 (no upper bound on the snipe start): 9,001 bps with a 1% fee passes `fee + start < BPS` but is above
    /// `MAX_SNIPE_START_BPS` and must be refused.
    function test_RC28_snipe_start_above_its_bound_is_refused() public {
        RouteCoins.Config memory cfg = RouteCoins.Config({
            unb: IERC20(address(unb)),
            settlement: ICoinSettlement(address(settlement)),
            bounties: address(bounties),
            feeRecipient: platform,
            supply: 1_000_000_000 ether,
            virtualUnb: 30_000_000 ether,
            tradeFeeBps: 100,
            snipeStartBps: 9001,
            snipeWindow: 5 minutes,
            permit2: address(0)
        });
        vm.expectRevert(RouteCoins.BadConfig.selector);
        new RouteCoins(cfg);
        cfg.snipeStartBps = 9000;
        new RouteCoins(cfg); // the bound itself is accepted
    }

    /// Kills CB15 (`post` accepting a short delivery): a UNB that keeps part of every transfer delivers less than the
    ///         amount posted, and the post is refused rather than booking UNB the contract does not hold.
    function test_CB15_a_post_that_delivers_short_is_refused() public {
        FeeOnTransferUNB f = new FeeOnTransferUNB();
        MockUSDC u = new MockUSDC();
        MockUnbPool p = new MockUnbPool(IERC20(address(u)), IERC20(address(f)));
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        RouteCoins r = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(f)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: platform,
                supply: 1_000_000_000 ether,
                virtualUnb: 30_000_000 ether,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes,
                permit2: address(0)
            })
        );
        CoinStakes s = new CoinStakes(r, IERC20(address(u)), settlement, fetchAt, 1 days);
        new CoinFetch(CoinFetch.Config(settlement, r, s, p, IERC20(address(u)), 1_500_000, 100, 15 minutes));
        CoinBounties b = new CoinBounties(r, s, settlement, p, 5000, 500);
        f.mint(alice, 1000 ether);
        vm.startPrank(alice);
        f.approve(address(b), type(uint256).max);
        vm.expectRevert(abi.encodeWithSelector(CoinBounties.UnbNotReceived.selector, 1000 ether, 990 ether));
        b.post(keccak256("site.example"), 1000 ether, 0, uint64(_now() + 1 days));
        vm.stopPrank();
        assertEq(b.bountyCount(), 0);
    }

    /// Kills CF11 (the fetch's swap not checking the pool took exactly `usdcIn`): a pool that hands some USDC back
    /// during the swap (so takes less) must be refused and the line parked; otherwise USDC sits in the fetch unowned.
    function test_CF11_a_pool_that_takes_less_usdc_parks_the_fetch() public {
        bytes[] memory calls = new bytes[](1);
        calls[0] = abi.encodeCall(IERC20.transfer, (address(fetch), 1e6)); // the pool gives 1 USDC back mid-swap
        pool.arm(address(usdc), calls);
        pool.setMode(MockUnbPool.Mode.Reenter);
        _pay(E, alice, lister, 1);
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted(), "the fetch holds USDC nobody is owed");
        assertGt(fetch.parked(coin, alice), 0, "the line parked");
    }

    /// Kills CB11 (the bounty's whole-budget price check rounding down): a limit equal to the floored average price of
    /// the whole budget is below the true average, so the whole budget must not fill at it.
    function test_CB11_a_limit_a_hair_under_the_average_does_not_fill_the_whole_budget() public {
        address poster = makeAddr("poster");
        uint256 budget = 50_000 ether;
        uint256 limit;
        for (;; ++budget) {
            (uint256 out, uint256 used,,) = rc.quoteBuy(coin, budget);
            if (used * 1e18 % out != 0) {
                limit = used * 1e18 / out; // floor: a hair under the true average
                break;
            }
        }
        _fundUnb(poster, budget);
        vm.prank(poster);
        uint256 id = bounties.post(keccak256("site.example"), budget, limit, uint64(_now() + 1 days));
        _warpBy(12);
        pool.setMode(MockUnbPool.Mode.Unsteady); // the poster's own line parks its fetch: the curve doesn't move
        _pay(E, poster, lister, 1);
        pool.setMode(MockUnbPool.Mode.Ok);
        vm.prank(poster);
        bounties.confirm(id, E, _now(), type(uint256).max);
        assertGt(bounties.refundableOf(id), 0, "the whole budget filled above its limit");
    }

    /// Kills ST11 (`withdraw` not clearing what it paid): a lot that still holds coins can't be withdrawn twice.
    function test_ST11_a_lot_cannot_be_withdrawn_twice() public {
        _buy(alice, coin, 1_000_000 ether);
        uint256 n = IERC20(coin).balanceOf(alice);
        vm.startPrank(alice);
        IERC20(coin).approve(address(stakes), n);
        stakes.stake(coin, n, 1 days);
        stakes.requestUnstake(coin, 1 days, n / 4);
        vm.warp(_now() + 1 days);
        assertEq(stakes.withdraw(coin, 1 days), n / 4);
        vm.expectRevert(CoinStakes.ZeroAmount.selector);
        stakes.withdraw(coin, 1 days);
        vm.stopPrank();
        assertEq(IERC20(coin).balanceOf(alice), n / 4);
    }

    /// Kills CB16 (use counted from before the bounty was posted): lines on the site before posting release nothing.
    function test_CB16_use_before_posting_does_not_count() public {
        bytes32 site = keccak256("site.example");
        address opener = makeAddr("opener");
        _fundUnb(opener, 1);
        vm.prank(opener);
        bounties.post(site, 1, 0, uint64(_now() + 30 days)); // keeps the site counting
        _warpBy(12);
        _pay(E, alice, lister, 7); // before the bounty below
        _warpBy(12);
        address poster = makeAddr("poster");
        _fundUnb(poster, 1000 ether);
        vm.prank(poster);
        uint256 id = bounties.post(site, 1000 ether, 0, uint64(_now() + 1 days));
        _warpBy(12);
        _pay(E, alice, lister, 3); // after it
        assertEq(bounties.useOf(id, E), 3 * scale.linePrice);
    }

    /// Kills CB20 (release buying for an entry that has left the bounty's site): its share goes to the poster.
    function test_CB20_an_entry_that_left_the_site_releases_to_the_poster() public {
        bytes32 site = keccak256("site.example");
        address poster = makeAddr("poster");
        _fundUnb(poster, 1_000_000 ether);
        vm.prank(poster);
        uint256 id = bounties.post(site, 1_000_000 ether, 0, uint64(_now() + 1 days));
        _warpBy(12);
        _pay(E, alice, lister, 2000);
        _warpBy(1 days + 1);
        bounties.settle(id);
        uint256 reserved = bounties.bountyOf(id).reserved;
        assertGt(reserved, 0);
        settlement.setSite(E, keccak256("elsewhere")); // the entry moves away after its lines were counted
        uint256 listerBefore = _coinsOf(coin, lister);
        uint256 refundBefore = bounties.refundableOf(id);
        bounties.releaseByUse(id, E);
        assertEq(_coinsOf(coin, lister), listerBefore, "a moved-away entry was paid coins");
        assertEq(bounties.refundableOf(id) - refundBefore, reserved);
    }

    /// Kills ST28 (every server checked): a counting line checks its payer, and its server only when the server is the
    /// entry's credited contributor (`coin.check`); a third party that served it is not checked.
    function test_ST28_a_server_that_is_not_the_contributor_is_not_checked() public {
        address seeder = makeAddr("seeder");
        _pay(E, alice, seeder, 1);
        assertTrue(stakes.checked(E, alice));
        assertFalse(stakes.checked(E, seeder), "a non-contributor server was checked");
        _pay(E, alice, lister, 1);
        assertTrue(stakes.checked(E, lister));
    }
}
