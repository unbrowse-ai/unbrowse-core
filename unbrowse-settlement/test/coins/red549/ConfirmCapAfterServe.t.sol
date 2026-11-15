// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {StackBase} from "../utils/StackBase.sol";
import {ICoinFetch} from "../../../src/coins/ICoins.sol";

/// @notice Red team last re-attack, PR #549 (L-5). The node now fixes a confirmation's cap at the owner's yes and sends
///         min(cap, fresh bound) on every try (`autobounty::allow`, `chain::confirm_cost`). But the yes always comes
///         after the poster's paid call on the entry, and that call's body voucher (payer, entry) reaches the body's
///         server before the body is released (`network.rs`, R7.5). The server knows the payer is the poster of an
///         open market bounty for the site, buys the coin up, then releases the body; the agent's ask, the agent's
///         "right" and the owner's dialog (at most `WAIT_SECS` = 120 s) follow, and `allow` reads the cap from the
///         pushed curve. Every later try is held to that cap, so it fills, and the server sells into it.
///         The second test is the hand path the node now points the owner to (`NEEDS_HAND`): a yes given before the
///         coin traded keeps no cap, so `bounty confirm` sends the fresh bound, which a held push already lifts.
///
///         Kept as documented known-risk scenarios (Lundy, 15 Nov): both assert what they show, that the sandwich fills
///         and the server profits. This is the no-limit (market) bounty sandwich, and it existed before this change: a
///         bounty's limit price caps it, since a confirmation never fills above the limit. Whether limits should be
///         required is an open question for the protocol owner. The node's guard against a push after the owner's yes
///         is tested in `unbrowse-node/app/src/chain/tests.rs`,
///         `a_confirm_keeps_its_cap_when_the_price_is_pushed_on_a_local_chain`.
contract ConfirmCapAfterServeTest is StackBase {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 1_000_000 ether;
    uint256 private constant FRONT = 2_000_000 ether;
    /// The node's `TRADE_SLIPPAGE_BPS` and `TRADE_DEADLINE` (`chain/coins.rs`).
    uint256 private constant SLIPPAGE_BPS = 100;
    uint256 private constant TRADE_DEADLINE = 600;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    /// The body's server: it sees the poster's voucher for `E` before it releases the body.
    address private mallory = makeAddr("server");

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        settlement.setFetch(ICoinFetch(address(fetch)));
        _list(E, lister, SITE);
    }

    /// `chain::bounty_confirm_cap` / `max_cost`: the bound the node reads from the curve now, None while it can't.
    function _nodeCap(address coin) private view returns (uint256) {
        if (coin == address(0) || rc.snipeTaxBps(coin) != 0) return 0;
        (uint256 quoted,,,) = rc.quoteBuy(coin, AMOUNT);
        return Math.mulDiv(AMOUNT, 1e18, quoted * (10_000 - SLIPPAGE_BPS) / 10_000, Math.Rounding.Ceil);
    }

    /// Known risk: a push made before the owner's yes is in the cap the node keeps, so the market confirmation fills and
    /// the server's sale pays.
    function test_known_risk_a_push_before_the_owners_yes_is_in_the_kept_cap_and_the_sandwich_fills() public {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days)); // a market bounty, the node's default
        address coin = _launch(lister, E, 1 ether);
        _warpBy(fetch.WINDOW() + 1); // the coin trades and is steady

        // The poster's agent makes its paid call on E (`line_due`). The server holds the voucher and buys first.
        _buy(mallory, coin, FRONT);
        _warpBy(12);
        // The body goes out, the reply asks the agent, the agent says right, the owner allows it: `allow` keeps a cap.
        _warpBy(60);
        uint256 cap = _nodeCap(coin);
        assertGt(cap, 0, "the node keeps a cap: the coin trades past its snipe window");

        // The server holds. The poster's line is claimed later (at the epoch's end, or early), then the node's pass.
        _warpBy(1 hours);
        _pay(E, poster, mallory, 1);
        _warpBy(300);
        uint256 most = Math.min(cap, _nodeCap(coin)); // `confirm_cost`
        vm.prank(poster);
        bounties.confirm(id, E, _now() + TRADE_DEADLINE, most);
        assertTrue(bounties.bountyOf(id).confirmed, "the kept cap includes the push: the confirmation fills");

        uint256 back = _sellAll(mallory, coin);
        emit log_named_decimal_uint("server's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertGt(back, FRONT, "the server profits: only a limit price caps a market bounty's sandwich");
    }

    /// Known risk: a yes before the coin keeps no cap, and the hand confirm the node points to fills at a held push.
    function test_known_risk_a_yes_before_the_coin_leaves_a_hand_confirm_that_fills_at_a_held_push() public {
        _fundUnb(poster, AMOUNT);
        vm.prank(poster);
        uint256 id = bounties.post(SITE, AMOUNT, 0, uint64(_now() + 3 days));
        // The poster's paid call reaches the server while E has no coin; the owner's yes keeps no cap (policy 1b).
        assertEq(_nodeCap(rc.coinOf(E)), 0, "no coin: no cap kept");
        _warpBy(1);
        _pay(E, poster, mallory, 1);
        // The lister launches; the server buys up and holds; the node tells the owner it needs a hand confirm.
        address coin = _launch(lister, E, 1 ether);
        _warpBy(rc.SNIPE_WINDOW() + 1);
        _buy(mallory, coin, FRONT);
        _warpBy(1 hours);

        // The owner's `bounty confirm`: no kept cap, so the fresh bound (`confirm_cost(None, fresh)`).
        uint256 fresh = _nodeCap(coin); // read first: an argument's call would spend the prank
        vm.prank(poster);
        bounties.confirm(id, E, _now() + TRADE_DEADLINE, fresh);
        assertTrue(bounties.bountyOf(id).confirmed, "the hand confirm fills at the held push");

        uint256 back = _sellAll(mallory, coin);
        emit log_named_decimal_uint("server's profit, UNB", back > FRONT ? back - FRONT : 0, 18);
        assertGt(back, FRONT, "the server profits: only a limit price caps a market bounty's sandwich");
    }
}
