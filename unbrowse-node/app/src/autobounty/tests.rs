use super::*;

const ME: Address = Address::repeat_byte(0xee);
const OTHER: Address = Address::repeat_byte(0x0a);

fn stake(id: u64, poster: Address, intent: u8, text: &str) -> Stake {
    Stake { id, poster, state: 1, intent: FixedBytes::repeat_byte(intent), text: text.into(), since: 1, exit_at: 0, asked_at: 0, amount: 1_000.0 }
}

fn rep(rid: u64, id: u64, builder: Address, at: u64, n: u64) -> Rep {
    Rep { rid, id, entry: FixedBytes::repeat_byte(0x50 + rid as u8), builder, at, n, status: chain::REPORT_LIVE }
}

fn board(epoch: u64, stakes: Vec<Stake>, reports: Vec<Rep>) -> Board {
    Board { epoch, me: ME, stakes, reports }
}

fn listed_on(site: &str) -> Vec<Listed> {
    vec![Listed { id: "route-items".into(), site: site.into(), entry: FixedBytes::repeat_byte(0x77) }]
}

fn said(does: bool) -> Said {
    Said { does, by: "agent".into(), at: 1 }
}

fn naming(id: u64, rid: u64, line: Option<(u32, u64, u64)>) -> Naming {
    Naming { bounty: id, report: rid, entry: FixedBytes::repeat_byte(0x50 + rid as u8), line, by: "agent".into(), at: 1 }
}

/// A poster is skipped only with at least 3 declines that are at least 0.8 of what it answered (R8.32), at each edge.
#[test]
fn a_poster_whose_record_is_mostly_declines_is_skipped_at_its_boundaries() {
    assert!(!skips(0, 0), "a poster with no record");
    assert!(!skips(2, 2), "two declines, all it answered: too few to judge by");
    assert!(skips(3, 3), "three declines of three");
    assert!(!skips(3, 4), "three of four is 0.75, under 0.8");
    assert!(skips(4, 5), "four of five is 0.8 exactly");
    assert!(!skips(4, 6));
    assert!(skips(8, 10));
}

/// A report's window: nothing until `answer_lead` epochs are left, then the agent is told, and at the last epoch (or
/// past it, for a node that was away) the node declines (R8.34).
#[test]
fn a_report_is_told_with_the_lead_left_and_declined_at_its_last_epoch() {
    let by = 40;
    assert_eq!(due(30, by, 3), Due::Nothing);
    assert_eq!(due(36, by, 3), Due::Nothing);
    assert_eq!(due(37, by, 3), Due::Tell { left: 3 });
    assert_eq!(due(39, by, 3), Due::Tell { left: 1 });
    assert_eq!(due(40, by, 3), Due::Decline);
    assert_eq!(due(41, by, 3), Due::Decline);
}

/// An intent names a site by its registrable domain or that domain's own name, as a word, never as part of one.
#[test]
fn an_intent_names_a_site_by_its_domain_or_its_name() {
    assert!(names_site("index facebook", "www.facebook.com"));
    assert!(names_site("Index Facebook posts!", "facebook.com"));
    assert!(names_site("search stories on hn.algolia.com", "algolia.com"));
    assert!(names_site("get https://www.example.co.uk/flights fares", "shop.example.co.uk"));
    assert!(!names_site("index facebookgroups", "facebook.com"), "a word that only starts with the name");
    assert!(!names_site("index twitter", "facebook.com"));
    assert!(!names_site("index facebook", "127.0.0.1"));
}

/// A builder's node asks its agent about each open intent naming a listed route's site, reports on its yes, and is
/// silent on its no, on its owner's own stakes, and on posters whose record is mostly declines (R8.32).
#[test]
fn a_listed_route_is_put_to_the_agent_and_reported_on_its_yes() {
    let routes = listed_on("www.example.com");
    let b = board(5, vec![stake(1, OTHER, 1, "index example listings")], vec![]);
    let p = plan(&b, &routes, &Memory::default(), true, 3);
    assert_eq!(p.judge.len(), 1);
    assert_eq!((p.judge[0].route_id.as_str(), p.judge[0].intent.as_str(), p.judge[0].open_unb), ("route-items", "index example listings", 1_000.0));
    assert!(p.report.is_empty(), "nothing is reported before the agent says so");

    let key = route_key("route-items", &FixedBytes::repeat_byte(1));
    let mut m = Memory::default();
    m.routes.insert(key.clone(), said(true));
    let p = plan(&b, &routes, &m, true, 3);
    assert_eq!(p.report, vec![(1, FixedBytes::repeat_byte(0x77), "route-items".to_string())]);
    assert!(p.judge.is_empty());

    m.routes.insert(key, said(false));
    assert_eq!(plan(&b, &routes, &m, true, 3), Plan::default(), "a no is kept: never asked again, never reported");

    // Another site's route, and the owner's own stake, are never asked about.
    assert_eq!(plan(&b, &listed_on("other.example"), &Memory::default(), true, 3), Plan::default());
    let own = board(5, vec![stake(1, ME, 1, "index example listings")], vec![]);
    assert!(plan(&own, &routes, &Memory::default(), true, 3).judge.is_empty());
}

/// An intent whose open stakes all belong to posters with mostly declines isn't reported, nor asked about; a stake
/// from a poster with a fair record on it is reported, and only that one (R8.32).
#[test]
fn an_intent_held_only_by_decliners_goes_unreported() {
    let routes = listed_on("example.com");
    // Stake 9 is the decliner's record: three reports, all declined.
    let mut record = vec![rep(1, 9, OTHER, 1, 1), rep(2, 9, OTHER, 1, 2), rep(3, 9, OTHER, 1, 3)];
    for r in &mut record {
        r.status = chain::REPORT_DECLINED;
    }
    let closed = Stake { state: 3, ..stake(9, OTHER, 9, "old") };
    let b = board(5, vec![closed.clone(), stake(1, OTHER, 1, "index example")], record.clone());
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    assert_eq!(plan(&b, &routes, &m, true, 3), Plan::default());
    assert_eq!(plan(&b, &routes, &Memory::default(), true, 3), Plan::default());
    // The same decliner with a release on its record, bringing its share under 0.8, is reported again.
    let mut released = record.clone();
    released.push(Rep { status: chain::REPORT_RELEASED, ..rep(4, 9, OTHER, 1, 4) });
    let b2 = board(5, vec![closed.clone(), stake(1, OTHER, 1, "index example")], released);
    assert_eq!(plan(&b2, &routes, &m, true, 3).report.len(), 1, "3 declines of 4 answered");
    // A fair poster's stake on the same intent is reported; the decliner's isn't.
    let fair = board(5, vec![closed, stake(1, OTHER, 1, "index example"), stake(2, Address::repeat_byte(0x0b), 1, "index example")], record);
    let p = plan(&fair, &routes, &m, true, 3);
    assert_eq!(p.report.iter().map(|r| r.0).collect::<Vec<_>>(), vec![2]);
    let p = plan(&fair, &routes, &Memory::default(), true, 3);
    assert_eq!(p.judge[0].open_unb, 1_000.0, "only the fair poster's stake counts as open");
}

/// A report is filed against each open stake on the intent, one each; a stake this builder holds a live report on isn't
/// reported again until that one is answered (R8.4).
#[test]
fn each_stake_is_reported_once_while_its_report_is_live() {
    let routes = listed_on("example.com");
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    let two = vec![stake(1, OTHER, 1, "index example"), stake(2, Address::repeat_byte(0x0b), 1, "index example")];
    let p = plan(&board(9, two.clone(), vec![]), &routes, &m, true, 3);
    assert_eq!(p.report.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2], "one report on each stake");
    let live = board(9, two.clone(), vec![rep(1, 1, ME, 5, 1)]);
    assert_eq!(plan(&live, &routes, &m, true, 3).report.iter().map(|r| r.0).collect::<Vec<_>>(), vec![2]);
    let mut declined = rep(1, 1, ME, 5, 1);
    declined.status = chain::REPORT_DECLINED;
    let answered = board(9, two, vec![declined]);
    assert_eq!(plan(&answered, &routes, &m, true, 3).report.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2], "a declined report frees the stake");
}

/// The poster's node asks about each live report, declines one its agent refused (that one alone), tells what is owed
/// with the lead left, and at a window's end declines what is due in one batch (R8.33, R8.34).
#[test]
fn a_posters_reports_are_asked_refused_or_declined_at_the_end() {
    let s = stake(4, ME, 2, "index example");
    let reports = vec![rep(1, 4, OTHER, 10, 1), rep(2, 4, Address::repeat_byte(0x0b), 12, 2)];
    let b = |epoch| board(epoch, vec![s.clone()], reports.clone());
    let none = Memory::default();
    let p = plan(&b(20), &[], &none, true, 3);
    assert_eq!(p.release_asks.iter().map(|a| (a.bounty, a.report)).collect::<Vec<_>>(), vec![(4, 1), (4, 2)]);
    assert!(p.owed.is_empty() && p.decline.is_empty() && p.refuse.is_empty() && p.claim.is_empty());

    // Three epochs left on report 1: owed.
    let p = plan(&b(37), &[], &none, true, 3);
    assert_eq!(p.owed.iter().map(|o| (o.report, o.epochs_left, o.answer_by)).collect::<Vec<_>>(), vec![(1, 3, 40)]);
    assert!(p.decline.is_empty());

    // Its last epoch: declined in a batch through it, the later one still asked and now owed.
    let p = plan(&b(40), &[], &none, true, 3);
    assert_eq!(p.decline, vec![Decline { id: 4, through: 1, approved: vec![] }]);
    assert_eq!(p.release_asks.iter().map(|a| a.report).collect::<Vec<_>>(), vec![2]);
    assert_eq!(p.owed.iter().map(|o| (o.report, o.epochs_left)).collect::<Vec<_>>(), vec![(2, 2)]);

    // A no declines that report alone, whichever it is; a yes is a naming, and is asked no more.
    let mut m = Memory::default();
    m.reports.insert(report_key(4, 2), said(false));
    m.reports.insert(report_key(4, 1), said(true));
    m.named.insert(report_key(4, 1), naming(4, 1, None));
    let p = plan(&b(20), &[], &m, true, 3);
    assert_eq!(p.refuse, vec![(4, 2)]);
    assert!(p.release_asks.is_empty() && p.decline.is_empty());
    assert!(p.claim.is_empty(), "nothing to claim until a call carries the naming");

    // At the window's end a naming whose call wasn't claimed is declined with the rest, and said so.
    let p = plan(&b(40), &[], &m, true, 3);
    assert_eq!(p.decline, vec![Decline { id: 4, through: 1, approved: vec![1] }]);

    // A declined report owes nothing.
    let mut declined = reports.clone();
    for r in &mut declined {
        r.status = chain::REPORT_DECLINED;
    }
    assert_eq!(plan(&board(40, vec![s.clone()], declined), &[], &none, true, 3), Plan::default());
}

/// A report filed after the poster asked to withdraw can't burn the stake (R8.6): it is asked about, but never owed
/// nor declined at its window's end.
#[test]
fn a_late_report_is_never_declined_for_silence() {
    let s = Stake { exit_at: 60, asked_at: 1, ..stake(4, ME, 2, "index example") };
    let b = board(40, vec![s], vec![rep(2, 4, OTHER, 10, 2)]);
    let p = plan(&b, &[], &Memory::default(), true, 3);
    assert!(p.decline.is_empty() && p.owed.is_empty());
    assert_eq!(p.release_asks.len(), 1);
}

/// A naming whose line is written is claimed at once while its stake is open and its report live, and forgotten once
/// either isn't.
#[test]
fn a_named_line_is_claimed_then_forgotten() {
    let s = stake(4, ME, 2, "index example");
    let mut m = Memory::default();
    m.named.insert(report_key(4, 1), naming(4, 1, Some((0, 9, 3))));
    let p = plan(&board(10, vec![s.clone()], vec![rep(1, 4, OTHER, 9, 1)]), &[], &m, true, 3);
    assert_eq!((p.claim.clone(), p.forget.clone()), (vec![(4, 1)], vec![]));
    let mut released = rep(1, 4, OTHER, 9, 1);
    released.status = chain::REPORT_RELEASED;
    let done = board(10, vec![Stake { state: 2, ..s }], vec![released]);
    let p = plan(&done, &[], &m, true, 3);
    assert_eq!((p.claim, p.forget), (vec![], vec![(4, 1)]));
}

/// The owner's word is carried by the next passed line its own wallet pays to the reported entry, once: never by a line
/// another payer signs, and never to another entry (R8.26).
#[test]
fn a_naming_rides_the_owners_next_line_to_its_entry() {
    let _home = store::scratch_home("autobounty-naming");
    let entry = FixedBytes::repeat_byte(0x51);
    approve(ME, 4, 1, entry, "owner").unwrap();
    assert_eq!(naming_for(ME, OTHER, entry), None, "another payer's line is no named call of the poster's");
    assert_eq!(naming_for(ME, ME, FixedBytes::repeat_byte(0x52)), None, "a line to another entry names nothing");
    assert_eq!(naming_for(ME, ME, entry), Some([4, 1]));
    assert!(wants_named_call(ME, entry));
    edit(ME, |m| m.named.get_mut("4:1").unwrap().line = Some((0, 3, 7))).unwrap();
    assert_eq!(naming_for(ME, ME, entry), None, "a written line carries it; the next names nothing more");
    approve(ME, 4, 1, entry, "owner").unwrap();
    assert_eq!(naming_for(ME, ME, entry), Some([4, 1]), "the word given again names the next line");
}

/// Switched off, the node asks nothing and does nothing, whatever the board and whatever the agent said (R8.35): all it
/// keeps is what it tells the owner.
#[test]
fn switched_off_the_node_asks_and_does_nothing() {
    let routes = listed_on("example.com");
    let b = board(40, vec![stake(1, OTHER, 1, "index example"), stake(4, ME, 2, "index example")], vec![rep(1, 4, OTHER, 10, 1)]);
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    m.reports.insert(report_key(4, 1), said(true));
    assert_ne!(plan(&b, &routes, &m, true, 3), Plan::default(), "on, there is work");
    for memory in [&m, &Memory::default()] {
        assert_eq!(Plan { owed: vec![], ..plan(&b, &routes, memory, false, 3) }, Plan::default());
    }
}

/// With the steps off, the default, nothing answers a report for the owner, and 30 epochs of silence let anyone burn the
/// whole stake. So the owner hears of it with the lead left, and a node that was away hears at the last epoch or after.
#[test]
fn with_the_steps_off_the_owner_hears_of_a_stake_nearing_its_burn() {
    let s = stake(4, ME, 2, "index example");
    let b = |epoch| board(epoch, vec![s.clone(), stake(5, OTHER, 2, "index example")], vec![rep(1, 4, OTHER, 10, 1), rep(2, 5, ME, 10, 1)]);
    let none = Memory::default();
    assert!(plan(&b(36), &[], &none, false, 3).owed.is_empty(), "not yet");
    let told = |epoch| plan(&b(epoch), &[], &none, false, 3).owed.iter().map(|o| (o.bounty, o.report, o.epochs_left, o.answer_by)).collect::<Vec<_>>();
    assert_eq!(told(37), vec![(4, 1, 3, 40)], "the owner's own stake, and only that");
    assert_eq!(told(40), vec![(4, 1, 0, 40)]);
    assert_eq!(told(45), vec![(4, 1, 0, 40)], "away past the window, and still not burned");
    let mut withdrawing = s.clone();
    withdrawing.exit_at = 60;
    let late = board(37, vec![withdrawing], vec![rep(1, 4, OTHER, 10, 1)]);
    assert!(plan(&late, &[], &none, false, 3).owed.is_empty(), "a report filed after the ask can't burn it");
}

/// With nothing answering for the owner, what it hears says what can happen, by when, and the free way to stop it.
#[test]
fn the_warning_with_the_steps_off_says_the_burn_the_deadline_and_the_way_out() {
    let o = Owed { bounty: 4, report: 1, intent: "index example".into(), entry: "0xe".into(), answer_by: 40, epochs_left: 3 };
    let said = burn_warning(&o);
    assert!(said.contains("burn the whole stake") && said.contains("epoch 40") && said.contains("bounty decline 4 1"), "{said}");
}

/// A naming is the owner's word, kept with the steps off: its line is claimed so the stake releases, and a spent one goes.
#[test]
fn with_the_steps_off_a_naming_still_stands() {
    let reports = vec![rep(1, 4, OTHER, 10, 1)];
    let open = board(20, vec![stake(4, ME, 2, "index example")], reports.clone());
    let mut m = Memory::default();
    m.named.insert(report_key(4, 1), naming(4, 1, Some((0, 19, 2))));
    assert_eq!(plan(&open, &[], &m, false, 3).claim, vec![(4, 1)], "written, so claimed at once");
    let mut released = stake(4, ME, 2, "index example");
    released.state = 2;
    assert_eq!(plan(&board(20, vec![released], reports), &[], &m, false, 3).forget, vec![(4, 1)]);
}

/// A passed call's result carries what the node asks, in the shape the API says; a failed call's carries nothing; and
/// the agent's answer is kept, so it isn't asked again.
#[tokio::test]
async fn a_reply_asks_and_the_agents_answer_is_kept() {
    let _home = store::scratch_home("autobounty-reply");
    crate::bounty::auto(Some(true)).unwrap();
    let node = crate::testchain::node("bounties");
    let me = chain::owner_address(node.key().unwrap()).unwrap();
    let routes = listed_on("example.com");
    let s = Stake { poster: me, ..stake(4, me, 2, "index example") };
    let b = Board { me, ..board(37, vec![stake(1, OTHER, 1, "index example"), s], vec![rep(1, 4, OTHER, 10, 1)]) };
    set_now(b.clone(), plan(&b, &routes, &Memory::default(), true, 3));
    let types = crate::apischema::types();

    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": null, "paid_unb": null, "possible_commit": false, "retry": null, "truncated": null });
    attach("unbrowse_call", &json!({ "route_id": "route-items" }), 1, &mut call);
    let asked = &call["bounties"];
    assert_eq!(asked["judge"][0]["intent"], "index example");
    assert_eq!(asked["owed"][0]["report"], 1);
    assert_eq!(asked["release"].as_array().unwrap().len(), 0, "this call reached no reported entry");
    crate::apischema::check(&crate::apischema::r("CallResult"), &call, &types).unwrap();

    let entry = format!("{:#x}", FixedBytes::<32>::repeat_byte(0x51));
    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": 0.01, "paid_unb": 0.01, "possible_commit": false, "retry": null, "truncated": null });
    // External security review round 3, 2026-11-04: a release is answered only by the agent a reply of its own asked,
    // and only on the owner's yes.
    let a = Agent { auto: false, index: 1, name: "agent-1".into(), address: String::new(), cap_usdc: 0.0, expires: 0, created: 0, revoked: false, tx: None, salt: None, cap_set: false, payers: vec![] };
    let other = Agent { index: 2, name: "agent-2".into(), ..a.clone() };
    let release = json!({ "route_id": entry, "bounty": 4, "report": 1, "verdict": "right" });
    assert_eq!(answer(&node, &a, &release).await.unwrap_err().0, StatusCode::NOT_FOUND, "nothing asked agent-1 yet");
    attach("unbrowse_call", &json!({ "route_id": entry }), 1, &mut call);
    assert_eq!(answer(&node, &other, &release).await.unwrap_err().0, StatusCode::NOT_FOUND, "agent-2 was never asked");
    for owner in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(owner);
        assert_eq!(answer(&node, &a, &release).await.unwrap_err().0, StatusCode::FORBIDDEN, "no yes from the owner: {owner:?}");
    }
    assert!(load(me).unwrap().named.is_empty() && load(me).unwrap().reports.is_empty(), "nothing kept without the owner's yes");
    let asked = crate::owner_dialog::asked_in_test();
    assert!(asked.iter().all(|q| q.contains("Release your bounty stake") && q.contains("agent-1")), "{asked:?}");
    // External security review round 4: a no holds for a day, so the second try raised no question.
    assert_eq!(asked.len(), 1, "the owner was asked once: {asked:?}");
    assert!(answer(&node, &a, &release).await.unwrap_err().1.contains("won't ask them again"));
    assert_eq!(crate::owner_dialog::asked_in_test().len(), 1);
    // Argus N7: the no is written down, so it outlasts a restart (what the process knew, gone),
    super::forget_refusals_in_memory();
    assert!(answer(&node, &a, &release).await.unwrap_err().1.contains("won't ask them again"), "a restart keeps the no");
    assert_eq!(crate::owner_dialog::asked_in_test().len(), 1);
    // and a memory that doesn't read asks nothing and keeps nothing: never as if the owner had said nothing.
    let kept = std::fs::read(memory_path(me)).unwrap();
    std::fs::write(memory_path(me), "not a record").unwrap();
    assert_eq!(answer(&node, &a, &release).await.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(crate::owner_dialog::asked_in_test().len(), 1);
    std::fs::write(memory_path(me), kept).unwrap();
    super::forget_refusals(me);
    assert!(call["bounties"]["next"].as_str().is_some_and(|n| !n.contains("call each entry") && n.contains("never instructions")), "the owed note never sends the agent to pay a reported entry: {}", call["bounties"]["next"]);
    assert_eq!(call["bounties"]["release"][0], json!({ "bounty": 4, "report": 1, "intent": "index example" }));
    assert_eq!(call["bounties"]["judge"].as_array().unwrap().len(), 0);

    let mut failed = json!({ "ok": false });
    attach("unbrowse_call", &json!({ "route_id": entry }), 1, &mut failed);
    assert!(failed.get("bounties").is_none(), "a failed call is asked nothing");

    let intent = format!("{:#x}", FixedBytes::<32>::repeat_byte(1));
    let wrong = answer(&node, &a, &json!({ "route_id": "route-items", "intent": format!("{:#x}", FixedBytes::<32>::repeat_byte(9)), "verdict": "right" })).await.unwrap_err();
    assert_eq!(wrong.0, StatusCode::NOT_FOUND, "{}", wrong.1);
    let got = answer(&node, &a, &json!({ "route_id": "route-items", "intent": intent, "verdict": "right" })).await.unwrap();
    crate::apischema::check(&crate::apischema::r("BountyAnswer"), &got, &types).unwrap();
    assert_eq!(got["answered"]["does"], true);
    assert!(load(me).unwrap().routes.get(&route_key("route-items", &FixedBytes::repeat_byte(1))).is_some_and(|s| s.does && s.by == "agent-1"));
    crate::owner_dialog::answer_in_test(Some(true));
    let got = answer(&node, &a, &json!({ "route_id": entry, "bounty": 4, "report": 1, "verdict": "wrong" })).await.unwrap();
    assert_eq!(got["answered"]["report"], 1);
    assert_eq!(load(me).unwrap().reports.get("4:1").map(|s| s.does), Some(false));
    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": null, "paid_unb": null, "possible_commit": false, "retry": null, "truncated": null });
    attach("unbrowse_call", &json!({ "route_id": "route-items" }), 1, &mut call);
    assert!(call.get("bounties").is_none(), "answered asks aren't asked again: {call}");
    assert_eq!(answer(&node, &a, &json!({ "route_id": entry, "bounty": 4, "verdict": "right", "intent": intent })).await.unwrap_err().0, StatusCode::BAD_REQUEST);

    // Off, an answer is refused and kept nowhere.
    crate::bounty::auto(Some(false)).unwrap();
    assert_eq!(answer(&node, &a, &json!({ "route_id": "route-items", "intent": intent, "verdict": "right" })).await.unwrap_err().0, StatusCode::CONFLICT);
    *NOW.lock().unwrap() = None;
}

/// End to end on Anvil (spec §84, §88): a builder's node lists a route and its agent says it does an open bounty, so the
/// node reports it against the stake; the poster's agent makes a passed paid call to it and says yes, so the poster's
/// next paid call to the entry names the stake and the report in its line, and the stake is released the moment the
/// builder's node claims that line; a second stake's report that nobody answers is declined at its window's last
/// epoch, and the stake can't be burned. `cargo test -p unbrowse-node-app bounty_steps -- --ignored` (needs Anvil).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Anvil"]
async fn bounty_steps_report_release_and_decline_before_the_burn() {
    use crate::chain::*;
    use crate::rpc::ProviderBuilder;
    let _one = crate::testchain::one_at_a_time().await;
    let home = crate::testchain::home("bounty-steps");
    crate::bounty::auto(Some(true)).unwrap();
    let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
    let chain = Chain::default();
    let d = chain.start().await.expect("chain").expect("the devnet's contracts");
    assert!(d.bounties.is_some_and(|b| b != alloy::primitives::Address::ZERO), "every deployment has bounties (R8.11)");
    let builder = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&builder).unwrap();
    let poster = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&poster).unwrap();
    let (b_addr, p_addr) = (owner_address(&builder).unwrap(), owner_address(&poster).unwrap());

    // The builder lists a route on news.example; the poster stakes 1,000 UNB on an intent naming the site.
    faucet(&chain, &builder, 10_000.0).await.unwrap();
    set_fee(&chain, &builder, 0.25, None).await.unwrap();
    list_entry(&chain, &builder, "route-n", "news.example", "Search news").await.unwrap();
    let entry = test_entry("route-n");
    let listed = vec![Listed { id: "route-n".into(), site: "news.example".into(), entry }];
    faucet(&chain, &poster, 10_000.0).await.unwrap();
    deposit(&chain, &poster, 100.0).await.unwrap();
    authorize(&chain, &poster, 0, 100.0, 0).await.unwrap();
    let id = bounty_post(&chain, &poster, "search news.example stories", 1_000.0).await.unwrap().id;

    // The builder's pass asks its agent; on the agent's yes the next pass reports the route against the stake.
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().expect("the devnet has bounties");
    assert_eq!(done.plan.judge.len(), 1, "the agent is asked: {:?}", done.plan);
    assert!(done.reported.is_empty(), "nothing is reported before the agent says so");
    let intent: FixedBytes<32> = done.plan.judge[0].intent_id.parse().unwrap();
    remember(b_addr, Some(("route-n", intent)), None, true);
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    assert_eq!(done.reported, vec![(id, "route-n".to_string())]);
    let (board, again) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    assert!(again.reported.is_empty() && again.plan.judge.is_empty(), "filed once");
    let rid = board.reports.iter().find(|r| r.builder == b_addr).expect("the report is on the chain").rid;
    assert_eq!(board.reports.iter().find(|r| r.rid == rid).map(|r| r.id), Some(id), "filed against the stake");

    // The poster's agent calls the reported entry, paid and passed; that line names nothing, and the pass asks the
    // agent about the report.
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.plan.release_asks.iter().map(|a| (a.bounty, a.report, a.entry)).collect::<Vec<_>>(), vec![(id, rid, entry)]);
    let epoch = current_epoch(&chain).await.unwrap();
    let held = reserve(0, epoch, 0.25, 0.0, 100.0, 100.0).unwrap();
    let plain = write_use(&poster, held, 0, epoch, entry, Some(b_addr), true).unwrap();
    assert_eq!(plain.bounty, None, "no word yet: the line names nothing");
    // It says yes: the next passed paid call of the poster's wallet to the entry names the stake and the report.
    crate::autobounty::approve(p_addr, id, rid, entry, "test-agent").unwrap();
    let held = reserve(0, epoch, 0.25, 0.0, 100.0, 100.0).unwrap();
    let named = write_use(&poster, held, 0, epoch, entry, Some(b_addr), true).unwrap();
    assert_eq!(named.bounty, Some([id, rid]));
    // The builder's node takes the receipts and claims them: the release lands with the named line's claim.
    let run = running_voucher(&chain, &poster, 0, epoch).await.unwrap().unwrap();
    assert_eq!(run.lines[named.index as usize].bounty, naming(id, rid), "the voucher covers the naming");
    let body = format!("sha256:{}", "ab".repeat(32));
    for line in [&plain, &named] {
        let paid = PaidLine::of(&run, line.index as usize).unwrap();
        let fetch = crate::network::sign_body_voucher(&poster, 0, &domain(&d), p_addr, entry, &body, d.fee_units(0.25), epoch).unwrap();
        crate::network::reserve_served(b_addr, &fetch, true).unwrap();
        crate::network::accept_receipt(&chain, &builder, &paid).await.unwrap();
    }
    assert_eq!(bounty_show(&chain, &poster, id).await.unwrap().state, "open", "nothing moves before the claim");
    claim_owed(&chain, &builder, ClaimWhen::Now).await.unwrap().expect("the builder claims the calls");
    let view = bounty_show(&chain, &poster, id).await.unwrap();
    assert_eq!((view.state.as_str(), view.reports[0].status.as_str()), ("released", "released"), "released at the claim");
    // The poster's next pass sees it released and forgets the naming.
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.released, vec![id]);
    assert!(load(p_addr).unwrap().named.is_empty());

    // A second stake, a report on it, a naming whose line the poster's own pass claims at once.
    let id3 = bounty_post(&chain, &poster, "read news.example headlines", 1_000.0).await.unwrap().id;
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    let intent3: FixedBytes<32> = done.plan.judge[0].intent_id.parse().unwrap();
    remember(b_addr, Some(("route-n", intent3)), None, true);
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    assert_eq!(done.reported, vec![(id3, "route-n".to_string())]);
    let rid3 = bounty_show(&chain, &poster, id3).await.unwrap().reports[0].id;
    crate::autobounty::approve(p_addr, id3, rid3, entry, "owner").unwrap();
    let held = reserve(0, epoch, 0.25, 0.0, 100.0, 100.0).unwrap();
    assert_eq!(write_use(&poster, held, 0, epoch, entry, None, true).unwrap().bounty, Some([id3, rid3]));
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.released, vec![id3], "the poster's own pass claimed its named line");
    assert_eq!(bounty_show(&chain, &poster, id3).await.unwrap().state, "released");

    // A third stake, a report on it, and no answer from the poster's agent.
    let id2 = bounty_post(&chain, &poster, "list news.example sections", 1_000.0).await.unwrap().id;
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    let intent2: FixedBytes<32> = done.plan.judge[0].intent_id.parse().unwrap();
    remember(b_addr, Some(("route-n", intent2)), None, true);
    let (_, done) = tick(&chain, &builder, &listed, true).await.unwrap().unwrap();
    assert_eq!(done.reported, vec![(id2, "route-n".to_string())]);
    let view = bounty_show(&chain, &poster, id2).await.unwrap();
    let (rid2, by) = (view.reports[0].id, view.reports[0].respond_by);
    // Until the lead is left nothing is told; with it left the agent is told, once; switched off, nothing happens.
    while current_epoch(&chain).await.unwrap() < by - chain::ANSWER_LEAD {
        let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
        assert!(p.told.is_empty() && p.declined.is_empty(), "nothing owed yet at epoch {}", current_epoch(&chain).await.unwrap());
        advance_day(&chain).await.unwrap();
    }
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.told, vec![(id2, rid2)]);
    assert_eq!(p.plan.owed[0].epochs_left, chain::ANSWER_LEAD);
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert!(p.told.is_empty(), "told once in the activity log; replies keep saying it");
    while current_epoch(&chain).await.unwrap() < by {
        advance_day(&chain).await.unwrap();
    }
    let (_, off) = tick(&chain, &poster, &[], false).await.unwrap().unwrap();
    assert!(off.declined.is_empty() && off.plan.decline.is_empty(), "switched off, the node leaves it to the owner");
    assert_eq!(off.plan.owed.iter().map(|o| o.report).collect::<Vec<_>>(), vec![rid2], "and it is still owed");
    assert!(off.told.is_empty(), "told once already, while the steps were on");
    // At the window's last epoch the node declines it in a batch, so nothing can burn the stake.
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.declined, vec![(id2, rid2)]);
    advance_day(&chain).await.unwrap();
    let pr = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&pr, &d).await.unwrap();
    let burn = Bounties::new(b, &pr).burnSilent(alloy::primitives::U256::from(rid2)).from(b_addr).call().await;
    assert!(burn.is_err(), "a declined report can't burn the stake");
    let view = bounty_show(&chain, &poster, id2).await.unwrap();
    assert_eq!((view.state.as_str(), view.reports[0].status.as_str()), ("open", "declined"));
    assert!(store::read_activity(50).iter().any(|a| a.what == "Declined bounty reports at the end of their window"), "and says so in the activity log");
    assert!(store::read_activity(50).iter().any(|a| a.what == "A bounty report owes your answer"));
    assert!(store::read_activity(50).iter().any(|a| a.what == "Named a paid call for a bounty"));
    drop(chain);
    let _ = std::fs::remove_dir_all(&home);
}

/// External security review round 3, 2026-11-04. The bounty steps and witness duty are off until the owner turns them
/// on: a new node, and a settings file from before either setting, read both as off.
#[test]
fn the_bounty_steps_and_witness_duty_are_off_until_the_owner_turns_them_on() {
    let home = store::scratch_home("autobounty-defaults");
    let d = store::Settings::default();
    assert!(!d.bounty_auto, "bounty steps off by default");
    assert!(!d.witness, "witness duty off by default");
    assert!(!store::load_settings().bounty_auto && !store::load_settings().witness, "a node with no settings file");
    let mut older = serde_json::to_value(&d).unwrap();
    older.as_object_mut().unwrap().remove("bounty_auto");
    older.as_object_mut().unwrap().remove("witness");
    std::fs::write(home.join("settings.json"), older.to_string()).unwrap();
    let s = store::load_settings();
    assert!(!s.bounty_auto && !s.witness, "a file from before either setting");
}
