// -*- mode: Bluespec; -*-
/**
 * Reachability witnesses for the current design: each "invariant" here says some state is never reached, and every one
 * should be violated. A witness that holds means the model can't reach that path, so the invariants that guard it pass
 * for nothing. Run each with `quint run --main=witnesses --invariant=<name>` and expect a violation.
 */
module witnesses {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false,
    BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false,
    BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false,
    BUG_LISTING_WAITS_ON_POSTER = false
  ).* from "./settlement"

  /// A claim that shows e1's listing and credits it.
  val never_a_claim_shows_the_listing = not(last.kind == "claim" and last.ok)
  /// A cash-out that moves vested money (14 epochs after a claim).
  val never_a_cash_out_pays = not(last.kind == "cashOut" and last.ok)
  /// A withdrawal after some line was claimed.
  val never_a_withdrawal_after_a_claim = not(last.kind == "withdraw" and last.n > 0 and chain.spent.size() > 0)
  /// A top-up that deposits while a withdrawal is pending.
  val never_a_top_up_under_a_pending_withdrawal =
    not(last.kind == "topUp" and last.ok and chain.accounts.get("N").pending > 0)
  /// A refusal whose line has since been paid (what the lift is for).
  val never_a_refused_payer_whose_line_is_paid =
    not(server.refusals.keys().exists(p => server.refusals.get(p).line >= 0 and chain.spent.contains(server.refusals.get(p).line)))
  /// A payer move that waits for the next epoch because the stream has begun.
  val never_a_payer_move_waits = not(last.kind == "movePayer" and last.n > chain.epoch)
  /// The owner's wallet sending a delist the node asked of it.
  val never_the_wallet_delists = not(last.kind == "delist" and last.who == "W")
  /// The node's pass delisting again an entry a claim brought back live.
  val never_the_pass_delists_again = not(last.kind == "nodePass" and last.who == "N")
  /// The node's pass posting its own root after the poster went.
  val never_the_node_posts_its_own_root = not(last.kind == "nodePass" and last.ok)
  /// The route unmarked after its credit moved to another contributor.
  val never_a_moved_credit_unmarks_the_route =
    not(chain.entries.get("e1").contributor == "C" and not(node.localLive) and node.signed)
  /// A line on a delisted entry claimed (lines already signed stay claimable).
  val never_a_delisted_entry_is_paid =
    not(last.kind == "claim" and last.entry == "e1" and not(chain.entries.get("e1").live))
}
