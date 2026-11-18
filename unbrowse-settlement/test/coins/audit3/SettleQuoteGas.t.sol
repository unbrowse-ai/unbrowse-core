// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {StackBase} from "../utils/StackBase.sol";
import {MockUnbPool} from "../utils/StackMocks.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";

/// @notice Audit round 4 (GLM 2.1): `CoinBounties._settle` called the pool's quotes bare, so a pool that could not
///         answer one (a v4 pool with no active liquidity, walking thousands of dust ticks until it runs out of gas)
///         reverted every `settle` and every `refund`, and the poster's UNB was held. The quotes are now given a
///         bounded gas each, and a pool that can't answer leaves the cap valued at the pool's mean.
contract SettleQuoteGasTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint64 private constant TERM = 3 days;
    uint256 private constant BOUNTY = 5_000_000 ether;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, SITE);
        _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
    }

    function _postAndUse() private returns (uint256 id) {
        _fundUnb(poster, BOUNTY);
        vm.prank(poster);
        id = bounties.post(SITE, BOUNTY, 0, uint64(_now() + TERM));
        _warpBy(1);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        _pay(E, alice, lister, 20_000_000); // 200,000 USDC of counting lines
        pool.setMode(MockUnbPool.Mode.Ok);
        _warpBy(TERM);
    }

    /// A pool whose quotes burn all the gas they are given: the settle goes through, valued at the mean, and the poster
    /// takes back exactly what use didn't reserve.
    function test_a_pool_that_cannot_quote_holds_neither_settle_nor_refund() public {
        uint256 id = _postAndUse();
        uint256 snap = vm.snapshotState();
        bounties.settle(id);
        uint256 honest = bounties.bountyOf(id).reserved;
        vm.revertToState(snap);

        pool.setMode(MockUnbPool.Mode.WalkSpin);
        uint256 g = gasleft();
        bounties.settle{gas: 8_000_000}(id);
        assertLt(g - gasleft(), 3_000_000, "one bounded quote was burned, not the caller's whole gas");
        uint256 reserved = bounties.bountyOf(id).reserved;
        // The mean carries no price impact, so it values the cap a little above the steady quote.
        assertGe(reserved, honest);
        assertLe(reserved * 100, honest * 102, "within the impact of the honest quote");
        vm.prank(poster);
        assertEq(bounties.refund(id), BOUNTY - reserved);
    }

    /// The same through `refund`, which settles first: it is not held either.
    function test_a_refund_settles_through_a_pool_that_cannot_quote() public {
        uint256 id = _postAndUse();
        pool.setMode(MockUnbPool.Mode.WalkSpin);
        vm.prank(poster);
        uint256 back = bounties.refund{gas: 8_000_000}(id);
        assertEq(back, BOUNTY - bounties.bountyOf(id).reserved);
        assertGt(bounties.bountyOf(id).reserved, 0, "use still reserved its share");
    }

    /// Nobody makes a quote fail by sending too little gas: the settle reverts `LowGas` and changes nothing.
    function test_a_settle_without_gas_for_the_quote_reverts() public {
        uint256 id = _postAndUse();
        uint256 quoteGas = bounties.QUOTE_GAS();
        vm.expectRevert(CoinBounties.LowGas.selector);
        bounties.settle{gas: quoteGas}(id);
        assertFalse(bounties.bountyOf(id).settled);
        bounties.settle(id);
        assertTrue(bounties.bountyOf(id).settled);
    }

    /// A pool that answers but is pushed still defers the settle, as before.
    function test_a_pushed_pool_still_defers_the_settle() public {
        uint256 id = _postAndUse();
        pool.setMode(MockUnbPool.Mode.Unsteady);
        vm.expectRevert(CoinBounties.Unsteady.selector);
        bounties.settle(id);
    }
}
