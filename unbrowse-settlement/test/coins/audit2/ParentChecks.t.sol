// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {console2} from "forge-std/console2.sol";
import {StackBase} from "../utils/StackBase.sol";
import {CoinState, ICoinBounties} from "../../../src/coins/ICoins.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {MockGraduation} from "../utils/CoinsMocks.sol";

/// @notice Audit round 2 (skills), the parent's own checks on the bounty contract (L-1, L-2), as regression tests.
contract ParentChecksTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private opener = makeAddr("opener");
    address private mallory = makeAddr("mallory");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_modelScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        coin = _launch(lister, E, 300);
        // Anyone keeps the site counting with a 1-unit bounty.
        _fundUnb(opener, 1);
        vm.prank(opener);
        bounties.post(SITE, 1, 0, uint64(_now() + 30 days));
        _warpBy(1 hours);
    }

    /// @notice Audit round 2 L-1 (skills), its PoC inverted: `coin.bounty-confirm` needs the poster's own counting line
    ///         claimed *since posting*. A line Settlement claims earlier in the second the bounty is posted in is before
    ///         the post, and does not confirm it; one claimed after the post, in the same second, does.
    function test_a_line_claimed_before_the_post_in_the_same_second_does_not_confirm() public {
        _pay(E, poster, lister, 1);
        assertEq(bounties.lastCounted(E, poster), _now());
        _fundUnb(poster, 1000);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        assertEq(bounties.bountyOf(id).postedAt, _now());
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NotUsedByPoster.selector);
        bounties.confirm(id, E, _now());

        _pay(E, poster, lister, 1); // after the post, in the same second
        vm.prank(poster);
        bounties.confirm(id, E, _now());
        assertTrue(bounties.bountyOf(id).confirmed);
    }

    /// @notice Audit round 2 L-1's use side: of the lines in the posting second, those claimed after the post count for
    ///         its release by use, and those claimed before it do not; a second post in the same second sits after both.
    function test_the_posting_seconds_lines_count_for_use_by_their_order() public {
        _fundUnb(poster, 2000);
        _pay(E, alice, lister, 3); // before the post
        vm.prank(poster);
        uint256 id = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        _pay(E, alice, lister, 5); // after it, same second
        vm.prank(poster);
        uint256 later = bounties.post(SITE, 1000, 0, uint64(_now() + 1 days));
        _pay(E, alice, lister, 7); // after both
        uint256 line = scale.linePrice;
        assertEq(bounties.useOf(id, E), 12 * line, "the lines after the first post");
        assertEq(bounties.useOf(later, E), 7 * line, "the lines after the second");
        _warpBy(1 days + 1);
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).useUsdc, 12 * line);
    }

    /// @notice Audit round 2 L-2, its PoC inverted: a release by use whose buy fills the curve used to spend only what
    ///         the fill needed and hand the rest of the share to the poster, and anyone could steer that by buying the
    ///         curve to nearly sold out first. The rest now buys on in the coin's pool, for the entry: nothing of the share
    ///         goes back to the poster, and the lister gets its share of every coin bought.
    function test_a_release_cut_short_by_a_fill_buys_on_in_the_pool() public {
        (uint256 id, uint256 reserved) = _settledWithUse();
        // Mallory buys all but a sliver of the curve, then releases: the fill takes what the sliver costs, graduates the
        // coin, and the rest of the share buys in its pool.
        (,,, uint256 c) = rc.curveOf(coin);
        uint256 sellable = c - rc.HELD();
        _buy(mallory, coin, rc.quoteUnbForCoins(coin, sellable - sellable / 10_000));
        uint256 refundBefore = bounties.refundableOf(id);
        uint256 listerBefore = _staked(coin, lister);
        uint256 posterBefore = _staked(coin, poster);
        uint256 coins = bounties.releaseByUse(id, E);
        console2.log("reserved share (UNB units), coins bought", reserved, coins);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated), "the fill graduated the coin");
        assertEq(bounties.refundableOf(id), refundBefore, "none of the share went back to the poster");
        assertEq(bounties.bountyOf(id).amount, 0, "the whole share was spent");
        uint256 toLister = _staked(coin, lister) - listerBefore;
        assertEq(toLister, coins * bounties.LISTER_SHARE_BPS() / 10_000, "the lister's share of every coin bought");
        assertEq(_staked(coin, poster) - posterBefore, coins - toLister);
        assertTrue(bounties.releasedFor(id, E));
    }

    /// @notice Audit round 2 L-2, when the coin can't graduate in the release: the release buys nothing and stays the
    ///         entry's to run again; once the coin graduates, it buys in the pool.
    function test_a_release_whose_fill_cannot_graduate_waits_for_the_pool() public {
        (uint256 id,) = _settledWithUse();
        (,,, uint256 c) = rc.curveOf(coin);
        uint256 sellable = c - rc.HELD();
        _buy(mallory, coin, rc.quoteUnbForCoins(coin, sellable - sellable / 10_000));
        graduation.setMode(MockGraduation.Mode.Revert);
        uint256 refundBefore = bounties.refundableOf(id);
        vm.expectRevert(CoinBounties.NotTrading.selector);
        bounties.releaseByUse(id, E);
        assertFalse(bounties.releasedFor(id, E));
        graduation.setMode(MockGraduation.Mode.Ok);
        assertGt(bounties.releaseByUse(id, E), 0);
        assertEq(bounties.refundableOf(id), refundBefore, "none of the share went back to the poster");
    }

    /// @notice Audit round 2 I-4: a coin left sold out (its graduation failed in the filling trade) is graduated by the
    ///         release that buys it, which then buys in the pool, instead of reverting until someone else graduates it.
    function test_a_release_into_a_sold_out_coin_graduates_it_first() public {
        (uint256 id,) = _settledWithUse();
        graduation.setMode(MockGraduation.Mode.Revert);
        (,,, uint256 c) = rc.curveOf(coin);
        _buy(mallory, coin, rc.quoteUnbForCoins(coin, c - rc.HELD()));
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.SoldOut));
        graduation.setMode(MockGraduation.Mode.Ok);
        assertGt(bounties.releaseByUse(id, E), 0);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    /// @dev A bounty of 3,000 at market, with 20 lines of use on E a block after posting, settled.
    function _settledWithUse() private returns (uint256 id, uint256 reserved) {
        _fundUnb(poster, 3000);
        vm.prank(poster);
        id = bounties.post(SITE, 3000, 0, uint64(_now() + 1 days));
        _warpBy(12);
        _pay(E, alice, lister, 20);
        _warpBy(1 days + 1);
        bounties.settle(id);
        reserved = bounties.bountyOf(id).reserved;
        assertGt(reserved, 0);
    }
}
