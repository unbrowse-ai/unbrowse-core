// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {ICoinFetch} from "../../src/coins/ICoins.sol";
import {StackBase} from "./utils/StackBase.sol";

/// @notice A coinless entry's share is fixed at settle (Amit, 14 Nov): an entry with no coin at the moment of `settle`
///         gives its share to the poster, even if its lister launches afterwards; one with a coin at settle releases as
///         usual. "The moment" is the order of the calls, not the second: a launch in the same block as the settle counts
///         before it or after it as it was sent.
contract BountyCoinAtSettleTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    bytes32 private constant E2 = keccak256("entry two");
    uint256 private constant AMOUNT = 0.1 ether; // small enough that the 5% cap doesn't bind
    uint64 private constant TERM = 3 days;

    address private lister = makeAddr("lister");
    address private lister2 = makeAddr("lister2");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        settlement.setFetch(ICoinFetch(address(fetch)));
        _list(E, lister, SITE);
        _list(E2, lister2, SITE);
    }

    /// A bounty for the site, used on E twice and on E2 once by others, past its deadline but not settled.
    function _usedPastDeadline() private returns (uint256 id) {
        return _usedPastDeadline(AMOUNT);
    }

    function _usedPastDeadline(uint256 amount) private returns (uint256 id) {
        _fundUnb(poster, amount);
        vm.prank(poster);
        id = bounties.post(SITE, amount, 0, uint64(_now() + TERM));
        _warpBy(1);
        _pay(E, alice, lister, 2);
        _pay(E2, bob, lister2, 1);
        _warpBy(TERM);
    }

    /// A window with no trade, and the blocks the settled price needs.
    function _quiet() private {
        _warpBy(fetch.WINDOW() + 1);
        vm.roll(block.number + 3);
    }

    function _assertHeldIsOwed(uint256 id) private view {
        assertEq(unb.balanceOf(address(bounties)), bounties.bountyOf(id).amount + bounties.refundableOf(id));
    }

    /// A launch sent just before the settle, in the same block: the coin was there at settle, so the share is the
    /// entry's. It waits out the new coin's window like any release, then buys.
    function test_a_launch_just_before_settle_keeps_the_share_for_the_entry() public {
        uint256 id = _usedPastDeadline();
        address coin = _launch(lister, E, 1 ether);
        assertFalse(bounties.coinAtSettle(id, E), "not settled yet");
        bounties.settle(id);
        assertTrue(bounties.coinAtSettle(id, E), "the coin was there at settle");
        assertFalse(bounties.coinAtSettle(id, E2), "E2 has none");
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.releaseByUse(id, E);
        _quiet();
        uint256 refundable = bounties.refundableOf(id);
        assertGt(bounties.releaseByUse(id, E), 0, "the share bought the entry's coin");
        assertGt(_staked(coin, lister), 0);
        assertEq(bounties.refundableOf(id), refundable, "nothing of it is the poster's");
        _assertHeldIsOwed(id);
    }

    /// A launch sent just after the settle, in the same block: the entry had no coin at settle, so its share is the
    /// poster's, though the coin exists by the time anyone releases.
    function test_a_launch_just_after_settle_gives_the_share_to_the_poster() public {
        uint256 id = _usedPastDeadline();
        bounties.settle(id);
        address coin = _launch(lister, E, 1 ether);
        assertFalse(bounties.coinAtSettle(id, E), "launched after the settle, though the coin exists now");
        _quiet();
        uint256 refundable = bounties.refundableOf(id);
        uint256 held = unb.balanceOf(address(bounties));
        assertEq(bounties.releaseByUse(id, E), 0, "nothing bought");
        assertEq(_staked(coin, lister), 0);
        assertEq(unb.balanceOf(address(bounties)), held, "no UNB moved");
        assertGt(bounties.refundableOf(id), refundable, "the share is the poster's");
        assertEq(bounties.shareLeftOf(id, E), 0);
        vm.expectRevert(CoinBounties.AlreadyReleased.selector);
        bounties.releaseByUse(id, E);
        _assertHeldIsOwed(id);
    }

    /// Settling through the poster's refund fixes the same moment. The bounty is large, so the 5% cap leaves the poster
    /// something to take back at once.
    function test_a_refund_that_settles_fixes_the_moment_too() public {
        uint256 id = _usedPastDeadline(1_000_000 ether);
        vm.prank(poster);
        bounties.refund(id); // settles first
        assertTrue(bounties.bountyOf(id).settled);
        _launch(lister, E, 1 ether);
        _quiet();
        assertEq(bounties.releaseByUse(id, E), 0, "launched after the settle: nothing bought");
        assertGt(bounties.refundableOf(id), 0, "the share is the poster's");
    }

    /// `RouteCoins` numbers its launches from 1, in the order they ran; any other address has none. A settle records the
    /// count, and a bounty settled before any launch finds every entry coinless.
    function test_launches_are_numbered_in_order_and_a_settle_records_the_count() public {
        uint256 early = _usedPastDeadline();
        assertEq(rc.launches(), 0);
        bounties.settle(early); // before any launch
        address c2 = _launch(lister2, E2, 1 ether);
        address c1 = _launch(lister, E, 1 ether);
        assertEq(rc.launches(), 2);
        assertEq(rc.launchNumberOf(c2), 1);
        assertEq(rc.launchNumberOf(c1), 2);
        assertEq(rc.launchNumberOf(address(0xBEEF)), 0, "no coin, no number");
        assertEq(rc.launchNumberOf(address(0)), 0);
        assertFalse(bounties.coinAtSettle(early, E2), "settled before any launch");
        assertFalse(bounties.coinAtSettle(early, E));

        uint256 late = _usedPastDeadline();
        bounties.settle(late);
        assertTrue(bounties.coinAtSettle(late, E2));
        assertTrue(bounties.coinAtSettle(late, E));
        assertFalse(bounties.coinAtSettle(late, keccak256("never listed")));
    }

    /// The order of releases changes nothing: E (launched after settle) goes to the poster and E2 (launched before)
    /// buys, whichever is released first, and nothing is left behind.
    function test_the_order_of_releases_changes_nothing() public {
        uint256 id = _usedPastDeadline();
        address c2 = _launch(lister2, E2, 1 ether);
        bounties.settle(id);
        _launch(lister, E, 1 ether);
        _quiet();
        uint256 reserved = bounties.bountyOf(id).reserved;

        uint256 snap = vm.snapshotState();
        assertEq(bounties.releaseByUse(id, E), 0);
        assertGt(bounties.releaseByUse(id, E2), 0);
        uint256 toPosterFirst = bounties.refundableOf(id);
        uint256 coinsFirst = _staked(c2, lister2) + _staked(c2, poster);
        _assertHeldIsOwed(id);
        vm.revertToState(snap);

        assertGt(bounties.releaseByUse(id, E2), 0);
        assertEq(bounties.releaseByUse(id, E), 0);
        uint256 toPosterSecond = bounties.refundableOf(id);
        uint256 coinsSecond = _staked(c2, lister2) + _staked(c2, poster);
        _assertHeldIsOwed(id);

        // E's share is two thirds of the reserve either way; which release takes the rounding unit depends on order.
        assertApproxEqAbs(toPosterFirst, reserved * 2 / 3, 1);
        assertApproxEqAbs(toPosterSecond, reserved * 2 / 3, 1);
        assertApproxEqRel(coinsFirst, coinsSecond, 1e12);
        assertEq(bounties.bountyOf(id).amount, bounties.shareLeftOf(id, E2), "only what E2 may still fill is held");
    }
}
