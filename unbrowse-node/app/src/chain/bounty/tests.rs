use super::*;

/// A bounty stake is a whole number of 1,000 UNB: anything else is refused before it is signed, saying so.
#[test]
fn a_bounty_stake_is_whole_thousands_of_unb() {
    assert_eq!(bounty_units(1_000.0), Ok(unb_units(1_000.0)));
    assert_eq!(bounty_units(20_000.0), Ok(unb_units(20_000.0)));
    for bad in [0.0, -1_000.0, 1_500.0, 999.0, 1_000.5, f64::NAN, f64::INFINITY] {
        let e = bounty_units(bad).unwrap_err();
        assert!(e.contains("whole number of 1,000 UNB"), "{bad}: {e}");
    }
}

/// The node's bindings send what the contract has: each function the node calls is in the artifact's selectors, and
/// the old approval step (`release`, `releaseFor`) is gone.
#[test]
fn the_calls_are_the_contracts() {
    use alloy::sol_types::SolCall;
    let artifact: serde_json::Value = serde_json::from_str(include_str!("../../../contracts/Bounties.json")).unwrap();
    let ids = artifact["methodIdentifiers"].as_object().unwrap();
    for (sig, sel) in [
        (Bounties::postCall::SIGNATURE, Bounties::postCall::SELECTOR),
        (Bounties::reportCall::SIGNATURE, Bounties::reportCall::SELECTOR),
        (Bounties::declineCall::SIGNATURE, Bounties::declineCall::SELECTOR),
        (Bounties::declineThroughCall::SIGNATURE, Bounties::declineThroughCall::SELECTOR),
        (Bounties::requestWithdrawCall::SIGNATURE, Bounties::requestWithdrawCall::SELECTOR),
        (Bounties::withdrawCall::SIGNATURE, Bounties::withdrawCall::SELECTOR),
        (Bounties::bountyOfCall::SIGNATURE, Bounties::bountyOfCall::SELECTOR),
        (Bounties::reportOfCall::SIGNATURE, Bounties::reportOfCall::SELECTOR),
        (Bounties::statusOfCall::SIGNATURE, Bounties::statusOfCall::SELECTOR),
        (Bounties::burnSilentCall::SIGNATURE, Bounties::burnSilentCall::SELECTOR),
    ] {
        assert_eq!(ids.get(sig).and_then(|v| v.as_str()), Some(hex::encode(sel).as_str()), "{sig}");
    }
    assert_eq!(Bounties::reportCall::SIGNATURE, "report(uint256,bytes32)");
    assert_eq!(Bounties::declineCall::SIGNATURE, "decline(uint256)");
    assert!(ids.keys().all(|k| !k.starts_with("release")), "no separate approval step: {ids:?}");
    assert_eq!(artifact["methodIdentifiers"]["UNIT()"], "9d8e2177");
}

/// The node packs a naming as `Bounties.naming` does: the stake in the high 128 bits, the report in the low.
#[test]
fn a_naming_packs_the_stake_and_the_report() {
    assert_eq!(naming(3, 7), (U256::from(3u64) << 128) + U256::from(7u64));
    assert_eq!(naming(0, 0), U256::ZERO);
    assert_eq!(naming(u64::MAX, u64::MAX) >> 128, U256::from(u64::MAX));
}

/// A post's calldata carries the intent's text and the units of UNB, nothing else.
#[test]
fn a_post_sends_the_intent_and_its_units() {
    use alloy::sol_types::SolCall;
    let call = Bounties::postCall { text: "index facebook".into(), amount: bounty_units(2_000.0).unwrap() };
    let data = call.abi_encode();
    assert_eq!(&data[..4], Bounties::postCall::SELECTOR.as_slice());
    let back = Bounties::postCall::abi_decode(&data).unwrap();
    assert_eq!((back.text.as_str(), back.amount), ("index facebook", U256::from(2_000u64) * U256::from(10u64).pow(U256::from(18u64))));
}

#[test]
fn a_withdrawal_waits_then_answers_every_report_before_the_ask() {
    assert_eq!(withdraw_state(true, 0, 5, false), "none");
    assert_eq!(withdraw_state(true, 40, 39, false), "waiting");
    assert_eq!(withdraw_state(true, 40, 40, true), "blocked");
    assert_eq!(withdraw_state(true, 40, 41, false), "ready");
    assert_eq!(withdraw_state(false, 40, 41, false), "closed");
    let stake = |exit_at: u64, asked_at: u64, first_n: u64, through: u64| Bounties::Bounty {
        poster: Address::ZERO,
        state: 1,
        since: 0,
        exitAt: exit_at,
        askedAt: asked_at,
        count: 2,
        firstN: first_n,
        through,
        intent: FixedBytes::ZERO,
        amount: U256::ZERO,
        entry: FixedBytes::ZERO,
        route: FixedBytes::ZERO,
        builder: Address::ZERO,
        brk: U256::ZERO,
        proverPaid: false,
        fund: U256::ZERO,
    };
    assert!(!withdraw_blocked(&stake(0, 0, 1, 0)), "none asked");
    assert!(!withdraw_blocked(&stake(40, 0, 1, 0)), "no report before the ask");
    assert!(withdraw_blocked(&stake(40, 2, 1, 1)), "report 2 filed before the ask, not batch-declined");
    assert!(!withdraw_blocked(&stake(40, 2, 1, 2)), "one batch decline answers them all");
    assert!(!withdraw_blocked(&stake(40, 2, 3, 0)), "every report before the ask is void by a reopen");
}

fn report(id: u64, at: u64, status: &str, late: bool) -> BountyReport {
    BountyReport { id, entry: String::new(), builder: String::new(), at, respond_by: at + RESPOND_WINDOW, status: status.into(), late }
}

/// The silence deadline is the earliest answer still owed: answered, void and late reports owe none.
#[test]
fn the_silence_deadline_is_the_first_answer_owed() {
    assert_eq!(silence_deadline(&[]), None);
    assert_eq!(silence_deadline(&[report(1, 3, "void", false), report(2, 7, "declined", false), report(3, 2, "live", true)]), None);
    assert_eq!(silence_deadline(&[report(2, 9, "live", false), report(3, 4, "live", false), report(4, 1, "answered", false)]), Some(4 + RESPOND_WINDOW));
}

/// A poster's record counts the reports it declined against those it answered either way; void and live ones
/// count for nothing (R8.32).
#[test]
fn a_posters_record_counts_its_answers() {
    let (p, q) = (Address::repeat_byte(1), Address::repeat_byte(2));
    let stake = |id: u64, poster: Address| Stake { id, poster, state: 1, intent: FixedBytes::ZERO, text: String::new(), since: 0, exit_at: 0, asked_at: 0, amount: 1_000.0 };
    let rep = |rid: u64, id: u64, status: u8| Rep { rid, id, entry: FixedBytes::ZERO, builder: Address::ZERO, at: 0, n: rid, status };
    let board = Board {
        epoch: 0,
        me: p,
        stakes: vec![stake(1, p), stake(2, q)],
        reports: vec![rep(1, 1, REPORT_DECLINED), rep(2, 1, REPORT_DECLINED), rep(3, 1, REPORT_RELEASED), rep(4, 1, REPORT_VOID), rep(5, 1, REPORT_LIVE), rep(6, 2, REPORT_CALLED)],
    };
    let r = board.records();
    assert_eq!(r[&p], (2, 3));
    assert_eq!(r[&q], (0, 1));
    assert_eq!(board.unanswered(&board.stakes[0]).map(|r| r.rid).collect::<Vec<_>>(), vec![5]);
}
