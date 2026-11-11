// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {console2} from "forge-std/console2.sol";
import {StackBase} from "../utils/StackBase.sol";
import {RealStackBase} from "../utils/RealStackBase.sol";
import {CoinState} from "../../../src/coins/ICoins.sol";
import {MockUnbPool} from "../utils/StackMocks.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";

/// @notice Audit round 2 H-2 (`poc-skills/FetchDropSandwich.t.sol`, inverted, and the scenarios the fix round asked for).
///         The fetch's drift bound was one-sided around a lagging mean: after a price drop anyone could push the price
///         back up to 1.01 x the mean in one transaction, run `completeBuy` on a parked buy, and sell back (Mallory took
///         428,381 UNB, Alice lost 42.4% of her coins). A fetch now buys only within the drift, up or down, of both the
///         window mean and the settled price (the end of the block two before this one, which no trade in this block or
///         the last can move). Each scenario tries the largest push the bound lets through and reports what it gains.
contract FetchDropSandwichTest is StackBase {
    bytes32 private constant E = keccak256("entry");
    uint256 private constant DRIFT = 100; // the deployment's MAX_DRIFT_BPS

    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice"); // the payer whose fetch is parked
    address private bob = makeAddr("bob"); // a large holder who exits (an organic drop)
    address private mallory = makeAddr("mallory"); // the attacker
    address private keeper = makeAddr("keeper");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, keccak256("site.example"));
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
    }

    // ───────────────────────────────────────────────── the scenarios

    /// @notice Dump then pump, the audit's attack: Bob's ordinary exit drops the price 42% below its mean; Mallory pushes
    ///         it back to 1.0099 x the mean in one transaction and completes Alice's parked buy. Refused: the push is a
    ///         fast move off the settled price. Nobody can complete it until the mean has caught up with the drop, and
    ///         then it buys at the price that stands.
    function test_a_push_after_a_drop_never_completes_a_parked_buy() public {
        _park(alice, 15_000e6);
        _bobHolds(true);
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        assertLt(
            spot * 10_000, mean * (10_000 - DRIFT), "the drop is a fast move down: even an honest completion waits"
        );
        assertEq(_maxPush(), 0, "no push satisfies both references");

        // The audit's push: to just under 1.01 x the lagging mean.
        uint256 push = _pushTo(mean * (10_000 + DRIFT) / 10_000);
        _buy(mallory, coin, push);
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
        assertEq(fetch.parked(coin, alice), 15_000e6, "still parked for Alice");
        uint256 back = _sellAll(mallory, coin);
        console2.log("dump-then-pump: Mallory's push and unwind lose (UNB)", (push - back) / 1e18);

        // A window later, with the lines' pokes, the mean has met the price: anyone completes it at the price that stands.
        _settleDown();
        vm.prank(keeper);
        assertGt(fetch.completeBuy(coin, alice), 0);
    }

    /// @notice The same with a small parked buy (1,000 USDC): refused alike.
    function test_a_push_after_a_drop_never_completes_a_small_parked_buy() public {
        _park(alice, 1_000e6);
        _bobHolds(true);
        (uint256 mean,) = fetch.referenceOf(coin);
        _buy(mallory, coin, _pushTo(mean * (10_000 + DRIFT) / 10_000));
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
    }

    /// @notice A pump with no drop, the atomic sandwich: Mallory pushes as far as the bound allows and completes Alice's
    ///         parked buy in the same transaction. Refused: a third party completes only at a price no higher than the
    ///         settled one, so not right after its own push.
    function test_a_pump_cannot_complete_someone_elses_buy_after_its_push() public {
        _park(alice, 15_000e6);
        _bobHolds(false);
        uint256 push = _maxPush();
        assertGt(push, 0);
        _buy(mallory, coin, push);
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
        // With no push, anyone completes it.
        _sellAll(mallory, coin);
        _warpBy(2);
        vm.prank(keeper);
        assertGt(fetch.completeBuy(coin, alice), 0);
    }

    /// @notice The residual: a push ahead of the payer's own completion (or of a claim's fetch), which takes ordering the
    ///         payer's transaction. It is held to the drift: Alice gets at most about 1% fewer coins.
    function test_a_pump_ahead_of_the_payers_own_completion_is_held_to_the_drift() public {
        _park(alice, 15_000e6);
        _bobHolds(false);
        uint256 fair = _honest();
        uint256 push = _maxPush();
        _buy(mallory, coin, push);
        vm.prank(alice);
        uint256 got = fetch.completeBuy(coin, alice);
        uint256 back = _sellAll(mallory, coin);
        console2.log("pump ahead of the payer: Alice's shortfall (bps)", _bps(fair, got));
        _logPnl("pump ahead of the payer", int256(back) - int256(push));
        assertLe(_bps(fair, got), DRIFT, "Alice pays at most the drift");
    }

    /// @notice A pump held two blocks, after which the settled price is the pushed one and a third party may complete:
    ///         still held to the drift of the mean, and the push sat in the open for two blocks first.
    function test_a_pump_held_two_blocks_is_held_to_the_drift() public {
        _park(alice, 15_000e6);
        _bobHolds(false);
        uint256 fair = _honest();
        uint256 push = _maxPush();
        _buy(mallory, coin, push);
        _warpBy(2);
        vm.prank(mallory);
        uint256 got = fetch.completeBuy(coin, alice);
        uint256 back = _sellAll(mallory, coin);
        console2.log("pump held two blocks: Alice's shortfall (bps)", _bps(fair, got));
        _logPnl("pump held two blocks", int256(back) - int256(push));
        assertLe(_bps(fair, got), DRIFT, "Alice pays at most the drift");
    }

    /// @notice Repeated pokes: Mallory pushes to the bound, waits out the two blocks so the settled price is her pushed
    ///         one, pokes the fetch's anchors, and pushes again, twenty times over a minute. The settled price walks with
    ///         her, but the window mean does not: the price stays within the drift of the mean, so the walk stops there.
    function test_repeated_pushes_and_pokes_walk_no_further_than_the_drift_of_the_mean() public {
        _park(alice, 15_000e6);
        _bobHolds(false);
        (uint256 mean0,) = fetch.referenceOf(coin);
        uint256 fair = _honest();
        uint256 pushed;
        for (uint256 i; i < 20; ++i) {
            uint256 push = _maxPush();
            if (push != 0) {
                _buy(mallory, coin, push);
                pushed += push;
            }
            _warpBy(3);
            fetch.poke(coin);
        }
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        console2.log("repeated pokes: mean before, mean after, spot (1e18)", mean0, mean, spot);
        assertLe(spot * 10_000, mean0 * (10_000 + 2 * DRIFT), "the walk ends within the drift of the mean");
        vm.prank(mallory);
        uint256 got = fetch.completeBuy(coin, alice);
        uint256 back = _sellAll(mallory, coin);
        _logPnl("repeated pokes (a position held a minute)", int256(back) - int256(pushed));
        console2.log("repeated pokes: Alice's shortfall against the price before the walk (bps)", _bps(fair, got));
        assertLe(_bps(fair, got), 2 * DRIFT, "Alice pays at most about the drift");
    }

    /// @notice Same-timestamp trades: blocks that share a timestamp move neither the mean nor the cumulative, but the
    ///         settled price is by block, so a push in this block is measured against the price before the last two.
    function test_a_push_in_blocks_sharing_a_timestamp_is_measured_by_block() public {
        _park(alice, 15_000e6);
        _bobHolds(false);
        uint256 t = vm.getBlockTimestamp();
        vm.roll(vm.getBlockNumber() + 1);
        _buy(mallory, coin, 1_000_000 ether); // some 6%, same second
        vm.roll(vm.getBlockNumber() + 1);
        assertEq(vm.getBlockTimestamp(), t);
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
        // Two blocks later in the same second, the settled price is the pushed one, but the mean is not.
        vm.roll(vm.getBlockNumber() + 2);
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
    }

    /// @notice A young coin (younger than a window) has no mean: any push, and an honest completion, wait.
    function test_a_young_coins_parked_buy_waits_for_a_window() public {
        bytes32 young = keccak256("young entry");
        _list(young, lister, keccak256("site.example"));
        address c = _launch(lister, young, 1_000_000 ether);
        _warpBy(10 minutes);
        pool.setMode(MockUnbPool.Mode.Unsteady);
        usdc.mint(address(fetch), 5_000e6);
        vm.prank(address(settlement));
        fetch.onLine(young, alice, 5_000e6);
        pool.setMode(MockUnbPool.Mode.Ok);
        assertEq(fetch.parked(c, alice), 5_000e6);
        _buy(mallory, c, 100_000 ether);
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(c, alice);
    }

    // ───────────────────────────────────────────────── the scenario's pieces

    function _park(address payer, uint256 usdcAmt) private {
        pool.setMode(MockUnbPool.Mode.Unsteady);
        usdc.mint(address(fetch), usdcAmt);
        vm.prank(address(settlement));
        fetch.onLine(E, payer, usdcAmt);
        pool.setMode(MockUnbPool.Mode.Ok);
        assertEq(fetch.parked(coin, payer), usdcAmt);
    }

    /// @dev Bob buys and holds for most of an hour; lines on the entry poke the anchors as they come; then he exits.
    function _bobHolds(bool exits) private {
        _buy(bob, coin, 10_000_000 ether);
        fetch.poke(coin);
        _warpBy(20 minutes);
        fetch.poke(coin);
        _warpBy(20 minutes);
        fetch.poke(coin);
        _warpBy(16 minutes);
        if (exits) _sellAll(bob, coin);
        _warpBy(2);
    }

    /// @dev Time passes with the lines' pokes until the window mean has met the price.
    function _settleDown() private {
        for (uint256 i; i < 4; ++i) {
            _warpBy(10 minutes);
            fetch.poke(coin);
        }
    }

    function _within(uint256 price, uint256 ref) private pure returns (bool) {
        return ref != 0 && price * 10_000 <= ref * (10_000 + DRIFT) && price * 10_000 >= ref * (10_000 - DRIFT);
    }

    /// @dev Whether the fetch would buy now (its two references).
    function _allowed() private view returns (bool) {
        (uint256 mean, uint256 spot) = fetch.referenceOf(coin);
        return _within(spot, mean) && _within(spot, rc.settledPriceOf(coin));
    }

    /// @dev The largest buy after which the fetch would still buy; zero when none would.
    function _maxPush() private returns (uint256 lo) {
        uint256 hi = 60_000_000 ether;
        for (uint256 i; i < 64 && hi - lo > 1 ether; ++i) {
            uint256 mid = (lo + hi) / 2;
            uint256 snap = vm.snapshotState();
            _buy(mallory, coin, mid);
            bool ok = _allowed();
            vm.revertToState(snap);
            if (ok) lo = mid;
            else hi = mid;
        }
        if (lo != 0) {
            uint256 snap = vm.snapshotState();
            _buy(mallory, coin, lo);
            bool ok = _allowed();
            vm.revertToState(snap);
            if (!ok) lo = 0;
        }
    }

    /// @dev The buy that takes the price to `target`.
    function _pushTo(uint256 target) private returns (uint256 lo) {
        uint256 hi = 60_000_000 ether;
        for (uint256 i; i < 64 && hi - lo > 1 ether; ++i) {
            uint256 mid = (lo + hi) / 2;
            uint256 snap = vm.snapshotState();
            _buy(mallory, coin, mid);
            bool under = rc.priceOf(coin) <= target;
            vm.revertToState(snap);
            if (under) lo = mid;
            else hi = mid;
        }
    }

    /// @dev Alice's coins if anyone completes her buy now.
    function _honest() private returns (uint256 coins) {
        uint256 snap = vm.snapshotState();
        vm.prank(keeper);
        coins = fetch.completeBuy(coin, alice);
        vm.revertToState(snap);
    }

    function _bps(uint256 fair, uint256 got) private pure returns (uint256) {
        return got >= fair ? 0 : (fair - got) * 10_000 / fair;
    }

    function _logPnl(string memory what, int256 pnl) private pure {
        if (pnl >= 0) console2.log(string.concat(what, ": Mallory gains (UNB)"), uint256(pnl) / 1e18);
        else console2.log(string.concat(what, ": Mallory loses (UNB)"), uint256(-pnl) / 1e18);
    }
}

/// @notice Audit round 2 H-2 on a graduated coin, with the real `CoinGraduation` on a v4 PoolManager: the settled price
///         is the pool record's held value at the end of the block two before this one, which no swap or sample in
///         this block or the last can move, and a pool seeded in either has none.
contract FetchGraduatedSandwichTest is RealStackBase {
    bytes32 private constant E = keccak256("graduated entry");
    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice");
    address private bob = makeAddr("bob");
    address private mallory = makeAddr("mallory");
    address private keeper = makeAddr("keeper");
    address private coin;

    function setUp() public {
        vm.warp(1_799_971_200);
        vm.roll(1_000_000);
        _deployReal();
        settlement.setEpochSeconds(1 days);
        settlement.setEntry(E, lister, true);
        settlement.setSite(E, keccak256("site.example"));
        _give(lister, 1_000_000 ether);
        vm.prank(lister);
        (coin,) = rc.launch(E, 1_000_000 ether, 0, block.timestamp, lister);
        _step(1 hours);
        (,,, uint256 c) = rc.curveOf(coin);
        uint256 fill = rc.quoteUnbForCoins(coin, c - rc.HELD()) + 1 ether;
        _give(bob, fill);
        vm.prank(bob);
        rc.buy(coin, fill, 0, block.timestamp, bob);
        assertEq(uint8(rc.stateOf(coin)), uint8(CoinState.Graduated));
    }

    function test_a_coin_graduated_in_this_block_or_the_last_has_no_settled_price() public {
        assertEq(rc.settledPriceOf(coin), 0);
        vm.roll(vm.getBlockNumber() + 1);
        assertEq(rc.settledPriceOf(coin), 0);
        vm.roll(vm.getBlockNumber() + 1);
        assertEq(rc.settledPriceOf(coin), grad.settledPriceOf(coin));
        assertGt(rc.settledPriceOf(coin), 0);
    }

    /// @notice A push in the pool, then samples of it in the same block (the I-5 step): the settled held value is the
    ///         one from before, so neither the payer nor anyone else completes a parked buy into it.
    function test_a_push_in_the_pool_never_completes_a_parked_buy() public {
        // An hour of samples: the record holds the pool's price.
        for (uint256 i; i < 6; ++i) {
            _step(10 minutes);
            grad.poke(coin);
            fetch.poke(coin);
        }
        _park(alice, 15_000e6);
        uint256 settled = rc.settledPriceOf(coin);
        uint256 fair = _honest();
        assertGt(fair, 0, "an honest completion runs");

        _give(mallory, 3_000_000 ether);
        vm.startPrank(mallory);
        rc.buy(coin, 3_000_000 ether, 0, block.timestamp, mallory);
        vm.stopPrank();
        _step(1);
        grad.poke(coin);
        grad.poke(coin);
        console2.log("graduated: settled, spot after the push (1e18)", settled, rc.priceOf(coin));
        assertEq(rc.settledPriceOf(coin), settled, "the push and its samples are this block's and the last's");
        vm.prank(mallory);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
        vm.prank(alice);
        vm.expectRevert(abi.encodeWithSelector(CoinFetch.Refused.selector, CoinFetch.Why.Drift));
        fetch.completeBuy(coin, alice);
    }

    function _park(address payer, uint256 usdcAmt) private {
        pool.setMode(MockUnbPool.Mode.Unsteady);
        usdc.mint(address(fetch), usdcAmt);
        vm.prank(address(settlement));
        fetch.onLine(E, payer, usdcAmt);
        pool.setMode(MockUnbPool.Mode.Ok);
        assertEq(fetch.parked(coin, payer), usdcAmt);
    }

    function _honest() private returns (uint256 coins) {
        uint256 snap = vm.snapshotState();
        vm.prank(keeper);
        coins = fetch.completeBuy(coin, alice);
        vm.revertToState(snap);
    }

    function _give(address who, uint256 amount) private {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(rc), type(uint256).max);
    }

    /// @dev A block a second (read through the cheatcodes: under via-IR a function may read `block.*` once).
    function _step(uint256 dt) private {
        vm.warp(vm.getBlockTimestamp() + dt);
        vm.roll(vm.getBlockNumber() + dt);
    }
}
