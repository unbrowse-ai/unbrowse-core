use super::*;

const ME: Address = Address::repeat_byte(0xee);
const OTHER: Address = Address::repeat_byte(0x0a);

fn stake(id: u64, poster: Address, intent: u8, text: &str, first_rid: u64) -> Stake {
    Stake { id, poster, state: 1, intent: FixedBytes::repeat_byte(intent), text: text.into(), since: 1, first_rid, seen: 0, declines: 0, amount: 1_000.0 }
}

fn rep(rid: u64, intent: u8, builder: Address, at: u64, n: u64) -> Rep {
    Rep { rid, intent: FixedBytes::repeat_byte(intent), entry: FixedBytes::repeat_byte(0x50 + rid as u8), builder, at, n }
}

fn board(epoch: u64, stakes: Vec<Stake>, reports: Vec<Rep>) -> Board {
    Board { epoch, me: ME, stakes, reports, released: BTreeMap::new() }
}

fn listed_on(site: &str) -> Vec<Listed> {
    vec![Listed { id: "route-items".into(), site: site.into(), entry: FixedBytes::repeat_byte(0x77) }]
}

fn said(does: bool) -> Said {
    Said { does, by: "agent".into(), at: 1 }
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
    let b = board(5, vec![stake(1, OTHER, 1, "index example listings", 1)], vec![]);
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
    let own = board(5, vec![stake(1, ME, 1, "index example listings", 1)], vec![]);
    assert!(plan(&own, &routes, &Memory::default(), true, 3).judge.is_empty());
}

/// An intent whose open stakes all belong to posters with mostly declines isn't reported, nor asked about; one stake
/// from a poster with a fair record is enough to report (R8.32).
#[test]
fn an_intent_held_only_by_decliners_goes_unreported() {
    let routes = listed_on("example.com");
    let mut decliner = stake(1, OTHER, 1, "index example", 1);
    decliner.declines = 3;
    let b = board(5, vec![decliner.clone()], vec![]);
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    assert_eq!(plan(&b, &routes, &m, true, 3), Plan::default());
    assert_eq!(plan(&b, &routes, &Memory::default(), true, 3), Plan::default());
    // The same decliner with releases enough to bring its share under 0.8 is reported again.
    let mut released = b.clone();
    released.released.insert(1, 1);
    assert_eq!(plan(&released, &routes, &m, true, 3).report.len(), 1, "3 declines of 4 answered");
    // A fair poster on the same intent is reason enough.
    let fair = board(5, vec![decliner, stake(2, Address::repeat_byte(0x0b), 1, "index example", 1)], vec![]);
    let p = plan(&fair, &routes, &m, true, 3);
    assert_eq!(p.report.len(), 1);
    let p = plan(&fair, &routes, &Memory::default(), true, 3);
    assert_eq!(p.judge[0].open_unb, 1_000.0, "only the fair poster's stake counts as open");
}

/// A builder's report already counted against every open stake isn't filed again; a stake opened after it is, once the
/// contract's one-report-a-window has passed.
#[test]
fn a_report_already_counted_is_never_filed_again() {
    let routes = listed_on("example.com");
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    let counted = board(9, vec![stake(1, OTHER, 1, "index example", 1)], vec![rep(1, 1, ME, 5, 1)]);
    assert!(plan(&counted, &routes, &m, true, 3).report.is_empty());
    let later = board(20, vec![stake(1, OTHER, 1, "index example", 1), stake(2, OTHER, 1, "index example", 2)], vec![rep(1, 1, ME, 5, 1)]);
    assert!(plan(&later, &routes, &m, true, 3).report.is_empty(), "inside the report's window the contract refuses a second");
    let after = Board { epoch: 36, ..later };
    assert_eq!(plan(&after, &routes, &m, true, 3).report, vec![(2, FixedBytes::repeat_byte(0x77), "route-items".to_string())]);
}

/// The poster's node asks about each report not yet answered, releases on the agent's yes, declines on its no (only the
/// run of reports from the first that it refused), tells what is owed with the lead left, and at a window's end
/// declines what is due, after the releases it can try (R8.33, R8.34).
#[test]
fn a_posters_reports_are_released_declined_or_told() {
    let s = stake(4, ME, 2, "index example", 1);
    let reports = vec![rep(1, 2, OTHER, 10, 1), rep(2, 2, Address::repeat_byte(0x0b), 12, 2)];
    let b = |epoch| board(epoch, vec![s.clone()], reports.clone());
    let none = Memory::default();
    let p = plan(&b(20), &[], &none, true, 3);
    assert_eq!(p.release_asks.iter().map(|a| (a.bounty, a.report)).collect::<Vec<_>>(), vec![(4, 1), (4, 2)]);
    assert!(p.owed.is_empty() && p.decline.is_empty() && p.release.is_empty());

    // Three epochs left on report 1: owed.
    let p = plan(&b(37), &[], &none, true, 3);
    assert_eq!(p.owed.iter().map(|o| (o.report, o.epochs_left, o.answer_by)).collect::<Vec<_>>(), vec![(1, 3, 40)]);
    assert!(p.decline.is_empty());

    // Its last epoch: declined through it, the later one still asked and now owed.
    let p = plan(&b(40), &[], &none, true, 3);
    assert_eq!(p.decline, vec![Decline { id: 4, through: 1, why: Why::WindowEnd, approved: vec![] }]);
    assert_eq!(p.release_asks.iter().map(|a| a.report).collect::<Vec<_>>(), vec![2]);
    assert_eq!(p.owed.iter().map(|o| (o.report, o.epochs_left)).collect::<Vec<_>>(), vec![(2, 2)]);

    // Approved but not yet released at the window's end: tried first, declined if it can't be.
    let mut m = Memory::default();
    m.reports.insert(report_key(4, 1), said(true));
    let p = plan(&b(40), &[], &m, true, 3);
    assert_eq!(p.release, vec![(4, 1)]);
    assert_eq!(p.decline, vec![Decline { id: 4, through: 1, why: Why::WindowEnd, approved: vec![1] }]);
    let p = plan(&b(20), &[], &m, true, 3);
    assert_eq!((p.release, p.decline), (vec![(4, 1)], vec![]), "before the window's end an approval only waits for its claim");

    // A no on report 1 declines it; a no on report 2 alone waits, since declining it would decline report 1 too.
    let mut m = Memory::default();
    m.reports.insert(report_key(4, 1), said(false));
    m.reports.insert(report_key(4, 2), said(true));
    let p = plan(&b(20), &[], &m, true, 3);
    assert_eq!(p.decline, vec![Decline { id: 4, through: 1, why: Why::Refused, approved: vec![] }]);
    assert_eq!(p.release, vec![(4, 2)]);
    let mut m = Memory::default();
    m.reports.insert(report_key(4, 2), said(false));
    let p = plan(&b(20), &[], &m, true, 3);
    assert!(p.decline.is_empty());
    assert_eq!(p.release_asks.iter().map(|a| a.report).collect::<Vec<_>>(), vec![1], "report 2 is answered, report 1 still asked");

    // A declined report owes nothing.
    let mut declined = s.clone();
    declined.declines = 2;
    assert_eq!(plan(&board(40, vec![declined], reports.clone()), &[], &none, true, 3), Plan::default());
}

/// Switched off, the node asks nothing and does nothing, whatever the board and whatever the agent said (R8.35).
#[test]
fn switched_off_the_node_asks_and_does_nothing() {
    let routes = listed_on("example.com");
    let b = board(40, vec![stake(1, OTHER, 1, "index example", 1), stake(4, ME, 2, "index example", 1)], vec![rep(1, 2, OTHER, 10, 1)]);
    let mut m = Memory::default();
    m.routes.insert(route_key("route-items", &FixedBytes::repeat_byte(1)), said(true));
    m.reports.insert(report_key(4, 1), said(true));
    assert_ne!(plan(&b, &routes, &m, true, 3), Plan::default(), "on, there is work");
    assert_eq!(plan(&b, &routes, &m, false, 3), Plan::default());
    assert_eq!(plan(&b, &routes, &Memory::default(), false, 3), Plan::default());
}

/// A passed call's result carries what the node asks, in the shape the API says; a failed call's carries nothing; and
/// the agent's answer is kept, so it isn't asked again.
#[tokio::test]
async fn a_reply_asks_and_the_agents_answer_is_kept() {
    let _home = store::scratch_home("autobounty-reply");
    let node = crate::testchain::node("bounties");
    let me = chain::owner_address(node.key().unwrap()).unwrap();
    let routes = listed_on("example.com");
    let s = Stake { poster: me, ..stake(4, me, 2, "index example", 1) };
    let b = Board { me, ..board(37, vec![stake(1, OTHER, 1, "index example", 1), s], vec![rep(1, 2, OTHER, 10, 1)]) };
    set_now(b.clone(), plan(&b, &routes, &Memory::default(), true, 3));
    let types = crate::apischema::types();

    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": null, "paid_unb": null, "possible_commit": false, "retry": null, "truncated": null });
    attach("unbrowse_call", &json!({ "route_id": "route-items" }), &mut call);
    let asked = &call["bounties"];
    assert_eq!(asked["judge"][0]["intent"], "index example");
    assert_eq!(asked["owed"][0]["report"], 1);
    assert_eq!(asked["release"].as_array().unwrap().len(), 0, "this call reached no reported entry");
    crate::apischema::check(&crate::apischema::r("CallResult"), &call, &types).unwrap();

    let entry = format!("{:#x}", FixedBytes::<32>::repeat_byte(0x51));
    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": 0.01, "paid_unb": 0.01, "possible_commit": false, "retry": null, "truncated": null });
    attach("unbrowse_call", &json!({ "route_id": entry }), &mut call);
    assert_eq!(call["bounties"]["release"][0], json!({ "bounty": 4, "report": 1, "intent": "index example" }));
    assert_eq!(call["bounties"]["judge"].as_array().unwrap().len(), 0);

    let mut failed = json!({ "ok": false });
    attach("unbrowse_call", &json!({ "route_id": entry }), &mut failed);
    assert!(failed.get("bounties").is_none(), "a failed call is asked nothing");

    let a = Agent { auto: false, index: 1, name: "agent-1".into(), address: String::new(), cap_usdc: 0.0, expires: 0, created: 0, revoked: false, tx: None, salt: None, cap_set: false, payers: vec![] };
    let intent = format!("{:#x}", FixedBytes::<32>::repeat_byte(1));
    let wrong = answer(&node, &a, &json!({ "route_id": "route-items", "intent": format!("{:#x}", FixedBytes::<32>::repeat_byte(9)), "verdict": "right" })).await.unwrap_err();
    assert_eq!(wrong.0, StatusCode::NOT_FOUND, "{}", wrong.1);
    let got = answer(&node, &a, &json!({ "route_id": "route-items", "intent": intent, "verdict": "right" })).await.unwrap();
    crate::apischema::check(&crate::apischema::r("BountyAnswer"), &got, &types).unwrap();
    assert_eq!(got["answered"]["does"], true);
    assert!(load(me).routes.get(&route_key("route-items", &FixedBytes::repeat_byte(1))).is_some_and(|s| s.does && s.by == "agent-1"));
    let got = answer(&node, &a, &json!({ "route_id": entry, "bounty": 4, "report": 1, "verdict": "wrong" })).await.unwrap();
    assert_eq!(got["answered"]["report"], 1);
    assert_eq!(load(me).reports.get("4:1").map(|s| s.does), Some(false));
    let mut call = json!({ "ok": true, "ms": 3, "data": {}, "error": null, "paid_usdc": null, "paid_unb": null, "possible_commit": false, "retry": null, "truncated": null });
    attach("unbrowse_call", &json!({ "route_id": "route-items" }), &mut call);
    assert!(call.get("bounties").is_none(), "answered asks aren't asked again: {call}");
    assert_eq!(answer(&node, &a, &json!({ "route_id": entry, "bounty": 4, "verdict": "right", "intent": intent })).await.unwrap_err().0, StatusCode::BAD_REQUEST);

    // Off, an answer is refused and kept nowhere.
    crate::bounty::auto(Some(false)).unwrap();
    assert_eq!(answer(&node, &a, &json!({ "route_id": "route-items", "intent": intent, "verdict": "right" })).await.unwrap_err().0, StatusCode::CONFLICT);
    *NOW.lock().unwrap() = None;
}

/// End to end on Anvil (spec §88): a builder's node lists a route and its agent says it does an open bounty, so the
/// node reports it; the poster's agent makes a passed paid call to it and says yes, and the stake is released once the
/// builder has claimed that call; a second stake's report that nobody answers is declined at its window's last epoch,
/// and the stake can't be burned. `cargo test -p unbrowse-node-app bounty_steps -- --ignored` (needs Anvil).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Anvil"]
async fn bounty_steps_report_release_and_decline_before_the_burn() {
    use crate::chain::*;
    use crate::rpc::ProviderBuilder;
    let _one = crate::testchain::one_at_a_time().await;
    let home = crate::testchain::home("bounty-steps");
    let _env = crate::testchain::Env::set(&[
        ("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()),
        ("UNBROWSE_DEVNET_FORK", "none".into()),
        ("UNBROWSE_DEVNET_BOUNTIES", "1".into()),
    ]);
    let chain = Chain::default();
    let d = chain.start().await.expect("chain").expect("the devnet's contracts");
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

    // The builder's pass asks its agent; on the agent's yes the next pass reports the route.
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

    // The poster's agent calls the reported entry, paid and passed; the poster's pass asks it about the report.
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.plan.release_asks.iter().map(|a| (a.bounty, a.report, a.entry)).collect::<Vec<_>>(), vec![(id, rid, entry)]);
    let epoch = current_epoch(&chain).await.unwrap();
    let line = add_network_receipt(0, epoch, entry, Some(b_addr), 0.25, true, 0.0, 100.0, 100.0).unwrap();
    // It says yes; the call isn't claimed yet, so the release waits, and is kept.
    remember(p_addr, None, Some((id, rid)), true);
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.plan.release, vec![(id, rid)]);
    assert!(p.released.is_empty(), "not before the call is claimed");
    // The builder's node claims the call; the poster's next pass releases the stake with it.
    let run = running_voucher(&chain, &poster, 0, epoch).await.unwrap().unwrap();
    let paid = PaidLine::of(&run, line.index as usize).unwrap();
    let body = format!("sha256:{}", "ab".repeat(32));
    let fetch = crate::network::sign_body_voucher(&poster, 0, &domain(&d), p_addr, entry, &body, d.fee_units(0.25), epoch).unwrap();
    crate::network::served(b_addr, &fetch, epoch);
    crate::network::accept_receipt(&chain, &builder, &paid).await.unwrap();
    claim_owed(&chain, &builder, ClaimWhen::Now).await.unwrap().expect("the builder claims the call");
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.released, vec![id]);
    assert_eq!(bounty_show(&chain, &poster, id).await.unwrap().state, "released");

    // A second stake, a second report on it, and no answer from the poster's agent.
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
    assert!(off.declined.is_empty() && off.plan == Plan::default(), "switched off, the node leaves it to the owner");
    // At the window's last epoch the node declines it, so nothing can burn the stake.
    let (_, p) = tick(&chain, &poster, &[], true).await.unwrap().unwrap();
    assert_eq!(p.declined, vec![(id2, rid2)]);
    advance_day(&chain).await.unwrap();
    let pr = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&pr, &d).await.unwrap();
    let burn = Bounties::new(b, &pr).burnSilent(alloy::primitives::U256::from(id2), alloy::primitives::U256::from(rid2)).from(b_addr).call().await;
    assert!(burn.is_err(), "a declined report can't burn the stake");
    let view = bounty_show(&chain, &poster, id2).await.unwrap();
    assert_eq!((view.state.as_str(), view.reports[0].declined), ("open", true));
    assert!(store::read_activity(50).iter().any(|a| a.what == "Declined bounty reports at the end of their window"), "and says so in the activity log");
    assert!(store::read_activity(50).iter().any(|a| a.what == "A bounty report owes your answer"));
    drop(chain);
    let _ = std::fs::remove_dir_all(&home);
}

/// On a network whose Settlement names no bounties (Arc testnet's today), a pass reads that and nothing else: no error,
/// nothing asked, nothing logged. `cargo test -p unbrowse-node-app no_bounties -- --ignored` (needs Anvil).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Anvil"]
async fn a_network_with_no_bounties_is_quiet() {
    let _one = crate::testchain::one_at_a_time().await;
    let home = crate::testchain::home("no-bounties");
    let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
    let chain = chain::Chain::default();
    chain.start().await.expect("chain").expect("the devnet's contracts");
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    assert!(tick(&chain, &keys, &listed_on("example.com"), true).await.unwrap().is_none());
    assert!(store::read_activity(10).iter().all(|a| a.site != "Bounties"));
    drop(chain);
    let _ = std::fs::remove_dir_all(&home);
}
