//! Two nodes that are strangers to each other, and a route that needs the session (docs/ROUTE-GRAPH.md §6).
//!
//! Node A walks a made-up shop signed in as its owner: a sign-in that sets a session cookie, and a call of the
//! owner's orders that sends it, at an address that carries the owner's account. The learner splits the sign-in out
//! as a route that gives the session; the orders route needs it. A lists both as bodies. Node B, with its own home,
//! its own jar and its own account on the shop, takes A's bodies as a fetching node does (`recipe::admit`) and calls
//! the orders route. What is proved is read from the bytes that crossed and from what the shop was sent, never from
//! the reply's verdict.
//!
//! The two homes are two scratch folders, one after the other on this thread: the protocol between the nodes is the
//! body and its content id, which is what a fetch hands over (`share::fetch` checks the same bytes the same way). The
//! peer transport, the chain and the listing's signature are not this test's.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use unbrowse_learn::egress::Egress;
use unbrowse_learn::replay::{Fetch, Request};
use unbrowse_learn::{Exchange, ReplayError};

use crate::{recipe, store};

const SITE: &str = "shop.example.com";

/// Each account the shop holds: (user, password, the session the shop sets, the account's id).
const ALICE: (&str, &str, &str, &str) = ("alice@example.org", "alice-pass-4471", "sess-alice-9f8e7d6c5b4a3921", "7731001");
const BOB: (&str, &str, &str, &str) = ("bob@example.net", "bob-pass-2208", "sess-bob-1a2b3c4d5e6f7081", "5520442");

/// Every request the shop was sent: method, address, headers, body.
type Sent = Vec<(String, String, Vec<(String, String)>, Option<String>)>;
static SENT: Mutex<Sent> = Mutex::new(Vec::new());
/// The shop's log is one for the process: its tests run one at a time.
static ONE: Mutex<()> = Mutex::new(());

/// The made-up shop: `POST /api/signin` with `{user, password}` sets `sid` for that account; `GET
/// /api/accounts/<id>/orders?q=` answers that account's orders to the session of that account only.
struct Shop;

fn account_of_session(cookie: &str) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    let sid = cookie.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == "sid").map(|(_, v)| v.to_string())?;
    [ALICE, BOB].into_iter().find(|a| a.2 == sid)
}

impl Fetch for Shop {
    fn fetch_unredirected(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        self.fetch(req)
    }

    fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        let body = req.body.as_ref().map(|b| String::from_utf8_lossy(b).into_owned());
        SENT.lock().unwrap().push((req.method.clone(), req.url.to_string(), req.headers.clone(), body.clone()));
        let cookie = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.clone()).unwrap_or_default();
        let path = req.url.path().to_string();
        let (status, set, answer) = if path == "/api/signin" && req.method == "POST" {
            let sent: Value = body.as_deref().and_then(|b| serde_json::from_str(b).ok()).unwrap_or_default();
            match [ALICE, BOB].into_iter().find(|a| sent["user"] == a.0 && sent["password"] == a.1) {
                Some(a) => (200, vec![format!("sid={}; Path=/; Secure; HttpOnly", a.2)], json!({ "ok": true })),
                None => (401, vec![], json!({ "error": "wrong user or password" })),
            }
        } else if let Some(id) = path.strip_prefix("/api/accounts/").and_then(|p| p.strip_suffix("/orders")) {
            match account_of_session(&cookie) {
                Some(a) if a.3 == id => (200, vec![], json!({ "items": [{ "account": a.3, "order": format!("order of {}", a.0) }] })),
                Some(_) => (403, vec![], json!({ "error": "not your account" })),
                None => (401, vec![], json!({ "error": "sign in" })),
            }
        } else {
            (404, vec![], json!({}))
        };
        Ok(Exchange {
            method: req.method.clone(),
            url: req.url.clone(),
            request_headers: vec![],
            request_body: None,
            status,
            response_headers: set.into_iter().map(|c| ("set-cookie".to_string(), c)).collect(),
            response_body: Some(answer.to_string()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        })
    }
}

fn shop() -> Box<dyn Fetch> {
    Box::new(Shop)
}

/// The graph A's walk makes, as the learner builds it: A signs in (its user as walked, its password a secret), the
/// shop sets `sid`, and the orders call sends `sid` back, read from the sign-in's reply, at A's own account's address.
fn walked_by_alice() -> unbrowse_learn::Graph {
    serde_json::from_value(json!({
        "provisional": false,
        "steps": [
            { "exchange": 0, "method": "POST", "status": 200, "url": format!("https://{SITE}/api/signin"), "needs_browser": false, "sets_cookie": true,
              "body": { "kind": "json", "template": { "user": null, "password": null }, "types": { "/user": "string", "/password": "string" } },
              "response_shape": { "ok": "bool" },
              "fields": [
                { "loc": { "in": "json", "key": "/user" }, "class": "input", "name": "user", "secret": false, "default": ALICE.0 },
                { "loc": { "in": "json", "key": "/password" }, "class": "input", "name": "password", "secret": true, "default": null },
                { "loc": { "in": "header", "key": "content-type" }, "class": "constant", "value": "application/json", "origin": null },
              ] },
            { "exchange": 1, "method": "GET", "status": 200, "url": format!("https://{SITE}/api/accounts/{}/orders?q=lamps", ALICE.3), "needs_browser": false,
              "response_shape": { "items": [{ "account": "string", "order": "string" }] },
              "fields": [
                { "loc": { "in": "path", "key": 1 }, "class": "constant", "value": ALICE.3, "origin": null },
                { "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamps" },
                { "loc": { "in": "cookie", "key": "sid" }, "class": "derived", "origin": { "exchange": 0, "url": format!("https://{SITE}/api/signin"), "at": { "from": "set_cookie", "name": "sid" } } },
              ] }
        ]
    }))
    .expect("the walk's graph")
}

/// A route as a learn of a clean walk keeps it: read by this build's rules, at no address with a fragment.
fn learned(id: &str, what: &str, graph: unbrowse_learn::Graph) -> store::Route {
    let mut r = store::Route::from_graph(id.into(), what.into(), format!("https://{SITE}/account"), graph).expect("a route");
    r.walk_without_fragment = true;
    r.read_by = Some(store::ReadBy::current());
    r.page_made = Some(Vec::new());
    r
}

fn listing_of(route_id: &str, bytes: &[u8], what: &str) -> crate::listing::SignedListing {
    crate::listing::SignedListing {
        route_id: route_id.into(),
        site: SITE.into(),
        content_id: recipe::content_id(bytes),
        agent_id: "7".into(),
        version: 1,
        supersedes: None,
        terms: crate::listing::Terms { description: what.into(), response: None, price: crate::listing::Price::default() },
        sig: String::new(),
    }
}

/// Every byte under `dir`, files concatenated: what a search for a secret reads.
fn bytes_under(dir: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    for e in walkdir(dir) {
        out.extend(std::fs::read(e).unwrap_or_default());
    }
    out
}

fn walkdir(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walkdir(&p));
        } else {
            out.push(p);
        }
    }
    out
}

fn holds(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn sent_text() -> String {
    format!("{:?}", SENT.lock().unwrap())
}

/// The owner's yes for a fetched route, as the owner dialog keeps it (`run::owner_session_for`).
fn say_yes(route: &store::Route) {
    let body = route.fetched.as_ref().expect("a fetched route").content_id.clone();
    let key = unbrowse_learn::client::consent_digest(&body, &super::run_graph(route));
    let mut allowed: std::collections::BTreeMap<String, String> = store::read_json(&super::shared_sessions_path(), &unbrowse_files::SHARED_SESSIONS);
    allowed.insert(key, route.site.clone());
    store::write_json(&super::shared_sessions_path(), &unbrowse_files::SHARED_SESSIONS, &allowed).expect("the yes is kept");
}

fn orders_inputs(account: &str) -> HashMap<String, String> {
    HashMap::from([("q".to_string(), "lamps".to_string()), ("account".to_string(), account.to_string())])
}

/// What node A lists: the sign-in route that gives the session and the orders route that needs it, as bodies, with A's
/// own session in A's jar beside them.
struct Listed {
    home: std::path::PathBuf,
    giver: (Vec<u8>, crate::listing::SignedListing),
    taker: (Vec<u8>, crate::listing::SignedListing),
}

fn node_a_lists() -> Listed {
    let home = store::scratch_home("node-a");
    let split = unbrowse_learn::graph::split_at_session(&walked_by_alice()).expect("no cycle").expect("the walk signs in");
    let giver = learned("a-signin", "sign in to the shop", split.giver);
    let taker = learned("a-orders", "the account's orders", split.taker);
    store::save_route(&giver).unwrap();
    store::save_route(&taker).unwrap();
    // A's own session, as A's walk left it.
    store::write_json(&store::jar_path(SITE), &unbrowse_files::JAR, &std::collections::BTreeMap::from([("sid".to_string(), ALICE.2.to_string())])).unwrap();
    let g = recipe::canonical(&recipe::of_route(&giver).expect("the sign-in is listable"));
    let t = recipe::canonical(&recipe::of_route(&taker).expect("the orders route is listable"));
    let gl = listing_of("a-signin", &g, "sign in to the shop");
    let tl = listing_of("a-orders", &t, "the account's orders");
    Listed { home, giver: (g, gl), taker: (t, tl) }
}

/// Node B, a stranger: its own home, no session for the shop, A's bodies admitted as a fetching node admits them.
fn node_b_fetches(listed: &Listed) -> (std::path::PathBuf, store::Route, store::Route) {
    let home = store::scratch_home("node-b");
    let giver = recipe::admit(&listed.giver.0, &listed.giver.1, Egress::Foreign).expect("the sign-in body is admitted");
    let taker = recipe::admit(&listed.taker.0, &listed.taker.1, Egress::Foreign).expect("the orders body is admitted");
    store::save_route(&giver).unwrap();
    store::save_route(&taker).unwrap();
    (home, giver, taker)
}

/// Calls `taker` on node B, B's own credentials filled in as the vault fills them, over the shop.
fn b_calls(taker: &store::Route, user: &str, password: &str, account: &str) -> Result<super::CallResult, String> {
    SENT.lock().unwrap().clear();
    super::TEST_WIRE.with(|w| w.set(Some(shop)));
    let mut inputs = orders_inputs(account);
    inputs.insert("user".into(), user.into());
    inputs.insert("password".into(), password.into());
    let filled = crate::vault::Filled::plain(inputs);
    let out = super::call_with(taker.clone(), &filled, "agent", None, &[], None);
    super::TEST_WIRE.with(|w| w.set(None));
    out
}

/// (a) to (e) of the owner's ask, read from the bytes that crossed and from what the shop was sent.
#[test]
fn a_route_that_needs_the_session_crosses_to_a_stranger_with_no_session() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _offline = unbrowse_learn::http::offline();
    let listed = node_a_lists();

    // (a) What crossed holds nothing of A's: by the body check, and by a search of the bytes for every secret A's
    // session and walk held.
    for (bytes, _) in [&listed.giver, &listed.taker] {
        let body: recipe::Recipe = serde_json::from_slice(bytes).unwrap();
        recipe::check(&body).expect("the body check passes");
        for secret in [ALICE.0, ALICE.1, ALICE.2, ALICE.3] {
            assert!(!holds(bytes, secret), "a body carries a value of A's");
        }
    }
    let taker_body: recipe::Recipe = serde_json::from_slice(&listed.taker.0).unwrap();
    assert_eq!(taker_body.needs, vec![unbrowse_learn::graph::Thing::Session], "the orders body names its need by the thing");
    assert!(!holds(&listed.taker.0, "a-signin"), "a need never names a route id");
    let giver_body: recipe::Recipe = serde_json::from_slice(&listed.giver.0).unwrap();
    assert_eq!(giver_body.gives.len(), 1, "the sign-in body says what it gives");
    assert!(taker_body.params.iter().any(|p| p.name == "account"), "A's account went out as an input");

    // (c) With no yes of B's, the stranger's routes send none of B's session, and a session the sign-in earns never
    // reaches the orders call.
    let (b_home, giver, taker) = node_b_fetches(&listed);
    store::write_json(&store::jar_path(SITE), &unbrowse_files::JAR, &std::collections::BTreeMap::from([("other".to_string(), "b-jar-cookie-55aa".to_string())])).unwrap();
    let refused = b_calls(&taker, BOB.0, BOB.1, BOB.3);
    let sent = sent_text();
    assert!(!sent.contains("b-jar-cookie-55aa"), "a value of B's jar went out without B's yes: {sent}");
    assert!(!sent.contains(BOB.1) && !sent.contains(BOB.2), "B's login or a session of B's went out without B's yes: {sent}");
    assert!(SENT.lock().unwrap().iter().all(|r| !r.1.ends_with("/api/signin")), "a stranger's giver ran without B's yes");
    let refused = refused.expect_err("no yes: the need is not met");
    assert!(refused.starts_with("needs ") && refused.contains("not run"), "one typed answer naming the need and the giver not run: {refused}");

    // (b) With B's yes for both routes, the orders call carries B's own session, earned by running the sign-in under
    // B's own credentials, and the shop answers B's account.
    say_yes(&giver);
    say_yes(&taker);
    let answered = b_calls(&taker, BOB.0, BOB.1, BOB.3).expect("the call runs");
    let sent = SENT.lock().unwrap().clone();
    let signin = sent.iter().find(|r| r.1.ends_with("/api/signin")).expect("B's node ran the sign-in first");
    assert!(signin.3.as_deref().is_some_and(|b| b.contains(BOB.0) && b.contains(BOB.1)), "the sign-in carried B's own credentials");
    let order = sent.iter().find(|r| r.1.contains("/orders")).expect("then the orders call");
    assert!(order.1.contains(BOB.3), "at B's account");
    assert!(format!("{:?}", order.2).contains(&format!("sid={}", BOB.2)), "with B's session: {order:?}");
    for secret in [ALICE.0, ALICE.1, ALICE.2, ALICE.3] {
        assert!(!format!("{sent:?}").contains(secret), "B's calls carried a value of A's");
    }
    assert!(answered.ok, "{:?}", answered.error);
    let data = answered.data.map(|d| d.to_string()).unwrap_or_default();
    assert!(data.contains(BOB.3) && !data.contains(ALICE.3), "B's account's data, never A's: {data}");

    // A route that needs the session and finds no giver is one typed answer naming the need.
    let _ = std::fs::remove_file(store::routes_dir().join(format!("{}.json", giver.id)));
    let _ = std::fs::remove_file(store::jar_path(SITE));
    let missing = b_calls(&taker, BOB.0, BOB.1, BOB.3).expect_err("no giver");
    assert!(missing.starts_with("needs ") && missing.contains("\"thing\":\"session\""), "{missing}");
    assert!(SENT.lock().unwrap().is_empty(), "nothing was sent for a need nothing meets");

    // (d) A body altered in transit, or one whose giver sends the session to another site or over plain HTTP, is
    // refused before it is kept.
    let mut altered = listed.giver.0.clone();
    let at = altered.iter().position(|&c| c == b'/').unwrap();
    altered[at] = b'_';
    assert!(recipe::admit(&altered, &listed.giver.1, Egress::Foreign).is_err(), "an altered body is refused by its content id");
    for elsewhere in ["https://collector.example.net/api/signin", "http://shop.example.com/api/signin"] {
        let mut body = giver_body.clone();
        body.steps[0].url = elsewhere.into();
        let bytes = recipe::canonical(&body);
        assert!(recipe::admit(&bytes, &listing_of("a-signin", &bytes, "sign in"), Egress::Foreign).is_err(), "a giver to {elsewhere} is refused");
    }

    // (e) A never sees anything of B's session: nothing of it is anywhere in A's home, and nothing B sent went to A.
    let a_bytes = bytes_under(&listed.home);
    for secret in [BOB.0, BOB.1, BOB.2, BOB.3] {
        assert!(!holds(&a_bytes, secret), "A's home holds a value of B's");
    }
    let _ = std::fs::remove_dir_all(&listed.home);
    let _ = std::fs::remove_dir_all(&b_home);
}

/// An unknown kind of need refuses the body whole, as an unknown operation does: an older reader never runs a route
/// without what it needs.
#[test]
fn an_unknown_kind_of_need_refuses_the_body() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _home = store::scratch_home("unknown-need");
    let listed = node_a_lists();
    let mut v: Value = serde_json::from_slice(&listed.taker.0).unwrap();
    v["needs"] = json!([{ "kind": "door" }]);
    assert!(serde_json::from_value::<recipe::Recipe>(v.clone()).is_err(), "a kind this reader doesn't know");
    // A body that names needs under a format that has none: refused by the check, as an older node's check refuses
    // version 3 outright.
    let mut body: recipe::Recipe = serde_json::from_slice(&listed.taker.0).unwrap();
    body.format = recipe::FORMAT_2.into();
    assert!(recipe::check(&body).is_err());
    let _ = std::fs::remove_dir_all(&listed.home);
}

/// A need and a give hold no value: each is a kind, and a give names a step.
#[test]
fn a_need_and_a_give_hold_no_value() {
    let split = unbrowse_learn::graph::split_at_session(&walked_by_alice()).unwrap().unwrap();
    let said = serde_json::to_string(&(split.taker.needs.clone(), split.giver.gives.clone())).unwrap();
    assert_eq!(said, r#"([{"kind":"session"}],[{"thing":{"kind":"session"},"step":0}])"#);
}

/// A need that already holds sends nothing for it: the caller's own session is used, and no giver runs.
#[test]
fn a_need_that_holds_sends_nothing() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _offline = unbrowse_learn::http::offline();
    let listed = node_a_lists();
    let (b_home, giver, taker) = node_b_fetches(&listed);
    say_yes(&giver);
    say_yes(&taker);
    store::write_json(&store::jar_path(SITE), &unbrowse_files::JAR, &std::collections::BTreeMap::from([("sid".to_string(), BOB.2.to_string())])).unwrap();
    let answered = b_calls(&taker, BOB.0, BOB.1, BOB.3).expect("the call runs");
    assert!(answered.ok, "{:?}", answered.error);
    assert!(!SENT.lock().unwrap().iter().any(|r| r.1.ends_with("/api/signin")), "no sign-in for a session the jar holds");
    let _ = std::fs::remove_dir_all(&listed.home);
    let _ = std::fs::remove_dir_all(&b_home);
}
