/// A try the node stopped for gas sent nothing, so a node waiting on funds keeps today's listings for when they come.
#[test]
fn a_listing_stopped_for_gas_costs_the_day_nothing() {
    let short = chain::needs_gas(&crate::arc::ARC_TESTNET, alloy::primitives::Address::repeat_byte(1), alloy::primitives::U256::ZERO, alloy::primitives::U256::from(1u64));
    assert_eq!(counted_after_failure(3, &short), 2);
    assert_eq!(counted_after_failure(3, "the RPC dropped the connection"), 3, "a write that may have landed stays counted");
    assert_eq!(counted_after_failure(0, &short), 0);
}

/// Listed means others can find it: a listing no root holds yet says it is waiting, whatever the route's mark says.
#[test]
fn a_listing_under_no_root_is_not_shown_listed() {
    let kept = |id: &str, root: Option<alloy::primitives::FixedBytes<32>>| crate::listing::Kept {
        listing: crate::listing::SignedListing {
            route_id: id.into(),
            site: "shop.example".into(),
            content_id: format!("sha256:{}", "ab".repeat(32)),
            agent_id: "42".into(),
            version: 1,
            supersedes: None,
            terms: crate::listing::Terms { description: "search items".into(), response: None, price: Default::default() },
            sig: String::new(),
        },
        leaf: alloy::primitives::FixedBytes::ZERO,
        root,
    };
    let mut book = crate::listing::Book::default();
    book.listings.push(kept("waits", None));
    book.listings.push(kept("spread", Some(alloy::primitives::FixedBytes::repeat_byte(1))));
    let row = |id: &str| RouteView { standing: Waiting::Listed, id: id.into(), site: String::new(), what: String::new(), share: None, passed: 0, days: 0 };
    let mut v = View { mode: ShareMode::Used, per_day: 1, listed_today: 0, blocked: None, routes: vec![row("waits"), row("spread")] };
    unspread(&mut v, &book, false);
    assert_eq!(v.routes[0].standing, Waiting::Unspread { poster: false });
    assert_eq!(v.routes[1].standing, Waiting::Listed);
}

use super::*;
use crate::store::{Listing, RouteStats};

/// Today's listing count that is there and can't be read is never a fresh day: that would list the day's cap again.
#[test]
fn a_days_count_that_doesnt_read_is_never_a_fresh_day() {
    let _home = store::scratch_home("autolist-day-spoiled");
    assert!(today().is_ok_and(|d| d.listed == 0));
    std::fs::write(today_path(), b"{ not json").unwrap();
    assert!(today().is_err());
}

/// A route a node learned of a public search: nothing of the session in its body.
fn route(id: &str, site: &str, passed: u64, days: u32) -> Route {
    let mut r: Route = serde_json::from_value(serde_json::json!({
        "id": id, "site": site, "what": "search items", "method": "GET", "path": "/api/items",
        "root": format!("https://{site}/"), "inputs": [{ "name": "q", "secret": false, "default": "lamps" }], "steps": 1,
        "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
        "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": format!("https://{site}/api/items?q={{q}}"),
            "needs_browser": false, "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamps" }] }] }
    }))
    .unwrap();
    r.stats = RouteStats { calls: passed, passed, pass_days: days, last_pass_day: 1, ..Default::default() };
    r
}

/// Settings in mode `m`, the owner shown what the node shares.
fn mode(m: ShareMode) -> Settings {
    Settings { share_routes: m, share_previewed: true, ..Settings::default() }
}

/// Signed in before every route in these tests was learned (`learned_at` 1).
const SIGNED_IN: Option<u64> = Some(0);

/// The first listing waits for the owner to see what is shared, or for a day after the node told them: a node run
/// from a shell alone isn't stuck.
/// A route listed under contracts the network has since deployed again isn't listed under these: it reads as not
/// listed and lists afresh; one listed in this deployment's book stays listed, and one the owner delisted stays
/// delisted.
#[test]
fn a_route_listed_under_an_earlier_deployment_lists_again() {
    use alloy::primitives::FixedBytes;
    let listed = |id: &str, entry: FixedBytes<32>, live: bool| {
        let mut r = route(id, "shop.example", 0, 0);
        r.listing = Some(store::Listing { entry_id: format!("{entry:#x}"), tx: String::new(), listed_at: 1, live });
        r
    };
    let content_id = format!("sha256:{}", "ab".repeat(32));
    let here = chain::content_entry_id(&content_id);
    let signed = crate::listing::SignedListing {
        route_id: "here".into(),
        site: "shop.example".into(),
        content_id,
        agent_id: "42".into(),
        version: 1,
        supersedes: None,
        terms: crate::listing::Terms { description: "search items".into(), response: None, price: Default::default() },
        sig: String::new(),
    };
    let mut book = crate::listing::Book::default();
    book.listings.push(crate::listing::Kept { listing: signed, leaf: FixedBytes::ZERO, root: None });
    let routes = listed_here(vec![listed("here", here, true), listed("before", FixedBytes::repeat_byte(2), true), listed("delisted", FixedBytes::repeat_byte(3), false)], &book);
    let of = |id: &str| routes.iter().find(|r| r.id == id).unwrap().listing.clone();
    assert!(of("here").is_some(), "listed in this deployment's book");
    assert!(of("before").is_none(), "listed under the earlier deployment: lists afresh");
    assert!(of("delisted").is_some_and(|l| !l.live), "the owner's delist stands");
}

#[test]
fn the_preview_is_seen_or_told_a_day_before() {
    let now = 1_000_000;
    let s = Settings { share_previewed: false, ..mode(ShareMode::Used) };
    assert!(!preview_done(&s, now));
    assert!(!preview_done(&Settings { share_preview_told: Some(now - 60), ..s.clone() }, now), "told a minute ago");
    assert!(preview_done(&Settings { share_preview_told: Some(now - PREVIEW_GRACE_SECS), ..s.clone() }, now), "told a day ago");
    assert!(preview_done(&Settings { share_previewed: true, ..s }, now), "looked");
}

/// A route learned from the owner's own browsing is listed by default after sign-in like any other (spec §72.1),
/// and the owner can keep it private.
#[test]
fn the_owners_own_routes_list_by_default_after_sign_in() {
    let s = mode(ShareMode::Used);
    let mut yours = route("y", "d.example", 9, 9);
    yours.yours = true;
    assert_eq!(plan(&[yours.clone()], &s, SIGNED_IN).0, ["y"]);
    yours.share = Some(false);
    assert_eq!(plan(&[yours], &s, SIGNED_IN).1["y"], Waiting::OptedOut);
}

/// No route is listed before the owner signs in, and a route learned before the sign-in never is, whatever the
/// owner says of it; one learned after is, once the owner has seen what the node shares (R1.35, R2.8).
#[test]
fn routes_stay_local_until_sign_in_and_list_by_default_after() {
    let s = mode(ShareMode::All);
    let mut before = route("before", "a.example", 9, 9);
    before.learned_at = 100;
    let mut after = route("after", "b.example", 9, 9);
    after.learned_at = 300;
    let (ready, standing) = plan(&[before.clone(), after.clone()], &s, None);
    assert!(ready.is_empty(), "no one has signed in");
    assert_eq!(standing["after"], Waiting::Local { signed_in: false });

    let (ready, standing) = plan(&[before.clone(), after.clone()], &s, Some(200));
    assert_eq!(ready, ["after"], "learned after the sign-in, listed by default");
    assert_eq!(standing["before"], Waiting::Local { signed_in: true }, "learned before it, kept on the node");

    // The mark made as a route is learned stands over the clock, and the owner can't share a local route.
    let mut marked = after.clone();
    marked.local = Some(true);
    marked.share = Some(true);
    assert!(plan(&[marked], &s, Some(200)).0.is_empty(), "learned before the sign-in, by its mark");
    let mut unmarked = before.clone();
    unmarked.local = Some(false);
    assert_eq!(plan(&[unmarked], &s, Some(200)).0, ["before"], "learned after, by its mark");

    // The first listing waits until the owner has been shown what will be shared.
    let unseen = Settings { share_previewed: false, ..s };
    let (ready, standing) = plan(&[after], &unseen, Some(200));
    assert!(ready.is_empty());
    assert_eq!(standing["after"], Waiting::Preview);
}

/// In `used` mode a route waits until the node's agents keep using it, and is listed from the run that crosses
/// the line: on enough days, or enough runs on one.
#[test]
fn a_route_is_listed_once_its_use_crosses_the_threshold() {
    let s = mode(ShareMode::Used);
    let mut r = route("r", "shop.example", 1, 1);
    let (ready, standing) = plan(std::slice::from_ref(&r), &s, SIGNED_IN);
    assert!(ready.is_empty());
    assert!(matches!(standing["r"], Waiting::BelowThreshold { days: 1, runs: 1, .. }), "{:?}", standing["r"]);
    // Two more days of use.
    for day in [2, 3] {
        r.stats.passed_at(day * 86_400 + 5);
    }
    assert_eq!(r.stats.pass_days, 3);
    assert_eq!(plan(std::slice::from_ref(&r), &s, SIGNED_IN).0, ["r"], "three days earns it");
    // Or many runs in one day.
    let mut busy = route("b", "shop.example", 0, 0);
    for i in 0..RUNS_EARNED {
        busy.stats.passed_at(86_400 * 9 + i);
    }
    assert_eq!(busy.stats.pass_days, 1, "a burst is one day");
    assert_eq!(plan(&[busy], &s, SIGNED_IN).0, ["b"], "{RUNS_EARNED} runs earn it");
}

/// The most used routes go first, so a node short of gas or at its cap spends it where agents spend theirs.
#[test]
fn the_most_used_routes_are_listed_first() {
    let routes = [route("few", "a.example", 5, 1), route("most", "b.example", 40, 9), route("some", "c.example", 12, 3)];
    assert_eq!(plan(&routes, &mode(ShareMode::Used), SIGNED_IN).0, ["most", "some", "few"]);
    assert_eq!(plan(&routes, &mode(ShareMode::All), SIGNED_IN).0, ["most", "some", "few"]);
}

/// Each pass lists a few, and the day's cap holds whatever is waiting: the rest are said to wait for it.
#[test]
fn the_daily_cap_holds() {
    let ready: Vec<String> = (0..10).map(|i| format!("r{i}")).collect();
    assert_eq!(this_pass(&ready, 5, 0), ["r0", "r1"], "a pass lists at most PER_TICK");
    assert_eq!(this_pass(&ready, 5, 4), ["r0"], "one left today");
    assert!(this_pass(&ready, 5, 5).is_empty(), "the cap is reached");
    assert!(this_pass(&ready, 5, 9).is_empty());
    assert_eq!(Settings::default().list_per_day(), ShareMode::Used.per_day());
    assert!(ShareMode::Used.per_day() < ShareMode::All.per_day(), "listing everything is allowed more a day");
    assert_eq!(Settings { list_per_day: Some(1), ..mode(ShareMode::All) }.list_per_day(), 1, "the owner's number wins");
    assert_eq!(Settings { list_per_day: Some(9), ..mode(ShareMode::Off) }.list_per_day(), 0, "off lists nothing");
    // A new day starts the count again; the same day keeps it, a restart included.
    assert_eq!(Today { day: 3, listed: 5 }.on(3).listed, 5);
    assert_eq!(Today { day: 3, listed: 5 }.on(4), Today { day: 4, listed: 0 });
}

/// Opted in to everything, a route is listed after its first successful run, and not before.
#[test]
fn all_lists_every_route_after_its_first_successful_run() {
    let s = mode(ShareMode::All);
    let fresh = route("fresh", "a.example", 0, 0);
    let once = route("once", "b.example", 1, 1);
    let (ready, standing) = plan(&[fresh, once], &s, SIGNED_IN);
    assert_eq!(ready, ["once"]);
    assert_eq!(standing["fresh"], Waiting::NotRunYet, "a recording that never ran is never published");
}

/// Off lists nothing, however much a route is used; a route the owner shares by hand is theirs to share.
#[test]
fn off_lists_nothing() {
    let s = mode(ShareMode::Off);
    let (ready, standing) = plan(&[route("r", "a.example", 50, 20)], &s, SIGNED_IN);
    assert!(ready.is_empty());
    assert_eq!(standing["r"], Waiting::Off);
    let mut mine = route("m", "a.example", 1, 1);
    mine.share = Some(true);
    assert_eq!(plan(&[mine], &s, SIGNED_IN).0, ["m"]);
}

/// The owner's exclusions and opt-outs, and the routes that can't be shared, keep a route off in every mode; a
/// route listed and live, or delisted before, is never listed again by itself.
#[test]
fn exclusions_and_opt_outs_keep_a_route_off() {
    let mut s = mode(ShareMode::All);
    s.excluded = vec!["private.example".into()];
    let excluded = route("x", "api.private.example", 9, 9);
    let mut opted = route("o", "a.example", 9, 9);
    opted.share = Some(false);
    let mut delisted = route("d", "b.example", 9, 9);
    delisted.listing = Some(Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live: false });
    let mut listed = route("l", "c.example", 9, 9);
    listed.listing = Some(Listing { entry_id: "0x3".into(), tx: "0x4".into(), listed_at: 1, live: true });
    let mut session = route("s", "e.example", 9, 9);
    // A body that would carry the contributor's session value is refused, not scrubbed.
    session.graph.steps[0].fields.push(serde_json::from_value(serde_json::json!({ "loc": { "in": "header", "key": "authorization" }, "class": "constant", "value": "Bearer abc.def", "origin": null })).unwrap());
    let (ready, standing) = plan(&[excluded, opted, delisted.clone(), listed, session], &s, SIGNED_IN);
    assert!(ready.is_empty(), "{ready:?}");
    assert_eq!(standing["x"], Waiting::Excluded { host: "api.private.example".into() });
    assert_eq!(standing["o"], Waiting::OptedOut);
    assert_eq!(standing["d"], Waiting::OptedOut, "a delist stands");
    assert_eq!(standing["l"], Waiting::Listed);
    assert!(matches!(&standing["s"], Waiting::NotShareable { reason } if !reason.is_empty()), "{:?}", standing["s"]);
    // Shared again by the owner, the delisted route is listed once more.
    delisted.share = Some(true);
    assert_eq!(plan(&[delisted], &s, SIGNED_IN).0, ["d"]);
}

/// With no Settlement on the node's chain nothing is listed, and the owner is shown why.
#[tokio::test]
async fn no_listing_without_settlement() {
    let _one = crate::testchain::one_at_a_time().await;
    let home = store::scratch_home("autolist-no-settlement");
    let s = Settings { share_routes: ShareMode::All, share_previewed: true, ..Settings::default() };
    store::save_settings(&crate::terms::acknowledged(s, false)).unwrap();
    // Learned after the node went on the network.
    store::save_route(&Route { local: Some(false), ..route("r", "shop.example", 3, 2) }).unwrap();
    let node = crate::testchain::node("autolist");
    assert!(tick(&node).await.is_empty());
    let v = view();
    assert!(matches!(v.blocked, Some(Blocked::NoSettlement { .. })), "{:?}", v.blocked);
    assert!(matches!(v.routes[0].standing, Waiting::Blocked { reason: Blocked::NoSettlement { .. } }));
    assert!(store::load_route("r").unwrap().listing.is_none());
    assert!(!home.join("autolist.json").exists(), "nothing was counted against the day");
    *STATE.locked() = State::default();
}

/// The node lists by itself on a local chain: the route most used first, a pass at a time, and no more than the
/// day's cap however many are waiting. `cargo test -p unbrowse-node-app autolist -- --ignored` (needs Anvil).
#[tokio::test]
#[ignore = "needs Anvil"]
async fn the_node_lists_what_it_uses_within_its_cap_on_a_local_chain() {
    let _one = crate::testchain::one_at_a_time().await;
    crate::testchain::home("autolist-anvil");
    let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
    let node = crate::testchain::node("autolist");
    node.chain.start().await.expect("the devnet");
    store::save_settings(&Settings { share_routes: ShareMode::Used, list_per_day: Some(3), peer_network: false, ..Settings::default() }).unwrap();
    for (id, passed, days) in [("light", 5, 1), ("heavy", 30, 6), ("middle", 9, 3), ("next", 7, 2), ("new", 1, 1)] {
        // Learned after the node goes on the network, below.
        store::save_route(&Route { local: Some(false), ..route(id, &format!("{id}.example"), passed, days) }).unwrap();
    }
    // Local while the owner keeps it off the network, and on it, not before they have seen what is shared. No
    // sign-in: the node is on the network with its own wallet (spec §86).
    assert!(tick(&node).await.is_empty(), "off the network");
    store::save_settings(&crate::terms::acknowledged(store::load_settings(), false)).unwrap();
    assert!(tick(&node).await.is_empty(), "not shown yet");
    assert!(matches!(view().routes[0].standing, Waiting::Preview | Waiting::Local { .. } | Waiting::BelowThreshold { .. }));
    previewed();
    assert_eq!(tick(&node).await, ["heavy", "middle"], "the most used first, PER_TICK a pass");
    assert_eq!(tick(&node).await, ["next"], "the day's cap of three");
    assert!(tick(&node).await.is_empty(), "the cap holds");
    let v = view();
    let at = |id: &str| v.routes.iter().find(|r| r.id == id).unwrap().standing.clone();
    assert_eq!(at("heavy"), Waiting::Listed);
    assert_eq!(at("light"), Waiting::CapReached { per_day: 3 });
    assert!(matches!(at("new"), Waiting::BelowThreshold { .. }));
    assert_eq!(v.listed_today, 3);
    // Turning one off keeps it off the network, and delists nothing (R2.14a): it stays listed.
    share_route(&node, "heavy".into(), false).unwrap();
    assert_eq!(store::load_route("heavy").unwrap().share, Some(false));
    assert!(store::load_route("heavy").unwrap().listing.unwrap().live, "turning sharing off delists nothing");
    // Delisting is its own signed withdrawal (R2.16).
    assert_eq!(delist_all(&node).await.unwrap().len(), 3);
    assert!(plan(&store::load_routes(), &store::load_settings(), SIGNED_IN).0 == ["light"], "only the one never listed waits");
    *STATE.locked() = State::default();
}
