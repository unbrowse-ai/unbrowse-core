//! End to end: the clean re-run. A route learned from the agent's browsing is run again over
//! plain HTTP in a fresh session with new inputs. The test shop checks every value it receives,
//! so a replay only succeeds when the graph's sources are right.

mod common;

use std::collections::HashMap;

use common::agent::browser;
use common::flow::{browse, checkout_request, Run};
use common::shop;
use unbrowse_learn::provenance::At;
use unbrowse_learn::{build, replay_http, Class, Loc, ReplayError};

fn inputs(user: &str, query: &str, note: &str) -> HashMap<String, String> {
    HashMap::from([
        ("#user".into(), user.into()),
        // A secret: in the node this comes from the user's vault, never from the graph.
        ("#pass".into(), format!("pw-{user}")),
        ("#q".into(), query.into()),
        ("#note".into(), note.into()),
    ])
}

macro_rules! needs_browser {
    () => {
        if browser().is_none() {
            eprintln!("skipped: build the agent-browser fork or set UNBROWSE_BROWSER");
            return;
        }
    };
}

#[test]
fn http_replay_adds_to_cart_for_a_new_user_and_query() {
    needs_browser!();
    let base = shop::start();
    let a = browse(&base, "replay-cart", &Run { user: "alice", query: "red shoes", note: "-" });
    let target = a.trace.exchanges[a.triggered_by("click", ".add")[0]].url.to_string();
    let g = build(&[a.trace], |e| e.url.as_str() == target).unwrap();
    assert!(!g.provisional, "every value in add-to-cart is sourced, so one sighting is enough");

    // A different user, a different search: every token, cookie and ID must come from the new
    // responses, or the shop refuses the request.
    let run = replay_http(&g, &inputs("erin", "purple socks", "-")).unwrap();
    let paths: Vec<String> = run.steps.iter().map(|(u, _)| u.split_once("//").unwrap().1.split_once('/').unwrap().1.to_string()).collect();
    assert_eq!(paths, ["", "api/guest", "api/login", "api/search?q=purple+socks", "api/cart"]);
    let body: serde_json::Value = serde_json::from_str(run.target.response_body.as_deref().unwrap()).unwrap();
    assert!(body["cartId"].as_str().unwrap().starts_with("c_"));
}

#[test]
fn http_replay_fails_when_a_source_is_wrong() {
    needs_browser!();
    let base = shop::start();
    let a = browse(&base, "replay-wrong", &Run { user: "alice", query: "red shoes", note: "-" });
    let target = a.trace.exchanges[a.triggered_by("click", ".add")[0]].url.to_string();
    let mut g = build(&[a.trace], |e| e.url.as_str() == target).unwrap();

    // Point the cart's CSRF token at the wrong text on the first page.
    let cart = g.steps.last_mut().unwrap();
    let csrf = cart.fields.iter_mut().find(|f| f.loc == Loc::Header("x-csrf".into())).unwrap();
    let Class::Derived { origin } = &mut csrf.class else { panic!() };
    origin.at = At::Text { before: "<title>".into(), after: "<".into(), nth: 0 };

    match replay_http(&g, &inputs("erin", "purple socks", "-")) {
        Err(ReplayError::Failed { status: 403, body, .. }) => assert!(body.contains("bad csrf"), "{body}"),
        other => panic!("expected the shop to refuse, got {other:?}"),
    }
}

#[test]
fn http_replay_refuses_a_value_the_page_computes() {
    needs_browser!();
    let base = shop::start();
    let a = browse(&base, "replay-refuse", &Run { user: "alice", query: "red shoes", note: "door" });
    let target = checkout_request(&a);
    let g = build(&[a.trace], |e| e.url.as_str() == target).unwrap();
    match replay_http(&g, &inputs("erin", "purple socks", "door")) {
        Err(ReplayError::Unconfirmed { step: 6, loc: Loc::Header(h), .. }) => assert!(h == "x-sig" || h == "x-ts"),
        other => panic!("expected an unconfirmed value at checkout, got {other:?}"),
    }
}

#[test]
fn the_published_graph_holds_no_inputs_or_secrets() {
    needs_browser!();
    let base = shop::start();
    let a = browse(&base, "replay-secret", &Run { user: "alice", query: "red shoes", note: "leave at door" });
    let target = checkout_request(&a);
    let g = build(&[a.trace], |e| e.url.as_str() == target).unwrap();
    let published = serde_json::to_string(&g).unwrap();
    for typed in ["alice", "pw-alice", "red shoes", "red%20shoes", "red+shoes", "leave at door"] {
        assert!(!published.contains(typed), "the graph leaks `{typed}`");
    }
}
