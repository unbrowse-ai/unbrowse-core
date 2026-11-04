use std::sync::atomic::AtomicBool;

use unbrowse_learn::goal;
use unbrowse_learn::identity::site_of;
use unbrowse_learn::trace::{Exchange, Input};
use unbrowse_learn::walk::trace_from_walk;

use super::*;
use crate::store;
use crate::sync::Locked;

/// The rule's pick from a walk already recorded, without a browser: `UNBROWSE_WALK` is a capture log
/// (`…/learn_<id>.jsonl`), `UNBROWSE_URL` the page it walked, `UNBROWSE_GOAL` the goal. Prints every candidate
/// with its score and what its answer holds, then the pick.
#[test]
fn two_pages_of_one_goal_differ_where_they_are_asked_for_different_things() {
    let earlier = ["https://shop.example/c/shoes/item/a1b2c3/red-runner/".to_string()];
    let got = with_other_pages("https://shop.example/c/hats/item/z9y8x7/wool-cap/", Vec::new(), &earlier);
    assert_eq!(
        got,
        [("c".to_string(), "hats".to_string()), ("item".to_string(), "z9y8x7".to_string()), ("part4".to_string(), "wool-cap".to_string())]
    );
    // What the walk found already stays as it was named when the other pages add nothing.
    let found = vec![("q".to_string(), "hats".to_string())];
    assert_eq!(with_other_pages("https://shop.example/c/hats/", found.clone(), &["https://shop.example/c/shoes/".to_string()][..0]), found);
    // A page of another shape, or on another host, says nothing.
    assert!(with_other_pages("https://shop.example/c/hats/item/z9y8x7/", Vec::new(), &earlier).is_empty());
    assert!(with_other_pages("https://other.example/c/hats/item/z9y8x7/wool-cap/", Vec::new(), &earlier).is_empty());
}

#[test]
#[ignore = "a probe: reads the walk UNBROWSE_WALK names"]
fn pick_from_a_recorded_walk() {
    let (Ok(log), Ok(url), Ok(goal)) = (std::env::var("UNBROWSE_WALK"), std::env::var("UNBROWSE_URL"), std::env::var("UNBROWSE_GOAL")) else { return };
    let log = std::path::PathBuf::from(log);
    let session = log.file_stem().unwrap().to_string_lossy().into_owned();
    let trace = trace_from_walk(log.parent().unwrap(), &session).expect("a walk");
    let site = site_of(url::Url::parse(&url).unwrap().host_str().unwrap());
    let view = view_of("offline", &url, &site, &trace, 0);
    let (in_path, _) = path_inputs(&url, &goal, &trace);
    let values: Vec<String> = walk_inputs(&url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(&trace, &view, &goal, &values, &[]);
    let fields = goal::fields(&goal);
    println!("{url}  asked={values:?}  door={} of {}", trace.door(&site).len(), trace.exchanges.len());
    for (score, i, noise, _) in scores.iter().take(15) {
        let c = view.candidates.iter().find(|c| c.index == *i).unwrap();
        let h = holding_of(&trace.exchanges[*i], &fields, &values);
        println!("  {score:6.1} {}{} {} {} | {}", if *noise { "noise " } else { "" }, c.method, c.host, bare(&c.path), h.said() + if h.has_shapes() { "" } else { " [missing a shaped field]" });
    }
    match rule_pick(&trace, &view, &goal, &values, scores) {
        Ok((i, reasons)) => println!("PICK {} {}{}  ({})", trace.exchanges[i].method, trace.exchanges[i].url.host_str().unwrap(), trace.exchanges[i].url.path(), reasons.join("; ")),
        Err(e) => match document_answer(&trace).filter(|&i| fails_goal(&trace.exchanges[i], &goal, &url, &values, &landed(&trace)).is_none()) {
            Some(i) => println!("PICK {} {}{}  (the page itself)", trace.exchanges[i].method, trace.exchanges[i].url.host_str().unwrap(), trace.exchanges[i].url.path()),
            None => println!("NONE {e}"),
        },
    }
}

/// A scrubbed cut of a walk the node recorded (`tests/fixtures/walks`), as a browsing session.
fn cut(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/walks").join(name)).expect("the cut")
}

/// The walk that exposed it: a company's reviews page opened signed out. Its own document shows the reviews; beside
/// it the page's scripts fetched a session recorder's config, a sign-in widget's status and the sign-up modal's
/// markup, which names the company and the word reviews in its prompt and is bigger than all of them. None of
/// those says anything the page showed; the page itself does.
#[test]
fn a_call_whose_answer_carries_nothing_the_page_showed_never_wins() {
    store::scratch_home("shown");
    let session = browsed_session(&cut("reviews-page-signed-out.jsonl")).unwrap();
    let out = learn_from_session(&session, "glassdoor.sg", Some("read a company's Glassdoor reviews"), 1793599310.0, 1793599310.0, 1793599312.53, "w", &no_eye, None).unwrap();
    let Outcome::Route { route, .. } = out else { panic!("the page itself answers") };
    assert_eq!((route.site.as_str(), route.method.as_str()), ("www.glassdoor.sg", "GET"), "{}", route.path);
    assert!(route.path.starts_with("/Reviews/"), "the page, not {}", route.path);
}

/// The same walk's search page, read from after its document loaded (the part of the log a later learn reads): the
/// page's own calls left are its search suggestions, a session recorder's config on the recorder's host and a
/// sign-in widget's status on the widget's. Neither vendor's host is the site's, the site never declared either,
/// and neither answer says what the page showed or sends what it was asked for: neither is kept for the page.
#[test]
fn a_call_to_a_host_the_site_never_declared_is_its_answer_only_when_it_says_what_the_page_showed() {
    store::scratch_home("vendor");
    let log: String = cut("search-results-page.jsonl").lines().filter(|l| !l.contains(r#""resourceType": "Document""#)).collect::<Vec<_>>().join("\n");
    let session = browsed_session(&log).unwrap();
    // With no goal stated, the biggest answer the rule scores best: the recorder's config, on main.
    let out = learn_from_session(&session, "glassdoor.sg", None, 1793599267.0, 1793599267.0, 1793599280.09, "w", &no_eye, None).unwrap();
    let Outcome::Route { route, .. } = out else { panic!("the site's own suggestions answer the page") };
    assert_eq!(route.site, "www.glassdoor.sg", "a vendor's call was kept for the page: {} {}", route.site, route.path);
    let out = learn_from_session(&session, "glassdoor.sg", Some("read a company's Glassdoor reviews"), 1793599267.0, 1793599267.0, 1793599280.09, "w", &no_eye, None).unwrap();
    if let Outcome::Route { route, .. } = out {
        assert_eq!(route.site, "www.glassdoor.sg", "a vendor's call was kept for the page: {} {}", route.site, route.path);
    }
}

/// The check against another site's walk: a travel site's front page, with its ad exchange's price floors (a big
/// JSON, the biggest answer the page loaded) and a messaging vendor's config, whose categories share a few single
/// words with the page's tabs. Neither says what the page showed.
#[test]
fn an_ad_config_on_another_site_never_wins_either() {
    store::scratch_home("ads");
    let session = browsed_session(&cut("front-page-with-ad-config.jsonl")).unwrap();
    let out = learn_from_session(&session, "tripadvisor.com", None, 1793133661.6, 1793133661.6, 1793135035.8, "w", &no_eye, None).unwrap();
    if let Outcome::Route { route, .. } = out {
        assert_eq!(route.site, "www.tripadvisor.com", "a vendor's call was kept for the page: {} {}", route.site, route.path);
    }
}

/// The learner's pick for each flow of a browsing the node recorded, without a browser: `REPRO_LOG` is a site's
/// browse log (`~/.unbrowse/browse/browse_<site>.jsonl`, read only), `REPRO_SITE` its site, `REPRO_GOAL` the goal
/// (none when unset). Each stretch between two of the agent's steps is read as a flow, and its pick printed.
#[test]
#[ignore = "a probe: reads the browse log REPRO_LOG names"]
fn pick_from_a_recorded_browsing() {
    let (Ok(log), Ok(site)) = (std::env::var("REPRO_LOG"), std::env::var("REPRO_SITE")) else { return };
    let goal = std::env::var("REPRO_GOAL").ok();
    store::scratch_home("repro");
    let raw = std::fs::read_to_string(log).unwrap();
    let session = browsed_session(&raw).unwrap();
    let navs: Vec<f64> = session.actions.iter().filter(|a| a.kind != "read").map(|a| a.t).collect();
    for w in navs.windows(2) {
        let (since, until) = (w[0] - 0.5, w[1] - 0.01);
        let out = learn_from_session(&session, &site, goal.as_deref(), since, since, until, "w", &|e| if let Eye::Scored { candidates, .. } = e { for c in candidates { eprintln!("    {:6.1} {} {} {}{}", c.score, c.method, c.host, c.path, if c.noise { " noise" } else { "" }); } }, None);
        match out {
            Ok(Outcome::Route { route, by, .. }) => println!("{since}..{until}: ROUTE by {by}: {} {} {} inputs={:?}", route.method, route.site, route.path, route.inputs.iter().map(|i| &i.name).collect::<Vec<_>>()),
            Ok(Outcome::Nothing(w)) => println!("{since}..{until}: nothing: {w}"),
            Ok(Outcome::Unsent(w)) => println!("{since}..{until}: unsent: {w}"),
            Err(e) => println!("{since}..{until}: err {e}"),
        }
    }
}

fn walked(method: &str, url: &str, body: &str, doc: bool) -> Exchange {
    Exchange {
        method: method.into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(body.into()),
        response_mime: if doc { "text/html".into() } else { "application/json".into() },
        resource_type: Some(if doc { "Document" } else { "XHR" }.into()),
        main_frame: Some(true),
    }
}

/// The rule's pick for `goal` from a walk of `url` that saw `exchanges`, as `pick_and_keep` makes it.
fn picked(url: &str, goal: &str, exchanges: Vec<Exchange>) -> Result<String, String> {
    let trace = Trace { exchanges, inputs: Vec::new() };
    let site = site_of(url::Url::parse(url).unwrap().host_str().unwrap());
    let view = view_of("t", url, &site, &trace, 0);
    let (in_path, _) = path_inputs(url, goal, &trace);
    let values: Vec<String> = walk_inputs(url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(&trace, &view, goal, &values, &[]);
    rule_pick(&trace, &view, goal, &values, scores).map(|(i, _)| format!("{} {}", trace.exchanges[i].method, trace.exchanges[i].url.path()))
}

/// A call an agent rejected for a page (`unbrowse_judge`) is never the learner's pick for it again: the learner keeps
/// its next pick instead, whatever the rule scored highest. The rejected call is matched by its route's template,
/// so another value in its query is the same call.
/// The walk that exposed it: a library's search page fills itself from the site's own search API, which passes
/// the page's address along (`client_url=`) for its logs. That call answers the search (its records say back the
/// query); a third-party call carrying the address with nothing to show is still only reporting the page.
#[test]
fn the_sites_own_search_that_passes_the_page_along_still_answers_it() {
    let url = "https://lib.example/search?query=apollo%2011";
    let hits = serde_json::json!({ "user_query": "apollo 11", "hits": (0..5).map(|i| serde_json::json!({ "title": format!("Apollo 11 film {i}"), "identifier": format!("apollo-{i}") })).collect::<Vec<_>>() }).to_string();
    let got = picked(url, "search library items", vec![
        walked("GET", url, "<html><body><app-root></app-root></body></html>", true),
        walked("GET", "https://ads.example/bid?page=https%3A%2F%2Flib.example%2Fsearch%3Fquery%3Dapollo%252011", r#"{"seatbid":[]}"#, false),
        walked("GET", "https://lib.example/services/search/page?user_query=apollo+11&client_url=https%3A%2F%2Flib.example%2Fsearch%3Fquery%3Dapollo%252011", &hits, false),
    ]);
    assert_eq!(got.as_deref(), Ok("GET /services/search/page"));
}

/// A site that challenges a cold browser loads the page twice: the challenge's interstitial (empty, replaced at
/// once), then the page. The route is the copy that answered, never the empty first load, even though both sent
/// what was asked.
#[test]
fn a_page_loaded_behind_a_challenge_is_learned_from_the_load_that_answered() {
    let url = "https://pkg.example/search/?q=requests";
    let challenge = walked("GET", url, "", true);
    let page = walked("GET", url, "<html><body><h1>requests</h1><ul><li>requests 2.32</li></ul></body></html>", true);
    let trace = Trace { exchanges: vec![challenge, page.clone()], inputs: Vec::new() };
    let (first, cursors) = first_of_repeats(&trace, &page);
    assert!(first.response_body.as_deref().is_some_and(|b| b.contains("requests 2.32")), "the load that answered");
    assert!(cursors.is_empty());
}

#[test]
fn a_call_an_agent_rejected_is_passed_over_for_the_next_pick() {
    let url = "https://shop.example/search?q=desk%20lamp";
    let goal = "search shop listings";
    let records = |kind: &str| {
        serde_json::json!({ "results": (0..6).map(|i| serde_json::json!({ "id": i, "title": format!("desk lamp {kind} {i}"), "price": format!("${i}.99"),
            "url": format!("https://shop.example/item/{kind}{i}") })).collect::<Vec<_>>() }).to_string()
    };
    let exchanges = vec![
        walked("GET", url, "<html><body>desk lamp results</body></html>", true),
        walked("GET", "https://shop.example/api/carousel?q=desk%20lamp", &records("carousel"), false),
        walked("GET", "https://shop.example/api/search?q=desk%20lamp", &records("listing"), false),
    ];
    let trace = Trace { exchanges: exchanges.clone(), inputs: Vec::new() };
    let first = picked(url, goal, exchanges).expect("a pick");
    let at = trace.exchanges.iter().position(|e| format!("{} {}", e.method, e.url.path()) == first).unwrap();
    // The agent rejects that call, as its route's template: a later walk sends another value in its query.
    let template = format!("{}://{}{}?q={{q}}", trace.exchanges[at].url.scheme(), trace.exchanges[at].url.host_str().unwrap(), trace.exchanges[at].url.path());
    let rejected: unbrowse_learn::Step = serde_json::from_value(serde_json::json!({ "exchange": at, "method": "GET", "status": 200, "url": template,
        "needs_browser": false, "response_shape": {}, "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "desk lamp" }] }))
        .unwrap();
    let site = site_of("shop.example");
    let mut view = view_of("t", url, &site, &trace, 0);
    pass_over(&mut view, &trace, std::slice::from_ref(&rejected));
    assert!(!view.candidates.iter().any(|c| c.index == at), "the rejected call is no candidate");
    let (in_path, _) = path_inputs(url, goal, &trace);
    let values: Vec<String> = walk_inputs(url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(&trace, &view, goal, &values, &[]);
    let next = rule_pick(&trace, &view, goal, &values, scores).map(|(i, _)| i);
    assert!(next.as_ref().is_ok_and(|i| *i != at), "the next pick is another call: {next:?}");
    // The same call with another search in its query is still the rejected one.
    let mut other = trace.exchanges[at].clone();
    other.url.set_query(Some("q=office%20chair"));
    assert!(is_rejected(std::slice::from_ref(&rejected), &other));
    other.method = "POST".into();
    assert!(!is_rejected(std::slice::from_ref(&rejected), &other), "another method is another call");
    // A piece the route fills from the session or an earlier answer takes any value; a fixed query value doesn't.
    let step = |url: &str| -> unbrowse_learn::Step {
        serde_json::from_value(serde_json::json!({ "exchange": 0, "method": "GET", "status": 200, "url": url, "needs_browser": false, "response_shape": {}, "fields": [] })).unwrap()
    };
    let flags = step("https://shop.example/api/v1/raw/{path[4]}/s?term={term}&state=IA");
    let at = |u: &str| url::Url::parse(u).unwrap();
    assert!(same_call(&flags, "GET", &at("https://shop.example/api/v1/raw/x9f/s?term=lego&state=IA&visitor=1")));
    assert!(!same_call(&flags, "GET", &at("https://shop.example/api/v1/raw/x9f/s?term=lego&state=CA")), "another fixed value is another call");
    assert!(!same_call(&flags, "GET", &at("https://shop.example/api/v1/raw/x9f/t?term=lego")), "another path is another call");
}

/// A settings file names every word somewhere deep inside it, and on/off switches named for them: it holds none of
/// the goal's fields. The list of priced records does.
#[test]
fn a_config_that_names_every_word_deep_inside_never_wins() {
    let goal = "get the live price of a coin on this exchange's price page";
    let config = serde_json::json!({"integrations": {"Tracker": {"livePriceEnabled": true, "coinPage": false, "exchangeView": true,
        "settings": {"priceExperiment": "variant-b", "pageType": "coin"}}}, "plan": {"track": {"__default": {"enabled": true}}}});
    let assets: Vec<serde_json::Value> = ["Bitcoin", "Ether", "Solana", "Dogecoin"].iter().enumerate()
        .map(|(i, n)| serde_json::json!({"name": n, "symbol": format!("C{i}"), "price": format!("{}.50", 100 * (i + 1))})).collect();
    let got = picked("https://ex.example/prices/bitcoin", goal, vec![
        walked("GET", "https://ex.example/prices/bitcoin", "<html><body>Bitcoin</body></html>", true),
        walked("GET", "https://cdn.tags.example/v1/projects/abc/settings", &serde_json::json!(config).to_string().clone(), false),
        walked("GET", "https://api.ex.example/markets/all/assets", &serde_json::json!({"result": {"data": assets}}).to_string(), false),
    ]);
    assert_eq!(got.as_deref(), Ok("GET /markets/all/assets"));
}

/// A page's words for prices ("{price} for orders over {threshold}", `"price_label": "Price"`) are labels: a
/// phrasebook answers no goal that asks for prices.
#[test]
fn a_label_for_a_price_is_not_a_price() {
    let phrases = serde_json::json!({"from_price": "Starting at {price}", "price_label": "Price", "free_over": "Free for orders over $35 with a card",
        "price_per_item": "/piece", "delivery_price": "From {price}"});
    let got = picked("https://shop.example/search/?q=desk", "search shop products with price", vec![
        walked("GET", "https://shop.example/search/?q=desk", "<html><body>Search</body></html>", true),
        walked("GET", "https://shop.example/data/phrase/en-US.json", &phrases.to_string(), false),
    ]);
    assert!(got.is_err(), "{got:?}");
}

/// A goal for one thing, on a page that names it, is answered by the call for that thing, not by a call for a
/// part of it, however much the part says the name back.
#[test]
fn the_item_itself_beats_a_part_of_it() {
    let downloads: Vec<serde_json::Value> = (0..5).map(|i| serde_json::json!({"crate": "serde", "version": i, "downloads": 10 * i})).collect();
    let got = picked("https://crates.example/crates/serde", "get a crate's details", vec![
        walked("GET", "https://crates.example/api/v1/crates/serde/downloads", &serde_json::json!({"version_downloads": downloads}).to_string(), false),
        walked("GET", "https://crates.example/api/v1/crates/serde", &serde_json::json!({"crate": {"name": "serde", "description": "A serialization framework", "downloads": 9}, "versions": [{"num": "1"}, {"num": "2"}, {"num": "3"}]}).to_string(), false),
    ]);
    assert_eq!(got.as_deref(), Ok("GET /api/v1/crates/serde"));
}

/// A list of other things that each mention the coin (bots trading it) loses to the call that asks for the coin's
/// price by itself, and to an answer that names the coin as its own (asked for by another name).
#[test]
fn a_list_that_mentions_the_item_loses_to_the_call_for_it() {
    let goal = "get the live price of a coin on this exchange's price page";
    let bots: Vec<serde_json::Value> = (0..15).map(|i| serde_json::json!({"symbol": "btcusdt", "minPrice": format!("{}", 60000 + i), "maxPrice": "90000"})).collect();
    let bots = walked("GET", "https://ex.example/v1/robots/recommended?symbol=btcusdt", &serde_json::json!({"data": bots}).to_string(), false);
    let got = picked("https://ex.example/price/btc/", goal, vec![
        bots.clone(),
        walked("GET", "https://ex.example/v1/market/queryPriceInfo?currency=btc", &serde_json::json!({"code": 200, "data": {"price": "78025.9", "change": "0.4", "high": "79100.2", "low": "77002.5"}}).to_string(), false),
    ]);
    assert_eq!(got.as_deref(), Ok("GET /v1/market/queryPriceInfo"));
    let got = picked("https://ex.example/prices/bitcoin", goal, vec![
        bots,
        walked("GET", "https://ex.example/api/details/BTCUSD/1m", &serde_json::json!({"symbol": "BTCUSD", "toDisplayName": "Bitcoin", "lastPrice": "78025.9"}).to_string(), false),
    ]);
    assert_eq!(got.as_deref(), Ok("GET /api/details/BTCUSD/1m"));
}

/// Whoever picks, a call is kept only when its answer names what the page is about and holds the goal's priced
/// field: a settings file with a price-named number, and a list of other coins, answer nothing about bitcoin.
#[test]
fn a_kept_call_names_what_the_page_is_about() {
    let goal = "read live BTC price on this exchange's price page";
    let settings = walked("GET", "https://cdn.tags.example/v1/projects/abc/settings", &serde_json::json!({"plan": {"priceTier": 3, "pageSize": 20, "region": "eu", "flags": ["a", "b"]}}).to_string(), false);
    let others: Vec<serde_json::Value> = ["Solana", "Cardano", "Tron", "Litecoin", "Polkadot"].iter().map(|n| serde_json::json!({"name": n, "price": "1.5"})).collect();
    let others = walked("GET", "https://api.ex.example/v1/trending", &serde_json::json!({"data": others}).to_string(), false);
    assert!(fails_goal(&settings, goal, "https://ex.example/prices/bitcoin", &[], "").is_some());
    assert!(fails_goal(&others, goal, "https://ex.example/prices/bitcoin", &[], "").is_some());
    let btc = walked("GET", "https://api.ex.example/v1/ticker?pair=BTCUSD", &serde_json::json!({"pair": "BTCUSD", "name": "Bitcoin", "last_price": "77950.1"}).to_string(), false);
    assert_eq!(fails_goal(&btc, goal, "https://ex.example/prices/bitcoin", &[], ""), None);
    assert!(picked("https://ex.example/prices/bitcoin", goal, vec![settings, others]).is_err(), "nothing passes: the page needs browsing");
}

/// A goal for a list that spells names in capitals is answered by a list that names every one of them, and a
/// handful of settings with a price-named key is no list.
#[test]
fn a_list_answers_every_name_the_goal_spells() {
    let goal = "read live crypto prices for BTC ETH DOGE";
    let rows = |names: &[&str]| -> String {
        serde_json::json!({"data": names.iter().map(|n| serde_json::json!({"symbol": n, "price": "2.5"})).collect::<Vec<_>>()}).to_string()
    };
    let partial = walked("GET", "https://ex.example/api/etf", &rows(&["BTC", "ETH", "IBIT", "FBTC", "ARKB"]), false);
    let all = walked("GET", "https://ex.example/api/markets", &rows(&["BTC", "ETH", "SOL", "XRP", "DOGE", "ADA"]), false);
    assert!(fails_goal(&partial, goal, "https://ex.example/prices", &[], "").is_some());
    assert_eq!(fails_goal(&all, goal, "https://ex.example/prices", &[], ""), None);
    let config = walked("GET", "https://ex.example/api/config", &rows(&["A", "B", "C"]), false);
    assert!(fails_goal(&config, "list crypto prices with name and price", "https://ex.example/prices", &[], "").is_some());
}

/// A path is read by its words: `read` names nothing in `unread-message-count`.
#[test]
fn a_path_is_read_by_its_words() {
    assert_eq!(path_words("/priapi/v1/assistant/session/unread-message-count"), ["priapi", "v1", "assistant", "session", "unread", "message", "count"]);
    assert!(!path_words("/v1/unread-message-count").iter().any(|w| w.starts_with("read")));
    assert!(names_it("{\"symbol\": \"btcusdt\"}", "btc") && !names_it("the method", "eth"));
}

/// Like `picked`, but with the document fallback `pick_and_keep` applies when no call answers.
fn picked_full(url: &str, goal: &str, exchanges: Vec<Exchange>) -> Result<String, String> {
    let trace = Trace { exchanges, inputs: Vec::new() };
    let site = site_of(url::Url::parse(url).unwrap().host_str().unwrap());
    let view = view_of("t", url, &site, &trace, 0);
    let (in_path, _) = path_inputs(url, goal, &trace);
    let values: Vec<String> = walk_inputs(url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(&trace, &view, goal, &values, &[]);
    let i = match rule_pick(&trace, &view, goal, &values, scores) {
        Ok((i, _)) => i,
        Err(e) => document_answer(&trace).ok_or(e)?,
    };
    Ok(format!("{} {}", trace.exchanges[i].method, trace.exchanges[i].url.path()))
}

/// A server-rendered page is its own answer: no call carries the goal words, but the page the agent opened
/// serves the content, so its GET is kept as the route. A bare login page, with little content, is not — it
/// needs interaction (the Hacker News front page vs a login form) (#1 of the QA report).
#[test]
fn a_server_rendered_page_is_its_own_route() {
    // The HN front page: one GET, many story links, no API call. No word of "top stories" in it.
    let stories: String = (0..30).map(|i| format!("<tr><td><a href='https://news.ycombinator.com/item?id={i}'>A deep dive into widget number {i}</a></td></tr>")).collect();
    let hn = walked("GET", "https://news.ycombinator.com/", &format!("<html><body><table>{stories}</table></body></html>"), true);
    assert_eq!(picked_full("https://news.ycombinator.com/", "top stories", vec![hn]).as_deref(), Ok("GET /"));

    // A login form: a GET with a couple of links and a password field, little content. It needs typing, so it
    // stays browse, not a route.
    let login = walked("GET", "https://the-internet.herokuapp.com/login", r#"<html><body><h2>Login Page</h2><form><input type="text"/><input type="password"/><button>Login</button></form><a href="/">home</a></body></html>"#, true);
    assert!(picked_full("https://the-internet.herokuapp.com/login", "sign in", vec![login]).is_err(), "a bare login form is not a document route");
}

fn card(name: &str, price: &str) -> serde_json::Value {
    serde_json::json!({"productCard": {"infoFields": [{"text": name}, {"text": format!("From {price}")}]}})
}

/// A search page and a promoted widget beside it both answer with priced things, and the widget's call even
/// says "search" and is the walk's favourite by the old score. Only the page's records say back what was searched
/// for, so only the page answers the goal (the walk of a marketplace's search, where the widget won).
#[test]
fn the_call_whose_records_say_back_the_search_wins() {
    let url = "https://www.market.example/search/iphone%2015";
    let goal = "search listings for a product, return listing title and price";
    let widget = serde_json::json!({"results": (0..12).map(|i| card(&format!("Phone {i}"), "S$828")).collect::<Vec<_>>()});
    let mut widget = walked("POST", "https://www.market.example/api/certified-search/", &widget.to_string(), false);
    widget.request_body = Some(r#"{"query":"iphone 15"}"#.into());
    let state = serde_json::json!({"Search": {"results": (0..40).map(|i| card(&format!("iPhone 15 {i}GB"), "S$650")).collect::<Vec<_>>()}});
    let page = walked("GET", "https://www.market.example/search/iphone%2015/", &format!(r#"<html><body><script id="state" type="application/json">{state}</script></body></html>"#), true);
    assert_eq!(picked(url, goal, vec![page, widget]).as_deref(), Ok("GET /search/iphone%2015/"));
}

/// Suggestions for the search box say the search back but carry no prices, so a goal asking for prices is never
/// answered by them; the results page, which shows a price per item, is (the walk of a resale catalog).
#[test]
fn an_answer_without_the_goals_prices_is_never_kept_for_it() {
    let url = "https://www.resale.example/catalog?search_text=nike";
    let goal = "search items, return item title and price";
    let suggestions = serde_json::json!({"results": [{"title": "nike women"}, {"title": "nike men"}, {"title": "nike kids"}, {"title": "nike shoes"}]});
    let suggest = || walked("GET", "https://api.resale.example/search-bar/suggestions?search_text=nike", &suggestions.to_string(), false);
    let items: String = (0..20).map(|i| format!("<div><a href=\"/items/{i}\">Nike tee {i}</a><span>${i}.00</span></div>")).collect();
    let page = walked("GET", url, &format!("<html><body>{items}</body></html>"), true);
    assert_eq!(picked(url, goal, vec![page, suggest()]).as_deref(), Ok("GET /catalog"));
    assert!(picked(url, goal, vec![suggest()]).is_err(), "suggestions alone answer nothing that asks for prices");
}

/// A page is judged by the answer its route gives (`page::answer`): its JSON state when that holds what the page
/// shows, else what it renders. A page whose state is a scrap of config (the walk of a big store's results page,
/// kept and then answering with 369 bytes of handler settings) answers with the products it renders, and a state
/// that holds the page answers with itself, prices or none.
#[test]
fn a_page_is_judged_by_the_answer_its_route_gives() {
    let url = "https://www.store.example/s?k=usb+c+cable";
    let goal = "search products, return product title and price";
    let items: String = (0..20).map(|i| format!("<div><a href=\"/dp/{i}\">USB C Cable {i}</a><span>S${i}.99</span></div>")).collect();
    let scrap = r#"<script type="application/json">{"handlerParams":{"pageType":"Search","k":"usb c cable"}}</script>"#;
    let page = walked("GET", url, &format!("<html><body>{items}{scrap}</body></html>"), true);
    let answer = unbrowse_learn::page::answer(page.response_body.as_deref().unwrap(), &page.url).0;
    assert!(answer["text"].as_str().is_some_and(|t| t.contains("USB C Cable 7")), "the route answers with what the page renders: {answer}");
    assert_eq!(picked(url, goal, vec![page]).as_deref(), Ok("GET /s"));
    let rendered = walked("GET", url, &format!("<html><body>{items}</body></html>"), true);
    assert_eq!(picked(url, goal, vec![rendered]).as_deref(), Ok("GET /s"));
    // A state that holds the page, without its prices, is the answer: it holds no price.
    let names: Vec<String> = (0..20).map(|i| format!("\"USB C Cable {i}\"")).collect();
    let state = format!(r#"<script type="application/json">{{"results":[{}]}}</script>"#, names.join(","));
    let titled: String = (0..20).map(|i| format!("<div><a href=\"/dp/{i}\">USB C Cable {i}</a></div>")).collect();
    let held = walked("GET", url, &format!("<html><body>{titled}{state}</body></html>"), true);
    assert!(picked(url, goal, vec![held]).is_err());
}

/// A page that ships no state and no data call is still the route when it renders what the goal asks for: thirty
/// stories are thirty links (the walk of a plain-HTML news front page, kept as a route on 27 Oct and lost on 28
/// Oct). A page that only mentions the goal's words still isn't.
#[test]
fn a_plain_html_page_that_renders_the_goal_is_kept() {
    let stories: String = (1..=30).map(|i| format!("<tr><td>{i}.</td><td><a href=\"https://site{i}.example/post\">Story number {i}</a></td></tr>")).collect();
    let front = walked("GET", "https://news.example/", &format!("<html><body><table>{stories}</table></body></html>"), true);
    assert_eq!(picked("https://news.example/", "list front page stories with title and link", vec![front]).as_deref(), Ok("GET /"));
    let signup = walked("GET", "https://shop.example/", "<html><body><p>Sign up for the newsletter: send us your email.</p></body></html>", true);
    assert!(picked("https://shop.example/", "sign up for the newsletter", vec![signup]).is_err());
}

#[test]
fn read_goals_do_not_authorize_background_writes() {
    assert!(read_goal("list WordPress admin posts"));
    assert!(read_goal("check guest access"));
    assert!(!read_goal("send a message"));
    assert!(!read_goal("check out"));
}

#[test]
fn empty_third_party_event_is_not_a_typed_route() {
    let mut e = Exchange {
        method: "POST".into(),
        url: "https://event.example.net/".parse().unwrap(),
        request_headers: vec![],
        request_body: Some("opaque event containing typed word".into()),
        status: 200,
        response_headers: vec![],
        response_body: Some(String::new()),
        response_mime: "text/plain".into(),
        resource_type: Some("XHR".into()),
        main_frame: Some(false),
    };
    assert!(empty_third_party_event(&e, "shop.example"));
    assert!(reports_an_event(&e, "shop.example"));
    assert!(!is_candidate(&e, "shop.example"));
    e.url = "https://api.example.net/collect".parse().unwrap();
    e.response_body = Some(r#"{"accepted":true,"detail":"a response that is long enough to pass the candidate size check"}"#.into());
    assert!(reports_an_event(&e, "shop.example"));
    assert!(!is_candidate(&e, "shop.example"));
    e.url = "https://api.example.net/search".parse().unwrap();
    assert!(!empty_third_party_event(&e, "shop.example"));
}

#[test]
fn auto_learning_keeps_search_instead_of_later_empty_event() {
    let action = |t: f64, kind: &str, value: &str| serde_json::json!({
        "type": "action", "t": t, "action": kind, "selector": "@search",
        "field": "Search", "value": value, "secret": false
    }).to_string();
    let exchange = |t: f64, method: &str, url: &str, post: Option<&str>, mime: &str, body: &str| {
        let mut request = serde_json::json!({"method": method, "url": url, "headers": []});
        if let Some(text) = post {
            request["postData"] = serde_json::json!({"mimeType":"text/plain","text":text});
        }
        serde_json::json!({
            "type":"exchange", "t":t, "resourceType":"XHR",
            "entry":{"request":request, "response":{"status":200,"headers":[],"content":{"mimeType":mime,"text":body}}}
        }).to_string()
    };
    let log = [
        action(1.0, "navigate", "https://www.shop.example/"),
        action(2.0, "fill", "serendipity"),
        exchange(2.5, "GET", "https://www.shop.example/search?q=serendipity", None,
                 "application/json", r#"{"results":[{"title":"serendipity definition"}]}"#),
        exchange(3.0, "POST", "https://event.example.net/", Some("serendipity event data"),
                 "text/plain", ""),
    ].join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, by, .. } = learn_from_session(&session, "shop.example", Some("search dictionary"), 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("expected route") };
    assert_eq!(by, "what was typed");
    assert_eq!(route.method, "GET");
    assert_eq!(route.site, "www.shop.example");
    assert!(route.inputs.iter().any(|i| i.default.as_deref() == Some("serendipity")));
}

/// A page's biggest answer isn't an answer to every goal: the call answers one when it sends what the url asked
/// for, or its path or keys say the goal's words, never because it is the most data the page loaded.
#[test]
fn the_biggest_call_on_the_page_answers_only_a_goal_it_carries() {
    let ex = |url: &str, body: &str, doc: bool| Exchange {
        method: "GET".into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(body.into()),
        response_mime: if doc { "text/html".into() } else { "application/json".into() },
        resource_type: Some(if doc { "Document" } else { "XHR" }.into()),
        main_frame: Some(true),
    };
    let answers = |e: &Exchange, goal: &str, asked: &[&str]| {
        answers_goal(e, &candidate(0, e), goal, &asked.iter().map(|v| v.to_string()).collect::<Vec<_>>())
    };
    let search = ex("https://api.shop.example/1/query?term=desk", r#"{"hits":[{"title":"a desk"}]}"#, false);
    assert!(answers(&search, "search the shop", &["desk"]), "it sends what the url asked for");
    let listed = ex("https://shop.example/api/v1/listings", r#"{"items":[]}"#, false);
    assert!(answers(&listed, "list the listings", &[]), "its path says the goal's word");
    let keyed = ex("https://shop.example/api/v1/home", r#"{"stories":[],"next":1}"#, false);
    assert!(answers(&keyed, "top stories", &[]), "its answer's keys say the goal's word");
    // A page that only mentions the goal's words, or holds the most data, needs hands for a goal like this.
    let page = ex("https://shop.example/", "<p>Sign up for the newsletter: send us your email.</p>", true);
    assert!(!answers(&page, "sign up for the newsletter", &[]));
    let config = ex("https://shop.example/api/config", r#"{"theme":"dark","forms":true}"#, false);
    assert!(!answers(&config, "sign up for the newsletter", &[]), "short words in a path or key are no sign");
}

/// Without Clef the walk finds the caller's values in the path: a piece with a space, or one the page hands on to
/// its own API as a value. The site's own route words stay put, whatever they are.
#[test]
fn a_path_piece_the_page_hands_on_is_an_input() {
    if std::env::var("TYPESAFE_API_KEY").is_ok() {
        return;
    }
    let api = |url: &str| Exchange {
        method: "GET".into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(if url.contains("/exp/") { "{}".into() } else { format!(r#"{{"results":[{}]}}"#, r#"{"title":"an item","price":40}"#.repeat(4).replace("}{", "},{")) }),
        response_mime: "application/json".into(),
        resource_type: Some("XHR".into()),
        main_frame: Some(true),
    };
    let none = Trace { exchanges: Vec::new(), inputs: Vec::new() };
    let (got, _) = path_inputs("https://www.carousell.sg/search/iphone%2015/", "search Carousell listings", &none);
    assert_eq!(got, vec![("search".to_string(), "iphone 15".to_string())]);
    // One word, in any path word a site picks: the page's own call sends it on as a value.
    let walk = Trace { exchanges: vec![api("https://api.shop.example/v2/listings?keyword=ipad&page=1")], inputs: Vec::new() };
    let (got, _) = path_inputs("https://shop.example/buscar/ipad", "find ipads", &walk);
    assert_eq!(got, vec![("buscar".to_string(), "ipad".to_string())]);
    // A route word an experiment call takes as a value, and answers nothing to, is still the site's.
    let walk = Trace {
        exchanges: vec![api("https://api.shop.example/exp/apply?namespace=search"), api("https://api.shop.example/v2/listings?keyword=ipad")],
        inputs: Vec::new(),
    };
    let (got, _) = path_inputs("https://shop.example/search/ipad", "find ipads", &walk);
    assert_eq!(got, vec![("search".to_string(), "ipad".to_string())]);
    // A route word the page's calls use as a path, never as a value, is the site's.
    let walk = Trace { exchanges: vec![api("https://api.shop.example/categories/phones/items")], inputs: Vec::new() };
    let (got, _) = path_inputs("https://example.com/categories/phones", "list phones", &walk);
    assert!(got.is_empty(), "{got:?}");
}

/// The walk that exposed it: hours after a search was typed, an ad bid on the results page carried the page's
/// address, and the search with it. It reports the page; the page itself is what sent the search.
#[test]
fn a_call_reporting_the_page_never_sent_what_was_typed() {
    let ex = |t: f64, kind: &str, method: &str, url: &str, post: &str, body: &str| {
        let post = if post.is_empty() { String::new() } else { format!(r#","postData":{{"mimeType":"application/json","text":{}}}"#, serde_json::to_string(post).unwrap()) };
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"{kind}","entry":{{"request":{{"method":"{method}","url":"{url}","headers":[]{post}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"text/html","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let log = [
        r#"{"type":"action","t":1.0,"action":"navigate","value":"https://www.shop.example/"}"#.to_string(),
        r#"{"type":"action","t":2.0,"action":"fill","selector":"@e1","field":"Search","value":"ddr4 sodimm 32gb","secret":false}"#.to_string(),
        r#"{"type":"action","t":2.2,"action":"press","value":"Enter"}"#.to_string(),
        ex(2.4, "XHR", "POST", "https://bid.ads.example/translator?source=prebid", r#"{"site":{"page":"https://www.shop.example/search/ddr4%20sodimm%2032gb/"},"imp":[{"id":"1"}]}"#, r#"{"seatbid":[]}"#),
        ex(2.5, "Document", "GET", "https://www.shop.example/search/ddr4%20sodimm%2032gb/", "", &format!("<html><body>{}</body></html>", "ddr4 sodimm 32gb listing ".repeat(10))),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, by, .. } = learn_from_session(&session, "shop.example", None, 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!(by, "what was typed");
    assert_eq!(route.site, "www.shop.example", "the page sent the search, not the ad bid: {}", route.path);
}

/// The walk that exposed it: a dictionary search typed a word; a third-party beacon POST to a root path carried
/// the word in an opaque body and answered with nothing, before the site's own search call. Automatic learning
/// must keep the site's search, not the beacon (#24).
#[test]
fn automatic_learning_keeps_the_search_over_a_beacon() {
    let xhr = |t: f64, method: &str, url: &str, rmime: &str, req_mime: &str, req: &str, body: &str| {
        let post = if req.is_empty() { String::new() } else { format!(r#","postData":{{"mimeType":"{req_mime}","text":{}}}"#, serde_json::to_string(req).unwrap()) };
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"XHR","entry":{{"request":{{"method":"{method}","url":"{url}","headers":[]{post}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"{rmime}","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let data = format!(r#"{{"results":[{{"word":"ebullient","def":"{}"}}]}}"#, "cheerful and full of energy ".repeat(6));
    let log = [
        r#"{"type":"action","t":1.0,"action":"navigate","value":"https://www.merriam-webster.com/"}"#.to_string(),
        r#"{"type":"action","t":2.0,"action":"fill","selector":"@e1","field":"Search","value":"ebullient","secret":false}"#.to_string(),
        r#"{"type":"action","t":2.2,"action":"press","value":"Enter"}"#.to_string(),
        // The beacon fires first: a third-party root POST, the word in an opaque text/plain body, no answer.
        xhr(2.3, "POST", "https://event.ay.delivery/", "text/plain", "text/plain", "ebullient", ""),
        // The site's own search answers with data.
        xhr(2.6, "GET", "https://www.merriam-webster.com/lapi/v1/search?q=ebullient", "application/json", "", "", &data),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, by, .. } = learn_from_session(&session, "merriam-webster.com", None, 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!(by, "what was typed");
    assert_eq!(route.site, "www.merriam-webster.com", "the site's search, not the beacon event.ay.delivery: {}", route.path);
    assert!(!route.write, "a search is a read");
}

/// A value the site checks is never said back; one it uses is. The field's label decides nothing.
#[test]
fn a_value_the_site_never_says_back_is_a_secret() {
    let ex = |t: f64, url: &str, post: &str, body: &str| {
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"XHR","entry":{{"request":{{"method":"POST","url":"{url}","headers":[{{"name":"Content-Type","value":"application/json"}}],"postData":{{"mimeType":"application/json","text":{}}}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"application/json","text":{}}}}}}}}}"#,
            serde_json::to_string(post).unwrap(),
            serde_json::to_string(body).unwrap()
        )
    };
    let fill = |t: f64, field: &str, value: &str| format!(r#"{{"type":"action","t":{t},"action":"fill","selector":"@e1","field":"{field}","value":"{value}","secret":false}}"#);
    let log = [
        fill(1.0, "Saisissez-le", "553201"),
        ex(1.5, "https://api.shop.example/account/confirm", r#"{"c":"553201"}"#, r#"{"ok":true,"expires":15532010}"#),
        fill(2.0, "Nouveau prix", "699"),
        ex(2.5, "https://api.shop.example/listings/9/price", r#"{"price":"699"}"#, r#"{"id":9,"price":"699"}"#),
    ]
    .join("\n");
    let session = unbrowse_learn::session::Session::from_log(&log).unwrap();
    assert!(kept_secret(&session, "553201", 1.0, f64::INFINITY), "a code the site only checked");
    assert!(!kept_secret(&session, "699", 2.0, f64::INFINITY), "a price the site set and said back");
}

/// SISTIC's walk: an ad conversion carried the page's address and title, and outscored the site's own search.
#[test]
fn a_call_reporting_the_page_never_wins() {
    let page = "https://www.sistic.com.sg/search-results?query=concert";
    let call = |url: &str, body: &str| Exchange {
        method: "GET".into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(body.into()),
        response_mime: "application/json".into(),
        resource_type: Some("XHR".into()),
        main_frame: None,
    };
    let trace = Trace {
        exchanges: vec![
            call(
                "https://www.googleadservices.com/pagead/conversion/919897038/?url=https%3A%2F%2Fwww.sistic.com.sg%2Fsearch-results%3Fquery%3Dconcert&tiba=SISTIC%20Events%20and%20Tickets%20search",
                &format!(r#"{{"events":"tickets","sistic":"search","pad":"{}"}}"#, "x".repeat(4096)),
            ),
            call(
                "https://cms.sistic.com.sg/sistic/docroot/api/get-solr-search-results?client=1&search=concert",
                r#"{"first":0,"limit":20,"total_records":161,"data":[{"type":"event","title":"VIVA Concerti"}]}"#,
            ),
        ],
        inputs: Vec::new(),
    };
    let view = view_of("w", page, "sistic.com.sg", &trace, 0);
    let scores = rule_scores(&trace, &view, "search SISTIC events and tickets", &["concert".to_string()], &[]);
    let (_, best, _, _) = scores.iter().find(|s| !s.2).unwrap();
    assert_eq!(*best, 1, "the site's own search answers the goal");
    assert!(scores.iter().any(|s| s.1 == 0 && s.2), "the conversion is noise");
}

/// A call that reports the page is not the page's data, however large its answer: a consent manager's policy
/// document is 40KB of JSON and reads like the page's own backend. A call that gates access is the puzzle the
/// site set, not an answer. The page's own data call is the only candidate left.
#[test]
fn a_call_reporting_the_page_is_not_the_pages_data() {
    let call = |url: &str, body: &str| Exchange {
        method: "GET".into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(body.into()),
        response_mime: "application/json".into(),
        resource_type: Some("XHR".into()),
        main_frame: None,
    };
    let policy = format!(r#"{{"categories":{{"consent":"x"}},"pad":"{}"}}"#, "p".repeat(4096));
    let trace = Trace {
        exchanges: vec![
            // A consent manager's policy document: a beacon by its path and its name.
            call("https://cdn.consent.example/consent/abc/xyz/en-us.json", &policy),
            // A health ping: it reports the site is up, not what the reader asked for.
            call("https://www.shop.example/.well-known/health", r#"{"status":"ok","uptime":99.9}"#),
            // The page's own listings.
            call(
                "https://www.shop.example/api/listings?page=1",
                r#"{"items":[{"id":1,"title":"a thing","price":40},{"id":2,"title":"another","price":9}],"total":2}"#,
            ),
        ],
        inputs: Vec::new(),
    };
    let view = view_of("w", "https://www.shop.example/listings", "shop.example", &trace, 0);
    assert_eq!(view.candidates.len(), 1, "only the listings answer the page");
    assert_eq!(view.candidates[0].index, 2);
}

/// A search-as-you-type page (the walk of hn.algolia.com): it runs its search once as it opens, with nothing
/// typed, then again with what was. The route is the call that sent the query, and the query is its input, not a
/// paging cursor because it changed between the two.
#[test]
fn the_same_call_made_before_anything_was_typed_is_not_the_route() {
    let search = |query: &str| Exchange {
        method: "POST".into(),
        url: url::Url::parse("https://api.search.example/1/indexes/items/query?app=demo").unwrap(),
        request_headers: vec![("content-type".into(), "application/x-www-form-urlencoded".into())],
        request_body: Some(format!(r#"{{"query":"{query}","page":0,"hitsPerPage":30}}"#)),
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(format!(r#"{{"hits":[{{"title":"{query} story"}}],"nbHits":1,"query":"{query}"}}"#)),
        response_mime: "application/json".into(),
        resource_type: Some("XHR".into()),
        main_frame: Some(true),
    };
    let trace = Trace { exchanges: vec![search(""), search("duckdb full text search")], inputs: vec![Input::new("Search stories", "duckdb full text search")] };
    let route = route_of(&trace, 1, "search stories", "https://search.example/", false).unwrap();
    assert_eq!(route.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), vec!["Search stories"]);
    let body = serde_json::to_string(&route.graph.steps.last().unwrap().body).unwrap();
    assert!(!body.contains("duckdb"), "the query is filled in at call time, not kept: {body}");
}

/// A message sent by hand: the call that carries what the agent typed is the route, though it answers with
/// little, and a bigger answer elsewhere doesn't outscore it. What was typed into a code field stays secret.
#[test]
fn the_call_that_carries_what_was_typed_is_the_route() {
    let ex = |t: f64, method: &str, url: &str, post: &str, body: &str| {
        let post = if post.is_empty() { String::new() } else { format!(r#","postData":{{"mimeType":"application/json","text":{}}}"#, serde_json::to_string(post).unwrap()) };
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"XHR","entry":{{"request":{{"method":"{method}","url":"{url}","headers":[{{"name":"Content-Type","value":"application/json"}}]{post}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"application/json","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let act = |t: f64, action: &str, field: &str, value: &str, secret: bool| {
        format!(r#"{{"type":"action","t":{t},"action":"{action}","selector":"@e1","field":"{field}","value":"{value}","secret":{secret}}}"#)
    };
    let log = [
        act(1.0, "navigate", "", "https://www.shop.example/inbox/77/", false),
        act(2.0, "fill", "Login code", "381191", true),
        ex(2.5, "POST", "https://api.shop.example/login/verify", r#"{"code":"381191"}"#, r#"{"ok":true,"user":{"id":5}}"#),
        ex(3.0, "GET", "https://api.shop.example/feed/recommended", "", &format!(r#"{{"items":[{}]}}"#, r#"{"title":"a lamp"},"#.repeat(200).trim_end_matches(','))),
        act(4.0, "fill", "Type a message", "can do 620, collect today?", false),
        act(4.5, "click", "Send", "", false),
        ex(5.0, "POST", "https://api.shop.example/chat/77/messages", r#"{"text":"can do 620, collect today?"}"#, r#"{"id":"m9","text":"can do 620, collect today?"}"#),
        "{\"type\":\"exchange\",\"t\":6.0,\"entry\":{\"request\":{\"method\":\"GET\",\"url\":\"https://api.shop.example/half".to_string(),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    assert!(session.trace.inputs.iter().any(|i| i.secret && i.value == "381191"), "the code is a secret input");
    let Outcome::Route { route, by, notes, secrets, .. } = learn_from_session(&session, "shop.example", Some("send a chat message"), 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!(by, "what was typed");
    assert_eq!(secrets, ["381191"], "the code the record still holds as typed is the one to forget, never the message");
    assert!(notes.is_empty());
    assert_eq!((route.method.as_str(), route.path.starts_with("/chat/")), ("POST", true), "{}", route.path);
    assert!(route.inputs.iter().any(|i| !i.secret && i.default.as_deref() == Some("can do 620, collect today?")), "what was typed is the input");
    assert!(!serde_json::to_string(&route).unwrap().contains("381191"), "a secret never lands in the route");

    // The next flow: a reply that leaves by nothing recorded. Reading it back answers with the text, but nothing
    // sent it, so there is no route, and the learner says so instead of keeping the last call that did.
    let more = [
        log.clone(),
        act(10.0, "fill", "Type a message", "yes still available", false),
        act(10.5, "click", "Send", "", false),
        ex(11.0, "GET", "https://api.shop.example/chat/77/messages?limit=20", "", r#"{"messages":[{"text":"yes still available"}]}"#),
    ]
    .join("\n");
    let session = browsed_session(&more).unwrap();
    let Outcome::Unsent(err) = learn_from_session(&session, "shop.example", Some("reply to a buyer"), 6.0, 6.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("unsent") };
    assert!(err.contains("Type a message") && err.contains("never sent"), "{err}");
}

/// Learning as it goes: a suggestion sent while typing is learned first, and doesn't hide the form sent later
/// with what was typed before it; a page only read is learned with its own query as the input, once left.
#[test]
fn learning_as_it_goes_keeps_each_send_and_each_read() {
    let ex = |t: f64, method: &str, url: &str, post: &str, body: &str| {
        let post = if post.is_empty() { String::new() } else { format!(r#","postData":{{"mimeType":"application/json","text":{}}}"#, serde_json::to_string(post).unwrap()) };
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"XHR","entry":{{"request":{{"method":"{method}","url":"{url}","headers":[{{"name":"Content-Type","value":"application/json"}}]{post}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"application/json","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let act = |t: f64, action: &str, field: &str, value: &str| {
        format!(r#"{{"type":"action","t":{t},"action":"{action}","selector":"@e1","field":"{field}","value":"{value}","secret":false}}"#)
    };
    let items = format!(r#"{{"items":[{}]}}"#, r#"{"title":"a green lamp","price":40},"#.repeat(20).trim_end_matches(','));
    let log = [
        act(1.0, "navigate", "", "https://www.shop.example/sell"),
        act(2.0, "fill", "Title", "Green lamp, barely used"),
        act(3.0, "fill", "Brand", "Lumina"),
        ex(3.2, "GET", "https://api.shop.example/brands/suggest?q=Lumina", "", r#"{"brands":[{"id":7,"name":"Lumina"}]}"#),
        act(4.0, "click", "Post", ""),
        ex(4.5, "POST", "https://api.shop.example/listings", r#"{"title":"Green lamp, barely used","brand":7}"#, r#"{"id":"L1","title":"Green lamp, barely used"}"#),
        act(10.0, "navigate", "", "https://www.shop.example/search?q=green%20lamp"),
        ex(10.5, "GET", "https://api.shop.example/search?q=green%20lamp&page=1", "", &items),
        act(20.0, "navigate", "", "https://www.shop.example/"),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    // Mid-flow, before the form went: the suggestion carried what was typed.
    let Outcome::Route { route, by, at, .. } = learn_from_session(&session, "shop.example", None, 0.0, 0.0, 4.0, "w", &no_eye, None).unwrap() else { panic!() };
    assert_eq!((by, route.path.starts_with("/brands/suggest"), at), ("what was typed", true, 3.2));
    // After it, the form: the title typed before the suggestion is still its input.
    let Outcome::Route { route, .. } = learn_from_session(&session, "shop.example", None, 0.0, 3.2, 9.9, "w", &no_eye, None).unwrap() else { panic!() };
    assert_eq!((route.method.as_str(), route.path.as_str()), ("POST", "/listings"));
    assert!(route.inputs.iter().any(|i| i.default.as_deref() == Some("Green lamp, barely used")));
    assert_eq!(route.what, "Send listings on shop.example", "named from its own call when nobody named it");
    // The search page, read and left: its query is the input, and the call that sent it is the route.
    let Outcome::Route { route, by, carries_page, .. } = learn_from_session(&session, "shop.example", None, 9.9, 9.9, 19.9, "w", &no_eye, None).unwrap() else { panic!() };
    assert_eq!((by, carries_page, route.method.as_str()), ("the rule", true, "GET"));
    assert_eq!(route.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["q"]);
}

/// A page that was only read is answered by the call that holds what was read off it, not by the page's own
/// shell: an app's inbox is hundreds of KB of HTML and state, and the chats come from a call of their own. A page
/// the site went to by itself meanwhile (a chat it opened) answers nothing that was read.
#[test]
fn a_read_page_is_answered_by_the_call_holding_what_was_read() {
    let line = |t: f64, kind: &str, url: &str, mime: &str, body: &str| {
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"{kind}","entry":{{"_resourceType":"{kind}","request":{{"method":"GET","url":"{url}","headers":[]}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"{mime}","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let state = format!(r#"{{"inbox":{{"layout":"{}","banner":"chat safely"}}}}"#, "two-pane ".repeat(4000));
    let shell = format!(r#"<html><title>inbox</title><script type="application/json">{state}</script></html>"#);
    let chats = r#"{"offers":[{"user":"lampseller","message":"blue lamp still available, collect Tampines"},{"user":"bookworm42","message":"paperback bundle sold"}]}"#;
    let read = |t: f64, text: &str| format!(r#"{{"type":"action","t":{t},"action":"read","value":{}}}"#, serde_json::to_string(text).unwrap());
    let log = [
        r#"{"type":"action","t":1.0,"action":"navigate","value":"https://www.shop.example/inbox/"}"#.to_string(),
        line(1.5, "Document", "https://www.shop.example/inbox/", "text/html", &shell),
        line(2.0, "Fetch", "https://www.shop.example/api/me/offers?count=20", "application/json", chats),
        line(2.2, "Fetch", "https://www.shop.example/api/me/unread", "application/json", r#"{"unread":0,"inbox":"messages"}"#),
        read(3.0, "lampseller Yesterday blue lamp still available, collect Tampines\nbookworm42 Yesterday paperback bundle sold"),
        line(4.0, "Document", "https://www.shop.example/inbox/5551234/", "text/html", &format!(r#"<html><script type="application/json">{{"inbox":"messages","chat":{chats},"pad":"{}"}}</script></html>"#, "x".repeat(300000))),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, .. } = learn_from_session(&session, "shop.example", Some("read my inbox: each chat's latest message"), 0.0, 0.0, 9.0, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!(route.path.split('?').next().unwrap(), "/api/me/offers");
}

/// A message sent from an item's page names the item by the page's address: the address the flow opened is the
/// route's first step (the site's redirect to the long address happens again), its id is an input, and the
/// item's internal id the call sends is read from that page.
#[test]
fn what_was_sent_from_a_page_names_the_page_by_its_address() {
    let line = |t: f64, kind: &str, method: &str, url: &str, mime: &str, post: &str, body: &str| {
        let post = if post.is_empty() { String::new() } else { format!(r#","postData":{{"mimeType":"application/json","text":{}}}"#, serde_json::to_string(post).unwrap()) };
        format!(
            r#"{{"type":"exchange","t":{t},"resourceType":"{kind}","entry":{{"_resourceType":"{kind}","request":{{"method":"{method}","url":"{url}","headers":[{{"name":"Content-Type","value":"application/json"}}]{post}}},"response":{{"status":200,"headers":[],"content":{{"mimeType":"{mime}","text":{}}}}}}}}}"#,
            serde_json::to_string(body).unwrap()
        )
    };
    let page = r#"<html><script type="application/json">{"items":{"77001":{"uuid":"ab12cd34-0000-4b05-ae24-bb4d5b371117"}}}</script></html>"#;
    let log = [
        r#"{"type":"action","t":1.0,"action":"navigate","value":"https://www.shop.example/p/77001/"}"#.to_string(),
        line(1.5, "Document", "GET", "https://www.shop.example/p/blue-lamp-77001/", "text/html", "", page),
        line(2.0, "XHR", "GET", "https://www.shop.example/api/me/", "application/json", "", r#"{"user":"bob"}"#),
        r#"{"type":"action","t":3.0,"action":"fill","selector":"@e1","field":"Type here...","value":"still available?","secret":false}"#.to_string(),
        line(3.5, "XHR", "POST", "https://www.shop.example/api/product/ab12cd34-0000-4b05-ae24-bb4d5b371117/offer/", "application/json", r#"{"message":"still available?"}"#, r#"{"ok":true}"#),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, .. } = learn_from_session(&session, "shop.example", Some("message a seller"), 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!(route.graph.steps.len(), 2, "{:?}", route.graph.steps.iter().map(|s| &s.url).collect::<Vec<_>>());
    assert_eq!(route.graph.steps[0].url, "https://www.shop.example/p/{path[1]}/");
    let mut names: Vec<&str> = route.inputs.iter().map(|i| i.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Type here...", "id"]);
    assert_eq!(address_ids("https://a.example/inbox/2193857599/"), [("inbox".to_string(), "2193857599".to_string())]);
}

/// A chat message sent over the page's socket: the frame that carried what was typed is the route, with the
/// message and the chat in the page's address as inputs; the protocol's opening frames are kept, and the frames
/// the page sent along the way (reading, pinging) are not.
#[test]
fn a_frame_sent_over_a_socket_is_learned() {
    let sock = |t: f64, event: &str, extra: &str| format!(r#"{{"type":"socket","t":{t},"id":"9.1","event":"{event}"{extra}}}"#);
    let act = |t: f64, action: &str, field: &str, value: &str| {
        format!(r#"{{"type":"action","t":{t},"action":"{action}","selector":"@e1","field":"{field}","value":"{value}","secret":false}}"#)
    };
    let log = [
        act(1.0, "navigate", "", "https://www.shop.example/inbox/77412/"),
        sock(1.1, "open", r#","url":"wss://chat.vendor.test/?app=a1&user=5""#),
        sock(1.2, "handshake", r#","headers":{"Origin":"https://www.shop.example","Sec-WebSocket-Protocol":"tok123","Sec-WebSocket-Key":"abc","Cookie":"sid=1"}"#),
        sock(1.3, "accepted", r#","status":101"#),
        sock(1.4, "received", r#","opcode":1,"data":"LOGI{\"user_id\":\"5\"}""#),
        sock(1.5, "sent", r#","opcode":1,"data":"HELLO{\"v\":2}""#),
        sock(5.0, "sent", r#","opcode":1,"data":"READ{\"channel\":\"shop-77412\"}""#),
        act(6.0, "fill", "Type here...", "Is it still available?"),
        act(6.5, "click", "Send", ""),
        sock(6.6, "sent", r#","opcode":1,"data":"MESG{\"channel\":\"shop-77412\",\"message\":\"Is it still available?\"}""#),
        sock(6.8, "received", r#","opcode":1,"data":"MESG{\"msg_id\":42,\"message\":\"Is it still available?\"}""#),
    ]
    .join("\n");
    let session = browsed_session(&log).unwrap();
    let Outcome::Route { route, by, .. } = learn_from_session(&session, "shop.example", None, 0.0, 0.0, f64::INFINITY, "w", &no_eye, None).unwrap() else { panic!("a route") };
    assert_eq!((by, route.method.as_str(), route.write, route.yours), ("what was typed", "WS", true, true));
    assert_eq!(route.what, "Send MESG over the socket on shop.example");
    let s = route.socket.unwrap();
    assert_eq!(s.url, "wss://chat.vendor.test/?app=a1&user=5");
    assert!(s.server_first);
    assert_eq!(s.opening, ["HELLO{\"v\":2}"], "the protocol's opening, not the reading done later");
    let names: Vec<_> = s.headers.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["Origin", "Sec-WebSocket-Protocol"], "the browser's own headers and the cookies are made fresh");
    use crate::store::Piece;
    let input = |n: &str| Piece::Input { name: n.into() };
    let text = |t: &str| Piece::Text { text: t.into() };
    assert_eq!(frame_kind(&s.frame), "MESG");
    assert_eq!(frame_kind(&[input("x"), text(" there")]), "", "a frame that starts with the caller's value has no kind");
    assert_eq!(s.frame, [text("MESG{\"channel\":\"shop-"), input("inbox"), text("\",\"message\":\""), input("Type here..."), text("\"}")]);
    assert_eq!(route.inputs.iter().map(|i| (i.name.as_str(), i.default.as_deref())).collect::<Vec<_>>(), [("inbox", Some("77412")), ("Type here...", Some("Is it still available?"))]);
}

#[test]
fn the_eye_sees_paths_and_statuses_never_headers_or_bodies() {
    let dir = std::env::temp_dir().join(format!("eye-test-{}", store::now()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("w.jsonl");
    std::fs::write(
        &log,
        concat!(
            r#"{"type":"request","requestId":"1","method":"POST","url":"https://a.example/api/search?q=secret","headers":{"Cookie":"sid=hunter2"},"postData":"{}"}"#, "\n",
            r#"{"type":"response","requestId":"1","url":"https://a.example/api/search?q=secret","status":200,"mimeType":"application/json","headers":{"Set-Cookie":"sid=hunter2"},"body":"{\"hits\":[]}"}"#, "\n",
            r#"{"type":"response","requestId":"2","url":"https://a.example/collect","status":204,"mimeType":"application/json","headers":{},"body":""}"#, "\n",
            r#"{"type":"request","requestId":"5","method":"GET","url":"https://ads.example/conversion?url=https%3A%2F%2Fa.example%2Fsearch%3Fq%3Dsecret","headers":{}}"#, "\n",
            r#"{"type":"response","requestId":"5","url":"https://ads.example/conversion?url=https%3A%2F%2Fa.example%2Fsearch%3Fq%3Dsecret","status":200,"mimeType":"application/json","headers":{},"body":"{\"ok\":1}"}"#, "\n",
            r#"{"type":"response","requestId":"4","url":"chrome://theme/colors.css","status":200,"mimeType":"text/css","headers":{},"body":""}"#, "\n",
            r#"{"type":"response","requestId":"3","url":"https://cdn.example/half"#,
        ),
    )
    .unwrap();
    let seen = Mutex::new(Vec::new());
    let eye = |e: Eye| seen.locked().push(e);
    follow(&log, "w", "a.example", page_address("https://a.example/search?q=secret").as_deref(), &AtomicBool::new(true), &eye);
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 3, "the browser's internals are skipped and the half-written line waits");
    let sorts: Vec<&str> = seen.iter().filter_map(|e| if let Eye::Seen { sort, .. } = e { Some(*sort) } else { None }).collect();
    assert_eq!(sorts, ["data", "noise", "noise"], "a call reporting the page is noise, like one that answered nothing");
    let text = serde_json::to_string(&seen).unwrap();
    assert!(!text.contains("hunter2") && !text.contains("secret") && !text.contains("hits"));
    assert!(text.contains(r#""method":"POST""#) && text.contains(r#""sort":"data""#) && text.contains(r#""sort":"noise""#));
}

/// A page the walk saw refused, an answer that says it failed, a HEAD with no body, and a sign-in page the site
/// sent the walk to, naming the asked page to come back to, are never a route, and never offered as one.
#[test]
fn a_route_is_never_kept_from_a_refusal_an_error_or_a_detour() {
    let mut missing = walked("GET", "https://filfox.info/en/address/f0abc", "<html><head><title>404 Not Found</title></head><body>Page not found</body></html>", true);
    missing.status = 404;
    let mut keyless = walked("GET", "https://min-api.cryptocompare.com/data/v2/histoday?fsym=HNT", r#"{"Response":"Error","Message":"You need a valid auth key or api key to access this endpoint","HasWarning":false,"Type":1,"RateLimit":{},"Data":{}}"#, false);
    keyless.status = 200;
    let mut head = walked("HEAD", "https://www.browserbase.com/pricing", "", true);
    head.response_body = None;
    let login = walked(
        "GET",
        "https://old.reddit.com/login/?reason=lor2&dest=https%3A%2F%2Fold.reddit.com%2Fsearch%3Fq%3Dbrowserbase%26sort%3Dtop",
        &format!("<html><head><title>reddit.com: Log in</title></head><body><a href='/'>Skip to main content</a>{}</body></html>", "<a href='/r/a'>a</a>".repeat(10)),
        true,
    );
    for (n, (root, e)) in [
        ("https://filfox.info/en/address/f0abc", missing),
        ("https://min-api.cryptocompare.com/data/v2/histoday?fsym=HNT", keyless),
        ("https://www.browserbase.com/pricing", head),
        ("https://old.reddit.com/search?q=browserbase&sort=top", login),
    ]
    .into_iter()
    .enumerate()
    {
        let trace = Trace { exchanges: vec![e.clone()], inputs: Vec::new() };
        assert!(route_of(&trace, 0, "read it", root, true).is_err(), "{} {}", e.method, e.url);
        // The sign-in page is a page like any other until it is weighed against the page that was asked for.
        if n != 3 {
            let site = site_of(e.url.host_str().unwrap());
            assert!(view_of("t", root, &site, &trace, 0).candidates.is_empty(), "{} is offered", e.url);
        }
    }
    // The answer itself is kept.
    let ok = walked("GET", "https://api.example.com/items?q=lamps", r#"{"items":[{"id":1,"name":"desk lamp"}]}"#, false);
    assert!(route_of(&Trace { exchanges: vec![ok], inputs: Vec::new() }, 0, "search items", "https://api.example.com/items?q=lamps", true).is_ok());
}

/// A search the page sends as a POST by itself while it loads, nothing done on it, answering with data, is kept
/// as a read; the same call sent after the agent acted is held to the write rules.
#[test]
fn a_post_the_page_sent_as_it_loaded_is_kept_as_a_read() {
    let root = "https://adstransparency.google.com/?region=anywhere&domain=browserbase.com";
    let page = walked("GET", root, "<html><body>Ads Transparency Center</body></html>", true);
    let mut search = walked("POST", "https://adstransparency.google.com/anji/_/rpc/SearchService/SearchCreatives?authuser=0", r#"{"1":[{"1":"AR0123","2":"CR0456","3":{"4":"browserbase.com"}}]}"#, false);
    search.request_body = Some(r#"f.req={"2":40,"3":{"12":{"1":"browserbase.com"}}}"#.into());
    let trace = Trace { exchanges: vec![page, search], inputs: walk_inputs(root, &[]) };
    let loaded = route_of(&trace, 1, "search Google Ads Transparency Center by advertiser domain", root, true).unwrap();
    assert!(!loaded.write, "sent by the page as it loaded, so a visit sends it again");
    let acted = route_of(&trace, 1, "search Google Ads Transparency Center by advertiser domain", root, false).unwrap();
    assert!(acted.write);
    // As it is read back from disk, too.
    store::scratch_home("on-load-read");
    store::save_route(&loaded).unwrap();
    assert!(!store::load_route(&loaded.id).unwrap().write);
}

/// A url that answers with data itself (JSON, a text file) is its own route with no browser, and is called as one;
/// one the site refuses says what the site said: data the browser can't change ends there, a 403 goes on to the
/// walk with the site's words; a page is the browser's.
#[test]
fn a_url_that_answers_with_data_is_its_own_route() {
    store::scratch_home("plain-data");
    let port = crate::run::test_site(vec![
        ("/llms.txt", 200, "text/plain; charset=utf-8", "# Example\n> The docs, for agents.\n- [Intro](https://example.com/intro)".into()),
        ("/api/v1/overview", 200, "application/json", r#"{"height":5123456,"miners":3801,"q":"x"}"#.into()),
        ("/repos/a/b", 403, "application/json", r#"{"message":"API rate limit exceeded for 127.0.0.1. (But here's the good news: Authenticated requests get a higher rate limit.)","documentation_url":"https://docs.example.com/rate-limit"}"#.into()),
        ("/gone", 404, "application/json", r#"{"message":"Not Found"}"#.into()),
        ("/history", 200, "application/json", r#"{"error":{"status":{"error_code":10012,"error_message":"limited to the past 365 days"}}}"#.into()),
        ("/", 200, "text/html", "<!doctype html><html><body>a page</body></html>".into()),
    ]);
    let at = |p: &str| format!("http://127.0.0.1:{port}{p}");
    let Plain::Route(text) = learn_plain(&at("/llms.txt"), "read the site's llms.txt", "You") else { panic!("a text file is its own route") };
    let r = crate::run::call(&text.id, &HashMap::new(), "You").unwrap();
    assert!(r.ok && r.data.as_ref().unwrap()["text"].as_str().unwrap().contains("for agents"), "{:?} {:?}", r.error, r.data);
    let Plain::Route(api) = learn_plain(&at("/api/v1/overview?q=network"), "get the network overview", "You") else { panic!("a JSON url is its own route") };
    assert!(api.inputs.iter().any(|i| i.name == "q"), "its query is its input");
    let r = crate::run::call(&api.id, &HashMap::from([("q".to_string(), "other".to_string())]), "You").unwrap();
    assert_eq!(r.data.as_ref().unwrap()["height"], 5123456, "{:?}", r.error);
    match learn_plain(&at("/repos/a/b"), "get a repository", "You") {
        Plain::Page(Some(said)) => assert!(said.contains("403") && said.contains("API rate limit exceeded"), "{said}"),
        other => panic!("a 403 goes on to the walk, with the site's words: {other:?}"),
    }
    match learn_plain(&at("/gone"), "get a thing", "You") {
        Plain::Refused(said) => assert!(said.contains("404") && said.contains("Not Found"), "{said}"),
        other => panic!("{other:?}"),
    }
    match learn_plain(&at("/history"), "get a price on a past date", "You") {
        Plain::Refused(said) => assert!(said.contains("365 days"), "{said}"),
        other => panic!("an error said with 200 is no route: {other:?}"),
    }
    assert!(matches!(learn_plain(&at("/"), "read the page", "You"), Plain::Page(None)));
}
