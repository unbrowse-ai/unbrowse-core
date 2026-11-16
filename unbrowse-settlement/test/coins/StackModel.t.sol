// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ICoinStakes} from "../../src/coins/ICoins.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {StackBase} from "./utils/StackBase.sol";

/// @notice The staking, fetch and bounty contracts against the Quint model (`spec/coins/coins.qnt`, `coins_current`).
///
///         Units: deployed at the model's own numbers (supply 1,000,000, virtual UNB 3,000, a no-fee UNB pool of
///         100,000 against 100,000, lines of 100), so one base unit of a coin, of UNB and of USDC is one model unit
///         (the model's coin unit is 1,000 coins, its UNB unit 10,000 UNB, its USDC unit a USDC unit). A model minute is
///         60 seconds and an epoch a day, counted from a timestamp that is a whole number of days.
///
///         Every expected number was read from the model on 11 Nov 2026 with Quint 0.33.1, from
///         `unbrowse-settlement/spec/coins`, as `echo '<expr>' | quint -r coins.qnt::coins_current`. The scenario each
///         test replays is the model's own (`nBase`, `pays_report`, `use_report`, `wash_pays_report`, `frontRun` for
///         `limit_report`, `lock_report`, `settle_pump_report`), step for step.
contract StackModelTest is StackBase {
    bytes32 private constant R1 = keccak256("r1");
    bytes32 private constant R3 = keccak256("r3");
    bytes32 private constant B1 = keccak256("b1");
    bytes32 private constant B1N = keccak256("b1n");
    bytes32 private constant B3 = keccak256("b3");
    uint64 private constant DAY_DELAY = 1 days; // route_coin.unstake_delay, 1,440 model minutes
    uint256 private constant EPOCH_MIN = 1440;
    uint256 private constant FLOOR_PRICE = 3_000_000; // the model's FLOOR_PRICE, scaled by 1e9

    address private L = makeAddr("L");
    address private P = makeAddr("P");
    address private U = makeAddr("U");
    address private S = makeAddr("S");
    address private A1 = makeAddr("A1");
    address private A2 = makeAddr("A2");
    address private A3 = makeAddr("A3");
    address private b1;

    function setUp() public {
        vm.warp(1_799_971_200); // a whole number of days: the model's minute 0, epoch start
        _deployModel(_modelScale());
    }

    function _deployModel(Scale memory s) private {
        _deployStack(s);
        settlement.setEpochSeconds(1 days);
        _list(B1, L, R1);
        _list(B3, S, R3);
    }

    /// The model has no drift bound on the fetch's buy (it is this contract's, brief Part 3 item 4). A scenario whose
    /// fetches come in the same minute replays with the bound at its widest.
    function _deployModelWithoutDriftBound() private {
        Scale memory s = _modelScale();
        s.driftBps = 1000; // the most CoinFetch takes
        _deployModel(s);
    }

    /// `nBase`: L launches b1 with 300 and stakes it with a day's exit; ten minutes on U fetches b1 (L serves), which
    /// buys U coins, staked for it. → L's lot 90,081 (day, earning from epoch 1); U's lot 17,060; pool (99,936 UNB,
    /// 100,065 USDC); curve (360, 892,859); U and L checked.
    function _nBase() private {
        b1 = _launch(L, B1, 300);
        _stakeAll(L, b1, DAY_DELAY);
        _tickMinutes(10);
        _pay(B1, U, L, 1);
    }

    function test_model_nBase() public {
        _nBase();
        assertEq(_lot(b1, L, DAY_DELAY).pending, 90_081);
        assertEq(_lot(b1, U, DAY_DELAY).pending, 17_060);
        assertEq(_lot(b1, U, DAY_DELAY).pendingFrom, settlement.epoch() + 1);
        assertEq(pool.reserveUnb(), 99_936);
        assertEq(pool.reserveUsdc(), 100_065);
        (uint256 u, uint256 c) = _reserves(b1);
        assertEq(u, 360);
        assertEq(c, 892_859);
        assertTrue(stakes.checked(B1, U));
        assertTrue(stakes.checked(B1, L));
        assertEq(paidBy[U], 100);
    }

    /// `pays_report` → { coins1: 129498, coins2: 83549, failedCost: 0, firstPayerPaidBySecond: 83, listerPaid1: 58,
    /// listerPaid2: 58, paid1: 68, paid2: 152, paidAfterBreak: 0, payerPaidByItsOwn: 0, share: 650 }; with the stakes
    /// contract holding 69 then 222 USDC (dust 1 then 2), owed L 58 → 116, U 10 → 21, P 0 → 83.
    /// `n_a_fetch_pays_those_before_it_and_not_its_payer`, `n_a_broken_route_pays_its_stakers_nothing`.
    function test_model_pays_report() public {
        _nBase();
        _tickMinutes(EPOCH_MIN);
        _pay(B1, P, L, 10);
        assertEq(_owedUsdc(b1, L), 58);
        assertEq(_owedUsdc(b1, U), 10);
        assertEq(_owedUsdc(b1, P), 0); // payerPaidByItsOwn
        assertEq(_coinsOf(b1, P), 129_498);
        assertEq(usdc.balanceOf(address(stakes)), 69); // paid1 68 + dust 1
        assertEq(pool.reserveUnb(), 99_360);
        assertEq(pool.reserveUsdc(), 100_646);

        _tickMinutes(EPOCH_MIN);
        _pay(B1, S, L, 10);
        assertEq(_owedUsdc(b1, L), 116); // listerPaid2 58
        // The model's 21 and the unit of U's first payout the running sum carried (the replay's D_RUNNING_SUM: the
        // model floors each holder's share per payout); the USDC paid in, 222, is the model's to the unit.
        assertEq(_owedUsdc(b1, U), 22);
        assertEq(_owedUsdc(b1, P), 83); // firstPayerPaidBySecond
        assertEq(_owedUsdc(b1, S), 0);
        assertEq(_coinsOf(b1, S), 83_549);
        assertEq(usdc.balanceOf(address(stakes)), 222); // paid2 152 + dust 2

        // The route breaks; A3's ten lines fail: they pay nobody and cost A3 nothing.
        _tickMinutes(EPOCH_MIN);
        uint256 before = usdc.balanceOf(address(stakes));
        _fail(B1, A3, L);
        assertEq(usdc.balanceOf(address(stakes)), before); // paidAfterBreak 0
        assertEq(paidBy[A3], 0); // failedCost 0
        (bool passed,) = stakes.latestPassed(B1, A3);
        assertFalse(passed);

        // Holders pull exactly what they are owed; the dust stays.
        vm.prank(L);
        stakes.claim(b1);
        assertEq(usdc.balanceOf(L), 116);
    }

    /// `use_report` → { userCoins: 16432, lastUserCoins: 15276, listerUsdc: 0, … }: three more wallets fetch b1 ten
    /// minutes apart; S's fetch buys 15,839; nothing is paid to stake in the epoch it was staked (owedAll 0). Pool
    /// after: (99,744, 100,260); curve (549, 845,312).
    function test_model_use_report() public {
        _nBase();
        _tickMinutes(10);
        _pay(B1, P, L, 1);
        _tickMinutes(10);
        _pay(B1, S, L, 1);
        _tickMinutes(10);
        _pay(B1, A3, L, 1);
        assertEq(_coinsOf(b1, P), 16_432);
        assertEq(_coinsOf(b1, S), 15_839);
        assertEq(_coinsOf(b1, A3), 15_276);
        assertEq(pool.reserveUnb(), 99_744);
        assertEq(pool.reserveUsdc(), 100_260);
        (uint256 u, uint256 c) = _reserves(b1);
        assertEq(u, 549);
        assertEq(c, 845_312);
        assertEq(_owedUsdc(b1, L) + _owedUsdc(b1, U) + _owedUsdc(b1, P) + _owedUsdc(b1, S), 0);
        assertEq(usdc.balanceOf(L), 0); // listerUsdc: no lister cut
    }

    /// `wash_pays_report` → { back: 695, coinValue: 5360, served: 0, spent: 10000, stakedOfSupply: 10 }: A1 lists b1n,
    /// launches it with 300 and stakes; A2 fetches it; a day on A2 pays 100 lines. Owed A1 585, A2 110; stakes hold
    /// 696; A2's coins 568,076; curve (5,776, 341,843); pool (94,401, 105,934).
    /// `n_a_wash_gets_back_only_its_part_of_the_supply`: it loses at least 30% of what it paid.
    function test_model_wash_pays_report() public {
        _nBase();
        _list(B1N, A1, R1);
        address b1n = _launch(A1, B1N, 300);
        _stakeAll(A1, b1n, DAY_DELAY);
        _tickMinutes(10);
        _pay(B1N, A2, A1, 1);
        _tickMinutes(EPOCH_MIN);
        uint256 coins0 = _coinsOf(b1n, A2);
        assertEq(coins0, 17_060);
        uint256 spent0 = paidBy[A2];
        _pay(B1N, A2, A1, 100);
        uint256 back = _owedUsdc(b1n, A1) + _owedUsdc(b1n, A2);
        assertEq(_owedUsdc(b1n, A1), 585);
        assertEq(_owedUsdc(b1n, A2), 110);
        assertEq(back, 695);
        assertEq(usdc.balanceOf(address(stakes)), 696);
        assertEq(_coinsOf(b1n, A2), 568_076);
        (uint256 u, uint256 c) = _reserves(b1n);
        assertEq(u, 5776);
        assertEq(c, 341_843);
        assertEq(pool.reserveUnb(), 94_401);
        assertEq(pool.reserveUsdc(), 105_934);
        (uint256 coinValue,) = rc.quoteSell(b1n, _coinsOf(b1n, A2) - coins0);
        assertEq(coinValue, 5360);
        uint256 spent = paidBy[A2] - spent0;
        assertEq(spent, 10_000);
        assertEq(usdc.balanceOf(A1), 0); // served: no lister cut
        // It gets back its stake's part (11% of supply) in USDC and coins worth 5,308 UNB units at one USDC unit each.
        assertGe(spent - back - coinValue, spent * 30 / 100);
    }

    /// `limit_report` → open: { confirmed: true, filled: 3000, posterBack: 0, profit: 2337 }; limited (twice the
    /// opening price): { confirmed: false, filled: 0, posterBack: 3000, profit: -14 }; wide (eight times): filled 3000.
    /// From `frontRun`: A1 launches b1n with 3,000 of its 12,000 ahead of P's bounty; P posts 3,000 for r1, fetches b1n
    /// (P's coins 5,247; curve (3,033, 497,266)) and confirms (got 164,043 for 3,000); A1 sells what it holds.
    /// `n_a_limit_order_doesnt_fill_above_its_price`.
    function test_model_limit_report_open() public {
        (int256 profit, uint256 filled, uint256 back, uint256 got) = _frontRun(0);
        assertEq(profit, 2337);
        assertEq(filled, 3000);
        assertEq(back, 0);
        assertEq(got, 164_043);
    }

    function test_model_limit_report_limited() public {
        (int256 profit, uint256 filled, uint256 back,) = _frontRun(2 * FLOOR_PRICE * 1e9);
        assertEq(profit, -14);
        assertEq(filled, 0);
        assertEq(back, 3000); // still the bounty's: the confirmation that filled nothing did not happen
        assertFalse(bounties.bountyOf(0).confirmed);
    }

    function test_model_limit_report_wide() public {
        (, uint256 filled, uint256 back, uint256 got) = _frontRun(8 * FLOOR_PRICE * 1e9);
        assertEq(filled, 3000);
        assertEq(back, 0);
        assertEq(got, 164_043);
    }

    function _frontRun(uint256 limit) private returns (int256 profit, uint256 filled, uint256 back, uint256 got) {
        _nBase();
        _tickMinutes(10);
        _list(B1N, A1, R1);
        _fundUnb(A1, 12_000);
        vm.prank(A1);
        (address b1n,) = rc.launch(B1N, 3000, 0, _now(), A1);
        assertEq(IERC20(b1n).balanceOf(A1), 497_487);
        _tickMinutes(10);
        _fundUnb(P, 3000);
        vm.prank(P);
        uint256 id = bounties.post(R1, 3000, limit, uint64(_now() + 4320 minutes));
        _pay(B1N, P, A1, 1);
        assertEq(_coinsOf(b1n, P), 5247);
        (uint256 u, uint256 c) = _reserves(b1n);
        assertEq(u, 3033);
        assertEq(c, 497_266);
        uint256 coinsP = _coinsOf(b1n, P);
        vm.prank(P);
        try bounties.confirm(id, B1N, _now(), type(uint256).max) {
            back = bounties.refundableOf(id);
        } catch (bytes memory reason) {
            assertEq(bytes4(reason), CoinBounties.NothingFills.selector);
            back = bounties.bountyOf(id).amount;
        }
        filled = 3000 - back;
        got = _coinsOf(b1n, P) - coinsP + _staked(b1n, A1);
        _sellAll(A1, b1n);
        profit = int256(unb.balanceOf(A1)) - 12_000;
    }

    /// `lock_report` → { ok: true, granted: 265, before: 60, after: 1440, a1Unb: 2, a1Usdc: 100 }: L stakes b1 with an
    /// hour's exit; A1 posts a dust bounty of 2, pays one line on b1 and confirms it. In the model half the grant is
    /// staked for L with a day's delay and L's next exit waits a day (`g_a_dust_bounty_lengthens_a_listers_exit`).
    /// Here the grant goes to L's own fetch-delay lot: L's hour lot keeps its hour, and L leaves after an hour.
    function test_model_lock_report_fails_to_grief() public {
        b1 = _launch(L, B1, 300);
        _stakeAll(L, b1, 1 hours);
        _tickMinutes(10);
        _fundUnb(A1, 2);
        vm.prank(A1);
        uint256 id = bounties.post(R1, 2, 0, uint64(_now() + 4320 minutes));
        _pay(B1, A1, L, 1);
        uint256 coinsA1 = _coinsOf(b1, A1);
        assertEq(coinsA1, 17_060);
        vm.prank(A1);
        bounties.confirm(id, B1, _now(), type(uint256).max);
        ICoinStakes.Lot memory hourLot = _lot(b1, L, 1 hours);
        ICoinStakes.Lot memory dayLot = _lot(b1, L, DAY_DELAY);
        assertEq(hourLot.pending, 90_081); // untouched
        assertEq(dayLot.pending, 132); // the lister's half of 265
        assertEq(_coinsOf(b1, A1) - coinsA1, 133);
        assertEq(unb.balanceOf(A1), 0); // a1Unb 2
        assertEq(paidBy[A1], 100); // a1Usdc 100

        vm.prank(L);
        stakes.requestUnstake(b1, 1 hours, 90_081);
        _warpBy(1 hours);
        vm.prank(L);
        assertEq(stakes.withdraw(b1, 1 hours), 90_081); // an hour, not a day
    }

    /// `settle_pump_report` → { plainUsed: 14, pumpedUsed: 0, pumpedBlocked: true, listerGrant: 5, pumpCost: 161 }:
    /// P posts 3,000 for r1 with a limit of eight times the opening price; P, S and A3 pay a line each on b1; after the
    /// deadline the bounty is released by use: 14 UNB, 1,542 coins for L and 1,543 for P. A1 pumping b1 with 8,000
    /// first blocks the release and costs A1 161 (`g_a_pump_that_blocks_a_release_costs_more_than_it_denies`).
    function test_model_settle_pump_report_plain() public {
        uint256 id = _pumpSetup();
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).reserved, 14);
        assertEq(bounties.refundableOf(id), 3000 - 14);
        uint256 l0 = _coinsOf(b1, L);
        uint256 p0 = _coinsOf(b1, P);
        bounties.releaseByUse(id, B1);
        assertEq(_coinsOf(b1, L) - l0, 1542);
        assertEq(_coinsOf(b1, P) - p0, 1543);
        assertEq(bounties.refundableOf(id), 3000 - 14);
        (uint256 grant,) = rc.quoteSell(b1, 1542);
        assertEq(grant, 5); // listerGrant
    }

    /// The model's pump: A1 buys b1 with 8,000, lifting the price above the limit, so the release fills nothing. In the
    /// model the share goes back to the poster; here it stays the entry's and the release is tried again later (audit
    /// round 3 H-2), so the pump denies the lister nothing. A1 sells back, and the round trip costs it 161, as the
    /// model's test has it.
    function test_model_settle_pump_report_pumped() public {
        uint256 id = _pumpSetup();
        _buy(A1, b1, 8000);
        bounties.settle(id);
        uint256 refundable = bounties.refundableOf(id);
        vm.expectRevert(CoinBounties.NothingFills.selector);
        bounties.releaseByUse(id, B1);
        assertEq(bounties.refundableOf(id), refundable); // the share did not go back to the poster
        assertFalse(bounties.releasedFor(id, B1));
        _sellAll(A1, b1);
        uint256 pumpCost = 8000 - unb.balanceOf(A1);
        assertEq(pumpCost, 161); // pumpCost
        assertGt(pumpCost, 10 * 5);
    }

    function _pumpSetup() private returns (uint256 id) {
        _deployModelWithoutDriftBound();
        _nBase();
        _tickMinutes(10);
        _fundUnb(P, 3000);
        vm.prank(P);
        id = bounties.post(R1, 3000, 8 * FLOOR_PRICE * 1e9, uint64(_now() + 4320 minutes));
        _tickMinutes(10);
        _pay(B1, P, L, 1);
        _pay(B1, S, L, 1);
        _pay(B1, A3, L, 1);
        _tickMinutes(4321);
        assertEq(pool.reserveUnb(), 99_744);
        assertEq(pool.reserveUsdc(), 100_260);
    }

    /// Under the 1% drift bound the same minute plays out otherwise: P's fetch buys and moves b1 3.9% above the price
    /// that held before it (a model fetch is a fifth of a launch), so S's and A3's fetches in that minute park their
    /// USDC. Once the price has held for a window, anyone completes them, and both end staked as the model has them.
    function test_model_same_minute_fetches_park_under_the_drift_bound() public {
        _nBase();
        _tickMinutes(20);
        _pay(B1, P, L, 1);
        _pay(B1, S, L, 1);
        _pay(B1, A3, L, 1);
        assertEq(_coinsOf(b1, S), 0);
        assertEq(fetch.parked(b1, S), 65);
        assertEq(fetch.parked(b1, A3), 65);
        (uint256 mean, uint256 spot) = fetch.referenceOf(b1);
        assertGt(spot * 10_000, mean * 10_100);
        _tickMinutes(5);
        vm.prank(makeAddr("keeper"));
        fetch.completeBuy(b1, S);
        _tickMinutes(5); // S's completed buy moved the price in turn
        vm.prank(makeAddr("keeper"));
        fetch.completeBuy(b1, A3);
        assertEq(_coinsOf(b1, S), 15_839); // what the model's S buys in that minute
        assertEq(_coinsOf(b1, A3), 15_276);
        assertEq(unb.balanceOf(makeAddr("keeper")) + usdc.balanceOf(makeAddr("keeper")), 0);
    }

    /// `g_false_failures_move_nothing_without_report_slashing`: a rival that keeps working bodies and marks its own
    /// fetches failed moves nothing but its own flag: nobody's stake, check, flag or earnings change, and it costs the
    /// rival nothing beyond its lines.
    function test_model_false_failures_move_nothing() public {
        _nBase();
        _tickMinutes(EPOCH_MIN);
        _pay(B1, A1, L, 1);
        uint256 staked = stakes.totalStaked(b1);
        uint256 earning = stakes.earningOf(b1);
        uint256 owedL = _owedUsdc(b1, L);
        _fail(B1, A1, L);
        _fail(B1, A1, L);
        vm.prank(A1);
        stakes.reportFailed(B1);
        assertEq(stakes.totalStaked(b1), staked);
        assertEq(stakes.earningOf(b1), earning);
        assertEq(_owedUsdc(b1, L), owedL);
        (bool uPassed,) = stakes.latestPassed(B1, U);
        assertTrue(uPassed);
        assertTrue(stakes.checked(B1, L));
        (bool aPassed,) = stakes.latestPassed(B1, A1);
        assertFalse(aPassed);
        assertTrue(stakes.checked(B1, A1)); // a check never lapses (`coin.check`)
    }
}
