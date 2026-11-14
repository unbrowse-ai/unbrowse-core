// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {QuintCoinsReplay} from "./QuintCoinsReplay.sol";
import {QuintFixtures} from "./utils/QuintFixtures.sol";

/// @notice One test per trace fixture (`spec/coins/traces.sh`): the Quint model's run replayed against the real
///         contracts, compared after every step (`QuintCoinsReplay`). Each test states how far its trace replays and
///         which named departures it needs; anything else fails.
/// @notice The replay can fail: the same trace with one number of the model's changed (A1's opening UNB, 12,000 made
///         12,001 in every step) stops at the first step, naming the field and both numbers.
contract QuintReplayFailsOnAWrongNumberTest is QuintCoinsReplay {
    function test_the_replay_fails_on_a_number_the_contracts_do_not_hold() public {
        string memory wrong = vm.replace(QuintFixtures.stake_week(), "[1,0,0,0,12000,", "[1,0,0,0,12001,");
        vm.expectRevert(bytes("step 0 (init  ): UNB of 0 / 0 / 0 (code 1) model 12001, contracts 12000"));
        this.run(wrong);
    }

    function run(string memory json) external {
        replay(json);
    }
}

abstract contract QuintTrace is QuintCoinsReplay {
    function _check(string memory json, uint256 wantSteps, string memory wantStop, string[] memory wantDepartures)
        internal
    {
        uint256 ran = replay(json);
        emit log_named_uint("steps replayed", ran);
        emit log_named_uint("rows compared", compared);
        emit log_named_string("stopped by", stoppedBy);
        string[] memory used = departuresUsed();
        for (uint256 i; i < used.length; ++i) {
            emit log_named_string("departure", used[i]);
            uint256 most = largestUnder[keccak256(bytes(used[i]))];
            if (most > 0) emit log_named_uint(string.concat("  largest difference it covered"), most);
        }
        assertEq(ran, wantSteps, "steps replayed");
        assertEq(stoppedBy, wantStop, "stopped by");
        assertEq(used.length, wantDepartures.length, "how many departures");
        for (uint256 i; i < used.length; ++i) {
            assertEq(used[i], wantDepartures[i], "departure");
        }
    }
}

/// @notice `bounty_buys_trading` (30 steps, replayed to step 29): feedback, tick, pick, transfer, post, pay, swap,
///         falseFail, list, launch, buy, approve. It stops at the model's approve, which buys inside the coin's snipe
///         window; the contracts' confirm waits it out.
contract QuintTraceBountyBuysTradingTest is QuintTrace {
    function test_replay_bounty_buys_trading() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_CONFIRM_SNIPE;
        _check(QuintFixtures.bounty_buys_trading(), 29, string.concat(D_CONFIRM_SNIPE, " at step 29"), d);
    }
}

/// @notice `bounty_launch` (18 steps, replayed to step 17): pick, tick, list, post, pay, feedback, qualify, swap,
///         approve. The model's approve launches the coin; the contracts' confirm refuses an entry with no coin.
contract QuintTraceBountyLaunchTest is QuintTrace {
    function test_replay_bounty_launch() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_NO_COIN;
        _check(QuintFixtures.bounty_launch(), 17, string.concat(D_NO_COIN, " at step 17"), d);
    }
}

/// @notice `bounty_refunded` (30 steps, replayed to the end): post, tick, falseFail, pick, feedback, swap, transfer,
///         list, pay, scheduleBreak, launch, sell, settle.
contract QuintTraceBountyRefundedTest is QuintTrace {
    function test_replay_bounty_refunded() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.bounty_refunded(), 30, "", d);
    }
}

/// @notice `bounty_released_by_use` (27 steps, replayed to step 26): pick, feedback, post, pay, tick, list, transfer,
///         seed, equivocate, swap, falseFail, scheduleBreak, settle. It stops at the model's settle, whose release
///         launches an entry's coin; the contracts give that entry's share to the poster.
contract QuintTraceBountyReleasedByUseTest is QuintTrace {
    function test_replay_bounty_released_by_use() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_NO_COIN;
        _check(QuintFixtures.bounty_released_by_use(), 26, string.concat(D_NO_COIN, " at step 26"), d);
    }
}

/// @notice `dust_bounty_exit` (26 steps, replayed to the end): feedback, tick, list, pick, launch, stake, pay, post,
///         falseFail, qualify, approve.
contract QuintTraceDustBountyExitTest is QuintTrace {
    function test_replay_dust_bounty_exit() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_FETCH_PARKS;
        _check(QuintFixtures.dust_bounty_exit(), 26, "", d);
    }
}

/// @notice `failed_paid_call` (8 steps, replayed to the end): launch, pick, stake, scheduleBreak, break, tick, pay.
contract QuintTraceFailedPaidCallTest is QuintTrace {
    function test_replay_failed_paid_call() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.failed_paid_call(), 8, "", d);
    }
}

/// @notice `fetch_pays_and_buys` (25 steps, replayed to the end): tick, seed, list, pick, launch, stake, swap, unstake,
///         post, buy, falseFail, pay.
contract QuintTraceFetchPaysAndBuysTest is QuintTrace {
    function test_replay_fetch_pays_and_buys() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.fetch_pays_and_buys(), 25, "", d);
    }
}

/// @notice `finding_posting_second` (19 steps, replayed to the end): scheduleBreak, feedback, post, transfer, swap,
///         seed, pick, tick, launch, settle.
/// @dev Its bounty is posted at minute 0 (step 3) and a counting line on its site is claimed later in that minute (step
///      9): the contracts count it for release by use, as the model does, since lines and posts are ordered within a
///      second (audit round 2 L-1). The trace used to stop there, the contracts skipping the line.
contract QuintTraceFindingPostingSecondTest is QuintTrace {
    function test_replay_finding_posting_second() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.finding_posting_second(), 19, "", d);
    }
}

/// @notice `finding_same_minute_use` (15 steps, stops at step 14): transfer, tick, pay, break, swap, launch, feedback,
///         pick, post, settle.
/// @dev The model's finding: a line claimed at minute 60 (step 3), before the bounty posted in that minute (step 10),
///      counts for the model's release by use; the contracts count only lines after the post.
contract QuintTraceFindingSameMinuteUseTest is QuintTrace {
    function test_replay_finding_same_minute_use() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = F_SAME_MINUTE_USE;
        _check(
            QuintFixtures.finding_same_minute_use(),
            14,
            "FINDING (model): a line made before the post, in its minute, counts at step 14 (UNB spent: model 2, contracts 0; USDC counted: model 100, contracts 0)",
            d
        );
    }
}

/// @notice `holder_claims` (29 steps, replayed to the end): seed, launch, tick, feedback, stake, swap, unstake, list,
///         buy, post, scheduleBreak, pick, sell, claim.
contract QuintTraceHolderClaimsTest is QuintTrace {
    function test_replay_holder_claims() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_FETCH_PARKS;
        d[2] = D_RUNNING_SUM;
        _check(QuintFixtures.holder_claims(), 29, "", d);
    }
}

/// @notice `limit_not_filled` (26 steps, replayed to step 22): seed, tick, scheduleBreak, swap, post, pick, list, pay,
///         equivocate, transfer, approve, settle. It stops at the model's approve, which launches the coin; the
///         contracts' confirm refuses an entry with no coin, so the last settle (audit round 3 H-2) is not reached.
contract QuintTraceLimitNotFilledTest is QuintTrace {
    function test_replay_limit_not_filled() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_NO_COIN;
        _check(QuintFixtures.limit_not_filled(), 22, string.concat(D_NO_COIN, " at step 22"), d);
    }
}

/// @notice `random_1` (31 steps, replayed to the end): break, swap, scheduleBreak, tick, post, feedback, launch,
///         settle, buy, transfer, pay, seed, stake, list.
contract QuintTraceRandom1Test is QuintTrace {
    function test_replay_random_1() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.random_1(), 31, "", d);
    }
}

/// @notice `random_2` (31 steps, replayed to step 17): scheduleBreak, feedback, pick, tick, seed, pay, post, transfer,
///         approve, swap, list, buy, stake, unstake, equivocate. It stops at the model's approve, which launches the
///         coin; the contracts' confirm refuses an entry with no coin.
contract QuintTraceRandom2Test is QuintTrace {
    function test_replay_random_2() public {
        string[] memory d = new string[](3);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        d[2] = D_NO_COIN;
        _check(QuintFixtures.random_2(), 17, string.concat(D_NO_COIN, " at step 17"), d);
    }
}

/// @notice `snipe_then_sale` (21 steps, replayed to the end): post, tick, feedback, list, pick, break, scheduleBreak,
///         launch, transfer, buy, pay, sell.
contract QuintTraceSnipeThenSaleTest is QuintTrace {
    function test_replay_snipe_then_sale() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.snipe_then_sale(), 21, "", d);
    }
}

/// @notice `stake_day` (19 steps, replayed to the end): break, feedback, tick, pick, launch, list, swap, transfer,
///         stake.
contract QuintTraceStakeDayTest is QuintTrace {
    function test_replay_stake_day() public {
        string[] memory d = new string[](1);
        d[0] = D_LATEST_PASSED;
        _check(QuintFixtures.stake_day(), 19, "", d);
    }
}

/// @notice `stake_hour` (25 steps, replayed to the end): scheduleBreak, pick, list, launch, pay, post, tick, buy, swap,
///         stake, transfer, falseFail.
contract QuintTraceStakeHourTest is QuintTrace {
    function test_replay_stake_hour() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.stake_hour(), 25, "", d);
    }
}

/// @notice `stake_week` (9 steps, replayed to the end): feedback, break, tick, pick, launch, stake.
contract QuintTraceStakeWeekTest is QuintTrace {
    function test_replay_stake_week() public {
        string[] memory d = new string[](1);
        d[0] = D_LATEST_PASSED;
        _check(QuintFixtures.stake_week(), 9, "", d);
    }
}

/// @notice `unstake_withdrawn` (22 steps, replayed to the end): feedback, launch, buy, transfer, stake, tick, list,
///         unstake, post, pick, sell, break, swap, pay, withdraw.
contract QuintTraceUnstakeWithdrawnTest is QuintTrace {
    function test_replay_unstake_withdrawn() public {
        string[] memory d = new string[](2);
        d[0] = D_LATEST_PASSED;
        d[1] = D_PULL;
        _check(QuintFixtures.unstake_withdrawn(), 22, "", d);
    }
}
