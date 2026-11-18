// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {StackBase} from "../utils/StackBase.sol";
import {MockUnbPool} from "../utils/StackMocks.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";

/// @notice Audit round 3, H-1, H-2 and M-1: `CoinBounties.releaseByUse` is anyone's to call at any moment, so it buys
///         only at a steady price (`ICoinFetch.steadyPrice`, the bound a fetch's buy is held to), and what it doesn't
///         fill stays the entry's. Each test is the audit's proof of concept, now failing as an attack.
contract ReleaseByUseGuardTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint64 private constant TERM = 3 days;
    uint256 private constant BOUNTY = 5_000_000 ether;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private mallory = makeAddr("mallory");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        // The bounties read the steady price from the real fetch, as on a deployment.
        settlement.setFetch(ICoinFetch(address(fetch)));
        _list(E, lister, SITE);
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
    }

    /// Posts, has Alice pay 200,000 USDC of counting lines on `e` (her buys parked, so the curve is untouched), settles.
    function _postUseSettle(bytes32 e, address its, uint256 limit) private returns (uint256 id) {
        _fundUnb(poster, BOUNTY);
        vm.prank(poster);
        id = bounties.post(SITE, BOUNTY, limit, uint64(_now() + TERM));
        _warpBy(1);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        _pay(e, alice, its, 20_000_000);
        pool.setMode(MockUnbPool.Mode.Ok);
        _warpBy(TERM);
        bounties.settle(id);
    }

    function _coins(address c, address who) private view returns (uint256) {
        return _staked(c, who) + IERC20(c).balanceOf(who);
    }

    /// A window with no trade, and the blocks the settled price needs.
    function _quiet() private {
        _warpBy(fetch.WINDOW() + 1);
        vm.roll(block.number + 3);
    }

    /// H-1: a push in the release's own transaction is refused, and the release made once the price is steady again
    /// buys what the honest one would have, to within the drift.
    function test_a_release_inside_a_push_is_refused() public {
        uint256 id = _postUseSettle(E, lister, 0);
        uint256 listerBefore = _coins(coin, lister);
        uint256 snap = vm.snapshotState();
        bounties.releaseByUse(id, E);
        uint256 honest = _coins(coin, lister) - listerBefore;
        vm.revertToState(snap);

        uint256[3] memory pushes = [uint256(1_000_000 ether), 15_000_000 ether, 30_000_000 ether];
        for (uint256 k; k < pushes.length; ++k) {
            uint256 inner = vm.snapshotState();
            _buy(mallory, coin, pushes[k]);
            vm.prank(mallory);
            vm.expectRevert(CoinBounties.Unsteady.selector);
            bounties.releaseByUse(id, E);
            vm.revertToState(inner);
        }

        // Once the push is unwound the price is back where it stood, and the release buys at it.
        _buy(mallory, coin, 15_000_000 ether);
        _sellAll(mallory, coin);
        bounties.releaseByUse(id, E);
        uint256 got = _coins(coin, lister) - listerBefore;
        assertGe(got * 100, honest * 99, "the lister's coins are within 1% of the honest release's");
        assertEq(bounties.shareLeftOf(id, E), 0);
    }

    /// H-2, in one transaction: the poster pushes the price over its own limit and releases. The release is refused, so
    /// nothing is marked released and the refund holds none of the share use earned.
    function test_a_poster_cannot_push_over_its_limit_and_take_the_share() public {
        uint256 id = _postUseSettle(E, lister, rc.priceOf(coin) * 105 / 100);
        uint256 reserved = bounties.bountyOf(id).reserved;
        uint256 listerBefore = _coins(coin, lister);

        _buy(poster, coin, 1_000_000 ether);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.releaseByUse(id, E);
        assertFalse(bounties.releasedFor(id, E));
        _sellAll(poster, coin);
        vm.prank(poster);
        assertEq(bounties.refund(id), BOUNTY - reserved, "the refund is only what nobody's use reserved");

        _quiet();
        bounties.releaseByUse(id, E);
        assertGt(_coins(coin, lister), listerBefore, "the lister is paid once the price is steady");
    }

    /// H-2, held in the open: the poster keeps the price over its limit for a whole window, so the price is steady and
    /// over the limit. The release fills nothing and reverts: the share stays the entry's, and fills once the poster
    /// lets go.
    function test_a_share_that_fills_nothing_stays_the_entrys() public {
        uint256 id = _postUseSettle(E, lister, rc.priceOf(coin) * 105 / 100);
        uint256 reserved = bounties.bountyOf(id).reserved;
        uint256 listerBefore = _coins(coin, lister);

        _buy(poster, coin, 3_000_000 ether);
        fetch.poke(coin);
        _quiet();
        assertTrue(fetch.steadyPrice(coin));
        vm.expectRevert(CoinBounties.NothingFills.selector);
        bounties.releaseByUse(id, E);
        assertFalse(bounties.releasedFor(id, E));
        vm.prank(poster);
        assertEq(bounties.refund(id), BOUNTY - reserved);
        assertEq(bounties.bountyOf(id).amount, reserved, "the share is still held for the entry");

        _sellAll(poster, coin);
        _quiet();
        bounties.releaseByUse(id, E);
        assertGt(_coins(coin, lister), listerBefore);
        vm.prank(poster);
        vm.expectRevert(CoinBounties.NothingToRefund.selector);
        bounties.refund(id);
    }

    /// A limit that fills part of the share: the rest stays the entry's and a later release fills more. The poster's
    /// refund never grows by it.
    function test_a_part_filled_share_is_filled_again_later() public {
        // Mallory holds coins from before the post, to sell later and bring the price down.
        _buy(mallory, coin, 2_000_000 ether);
        _quiet();
        uint256 id = _postUseSettle(E, lister, rc.priceOf(coin) * 103 / 100);
        uint256 reserved = bounties.bountyOf(id).reserved;
        uint256 refundable = bounties.refundableOf(id);

        bounties.releaseByUse(id, E);
        uint256 left = bounties.shareLeftOf(id, E);
        assertGt(left, 0, "the limit filled only part");
        assertLt(left, reserved);
        assertEq(bounties.refundableOf(id), refundable, "the unfilled part is not the poster's");
        assertEq(bounties.bountyOf(id).amount, left, "it is still held");

        // Coins sold back to the curve bring the price under the limit again, and more of the share fills.
        _sellAll(mallory, coin);
        _quiet();
        bounties.releaseByUse(id, E);
        assertLt(bounties.shareLeftOf(id, E), left);
        assertEq(bounties.refundableOf(id), refundable);
        assertEq(bounties.bountyOf(id).amount, bounties.shareLeftOf(id, E));
    }

    /// M-1: an entry with use and no coin. With no coin its share goes to the poster and nothing launches. Its
    /// contributor launches with a dust buy before the settle and anyone releases in that block: refused, since the coin
    /// has no mean yet. Released after the window it pays no snipe tax and buys what the curve quotes for the share.
    function test_a_release_inside_the_snipe_window_is_refused() public {
        bytes32 e2 = keccak256("entry two");
        address lister2 = makeAddr("lister2");
        _list(e2, lister2, SITE);
        _fundUnb(poster, BOUNTY);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, BOUNTY, 0, uint64(_now() + TERM));
        _warpBy(1);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        _pay(e2, alice, lister2, 20_000_000);
        pool.setMode(MockUnbPool.Mode.Ok);
        _warpBy(TERM);

        uint256 snap = vm.snapshotState();
        bounties.settle(id);
        assertEq(bounties.releaseByUse(id, e2), 0, "no coin: nothing bought");
        assertEq(rc.coinOf(e2), address(0), "and nothing launched");
        assertEq(bounties.refundableOf(id), BOUNTY, "the whole bounty is the poster's");
        vm.revertToState(snap);

        address c = _launch(lister2, e2, 1 ether);
        bounties.settle(id);
        uint256 share = bounties.bountyOf(id).reserved;
        vm.prank(mallory);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.releaseByUse(id, e2);

        _quiet();
        assertEq(rc.snipeTaxBps(c), 0);
        (uint256 quoted,,,) = rc.quoteBuy(c, share);
        uint256 supply = unb.totalSupply();
        uint256 dead = unb.balanceOf(address(0xdEaD));
        bounties.releaseByUse(id, e2);
        assertEq(supply - unb.totalSupply() + unb.balanceOf(address(0xdEaD)) - dead, 0, "no tax is burned");
        assertEq(_staked(c, lister2) + _staked(c, poster), quoted, "the curve's quote for the share");
    }
}
