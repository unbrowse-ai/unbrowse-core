/// A target that answered an error status with a page says what the page says (its title and text), never its
/// markup: a search that found nothing is told apart from a broken call by reading it.
#[test]
fn a_failed_call_says_what_the_sites_page_says() {
    let page = "<!DOCTYPE html>\n<html id=\"searchTemplate\"><head><title>No results for zqx | Recipes</title><script>var x=1</script></head><body><h1>Sorry, we couldn't find results for zqx</h1></body></html>";
    let e = unbrowse_learn::ReplayError::Failed { step: 1, url: "https://r.example/search?q=zqx".into(), status: 404, body: page.into() };
    let said = told(&e, 1);
    assert!(said.starts_with("the site answered 404: ") && said.contains("No results for zqx") && said.contains("couldn't find results"), "{said}");
    assert!(!said.contains("<!DOCTYPE") && !said.contains("var x"), "{said}");
}

use super::*;

fn route() -> store::Route {
    serde_json::from_value(serde_json::json!({
        "id": "r1", "site": "crates.io", "what": "search crates", "method": "GET", "path": "/api/v1/crates?q={q}",
        "root": "https://crates.io/", "inputs": [], "steps": 1, "browser_assisted": false, "write": false,
        "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
    }))
    .expect("a route")
}

/// Calls running at once each carry their own id, the same on `start` and `end`: a window pairs them by it.
/// A heal is paid for once: the chain it found is the route the next call runs, listed or not, and the route's
/// place stays. A route someone relearned while the call ran keeps what they learned.
#[test]
fn a_healed_chain_becomes_the_route() {
    store::scratch_home("run-healed-chain");
    let chain = |url: &str| -> unbrowse_learn::Graph {
        serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [
            { "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": [], "needs_browser": false }
        ]}))
        .unwrap()
    };
    let mut r = route();
    r.id = "healed".into();
    r.graph = chain("https://shop.example/old");
    r.listing = Some(store::Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live: true });
    store::save_route(&r).unwrap();

    record(&r, None, true, 1, None, None, Some(chain("https://shop.example/new")));
    let kept = store::load_route("healed").unwrap();
    assert_eq!(kept.graph.steps[0].url, "https://shop.example/new");
    assert!(kept.listing.is_some_and(|l| l.live), "the route keeps its place");

    // The copy this call ran is older than what's on disk now.
    record(&r, None, true, 1, None, None, Some(chain("https://shop.example/late")));
    assert_eq!(store::load_route("healed").unwrap().graph.steps[0].url, "https://shop.example/new", "a route changed meanwhile keeps the change");

    let now = store::load_route("healed").unwrap();
    record(&now, None, false, 1, None, None, None);
    assert_eq!(store::load_route("healed").unwrap().graph.steps[0].url, "https://shop.example/new", "a call with no proved heal changes nothing");
}

#[test]
fn a_call_ends_under_the_id_it_started_with() {
    let r = route();
    let a = CallEvent::start(&r, "Claude", Some(0));
    let b = CallEvent::start(&r, "Claude", Some(0));
    assert_ne!(a.id, b.id);
    let res = CallResult { ok: true, ms: 412, data: None, error: None, possible_commit: false, retry: Some(unbrowse_learn::Retry::AsIs), truncated: None, refused: None, fields: None, more: None };
    let end = b.end(&res, None);
    assert_eq!((end.id, end.phase, end.ok, end.ms), (b.id, "end", Some(true), Some(412)));
    assert!(end.at_ms >= b.at_ms);
    let failed = a.failed();
    assert_eq!((failed.id, failed.ok), (a.id, Some(false)));
    let text = serde_json::to_string(&end).unwrap();
    assert!(text.contains(r#""id":"#) && text.contains(r#""at_ms":"#));
}

/// External security review round 3, 2026-11-04. A password a page shows (the vault's for the site, or one the
/// node typed there) is said as its login's name in a route's answer, its error and the activity log too, as in a
/// browse reply, however the page encodes it.
#[test]
fn a_password_a_page_shows_never_comes_back_from_a_route_or_into_the_log() {
    use base64::Engine;
    store::scratch_home("run-shown-password");
    let pw = "Sh0wn-Pass-91";
    let b64 = base64::engine::general_purpose::STANDARD.encode(pw);
    let port = test_site(vec![
        ("/rows", 200, "application/json", serde_json::json!({ "note": format!("your password is {pw}"), "b64": b64, "html": "Sh0wn&#45;Pass-91" }).to_string()),
        ("/broken", 500, "text/plain", format!("failed for password {pw}")),
    ]);
    crate::browse::know(&unbrowse_learn::identity::site_of("127.0.0.1"), pw, "vault:127.0.0.1:me");
    read_route("shown", &format!("http://127.0.0.1:{port}/rows"));
    let r = call("shown", &HashMap::new(), "You").unwrap();
    let out = serde_json::to_string(&r.data).unwrap();
    assert!(r.ok && !out.contains(pw) && !out.contains(&b64) && out.contains("vault:127.0.0.1:me"), "{out}");
    read_route("broken", &format!("http://127.0.0.1:{port}/broken"));
    let r = call("broken", &HashMap::new(), "You").unwrap();
    assert!(!r.ok);
    assert!(!r.error.as_deref().unwrap_or_default().contains(pw), "{:?}", r.error);
    let logged = serde_json::to_string(&store::read_activity(20)).unwrap();
    assert!(!logged.contains(pw), "the activity log says the name: {logged}");
}

#[test]
fn a_vault_secret_is_never_returned_in_a_call_reply() {
    let secrets = [("dummy pw&123".to_string(), "vault:example.com:me".to_string()), ("482913".to_string(), "vault:code:example.com:me".to_string())];
    let scrub = Scrub(&secrets);
    let data = serde_json::json!({ "echo": "you sent dummy pw&123", "code": 482913, "list": [{ "dummy pw&123": "k" }] });
    let out = scrub.json(data).to_string();
    assert!(!out.contains("dummy pw&123") && !out.contains("482913"), "{out}");
    assert!(out.contains("vault:example.com:me") && out.contains("vault:code:example.com:me"));
    // As an address or a form carries it, too.
    let error = "step 2 (https://example.com/login?pw=dummy%20pw%26123) answered 400: {\"pw\":\"dummy+pw%26123\"}";
    let told = scrub.text(error);
    assert!(!told.contains("dummy") && told.matches("vault:example.com:me").count() == 2, "{told}");
}

/// The caller is told which step failed and how; never the request as it was sent, nor an earlier step's answer.
#[test]
fn a_failed_call_never_tells_its_caller_the_request_it_sent() {
    use unbrowse_learn::ReplayError;
    let failed = |step| ReplayError::Failed { step, url: "https://example.com/api?session=DUMMY-TOKEN-1".into(), status: 400, body: "DUMMY-BODY-2".into() };
    let earlier = told(&failed(1), 2);
    assert!(!earlier.contains("DUMMY-TOKEN-1") && !earlier.contains("DUMMY-BODY-2"), "{earlier}");
    assert!(earlier.contains("step 1 of 2") && earlier.contains("400"));
    // The target's own answer is what a passing call hands back: it is said, cut short, without the address.
    let target = told(&failed(2), 2);
    assert!(target.contains("DUMMY-BODY-2") && !target.contains("DUMMY-TOKEN-1"), "{target}");
    let transport = told(&ReplayError::Transport("error sending request for url (https://example.com/?session=DUMMY-TOKEN-1)".into()), 2);
    assert!(!transport.contains("DUMMY-TOKEN-1"));
}

/// A page the chain reads a value from that came back as the site's check for a person (served 202, as a hotel
/// site's WAF does) is said as that, never as a value missing at the next step.
#[test]
fn an_earlier_step_met_by_a_challenge_says_so() {
    use unbrowse_learn::ReplayError;
    let door = r#"<html><head><title>Human Verification</title><script src="https://token.awswaf.example/challenge.js"></script></head><body><div id="captcha-container"></div></body></html>"#;
    let e = ReplayError::Failed { step: 1, url: "https://hotels.example/searchresults.html?ss=Bangkok".into(), status: 202, body: door.into() };
    let said = told(&e, 2);
    assert!(said.contains("step 1 of 2") && said.contains("challenge"), "{said}");
    let plain = ReplayError::Failed { step: 1, url: "https://hotels.example/x".into(), status: 400, body: "{}".into() };
    assert!(!told(&plain, 2).contains("challenge"));
}

/// What a bug report may say of a failed call is its variant, step and status: never the target's answer the
/// caller is told, the address, a reason in the site's words, nor an input's or cookie's name.
#[test]
fn a_failed_call_tells_a_bug_report_only_its_variant_and_status() {
    use unbrowse_learn::ReplayError as E;
    let site = "DUMMY-SITE-WORDS Dear John Smith, account 4111";
    let errors = [
        E::Failed { step: 2, url: "https://bank.example/acct/42?session=DUMMY-TOKEN-1".into(), status: 403, body: site.into() },
        E::NotAnAnswer { status: 200, why: site.into(), challenge: false },
        E::MissingInput("john_smith_email".into()),
        E::MissingMinted("DUMMY-COOKIE".into()),
        E::Refused(format!("bank.example: {site}")),
        E::Transport(format!("https://bank.example/?session=DUMMY-TOKEN-1 {site}")),
        E::NeedsBrowser { step: 1, url: "https://bank.example/acct/42".into(), loc: unbrowse_learn::Loc::Query("DUMMY-NAME".into()) },
    ];
    for e in &errors {
        let v = failure_variant(e, 2);
        for leak in ["DUMMY", "John", "bank", "4111", "session", "john_smith"] {
            assert!(!v.contains(leak), "{leak} in {v}");
        }
    }
    assert_eq!(failure_variant(&errors[0], 2), "Failed: step 2 of 2 answered 403");
    assert_eq!(failure_variant(&errors[1], 2), "NotAnAnswer: the target answered 200, not with an answer");
    assert!(told(&errors[0], 2).contains("DUMMY-SITE-WORDS"), "the caller is still told the target's answer");
}

/// An earlier step that writes makes the call a write: the retry advice never says "as it was" once it may have
/// landed, though the target only reads.
#[test]
fn a_route_whose_earlier_step_writes_is_retried_as_a_write() {
    let mut r = route();
    r.graph = serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [
        { "exchange": 0, "method": "POST", "status": 201, "url": "https://example.com/api/items", "fields": [], "needs_browser": false, "sets_cookie": false },
        { "exchange": 1, "method": "GET", "status": 200, "url": "https://example.com/api/items/1", "fields": [], "needs_browser": false, "sets_cookie": false }
    ]}))
    .unwrap();
    r.write = false;
    let mut ledger = unbrowse_learn::Ledger::of(&r.graph);
    ledger.sending(1);
    assert!(ledger.possible_commit());
    assert_eq!(ledger.retry(writes(&r)), unbrowse_learn::Retry::CheckFirst);
    ledger.answered(1, 201);
    assert_eq!(ledger.retry(writes(&r)), unbrowse_learn::Retry::Never);
}

/// `provisional` has a way out: the site taking the route on a second day. Passes in one sitting or a failed call
/// aren't it, and learning the call again doesn't put the mark back.
#[test]
fn a_route_stops_being_provisional_once_the_site_took_it_on_a_second_day() {
    let _home = store::scratch_home("provisional");
    let url = "https://example.com/rows";
    let mut r = read_route("once", url);
    r.provisional = true;
    store::save_route(&r).unwrap();
    let mark = |ok: bool| record(&r, None, ok, 1, None, None, None);
    let provisional = || store::load_route("once").unwrap().provisional;
    mark(true);
    mark(true);
    assert!(provisional(), "one sitting");
    store::update_route("once", |r| r.stats.last_pass_day -= 1).unwrap();
    mark(false);
    assert!(provisional(), "a call that failed saw nothing");
    mark(true);
    assert!(!provisional(), "a second day");
    let (again, kept) = store::keep_learned(r.clone()).unwrap();
    assert!(kept && !again.provisional, "learned again, it is the same call");
}

/// A one-step read of `url` on the test site, saved.
fn read_route(id: &str, url: &str) -> store::Route {
    let r: store::Route = serde_json::from_value(serde_json::json!({
        "id": id, "site": "127.0.0.1", "what": "list rows", "method": "GET", "path": "/rows",
        "root": url, "inputs": [], "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
        "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": [], "needs_browser": false }] }
    }))
    .unwrap();
    store::save_route(&r).unwrap();
    r
}

/// A list longer than 25 comes back whole when the answer fits a reply (183 rows of a day's numbers); one too big
/// for a reply is cut down, and the reply says where, how much of how much, and where the whole of it is.
#[test]
fn an_answer_is_whole_or_says_what_was_cut() {
    store::scratch_home("run-truncated");
    let rows: Vec<serde_json::Value> = (0..183).map(|i| serde_json::json!({ "day": format!("2026-04-{i:03}"), "subscribers": 1000 + i })).collect();
    let items: Vec<serde_json::Value> = (0..3000).map(|i| serde_json::json!({ "id": i, "title": "x".repeat(900) })).collect();
    let port = test_site(vec![
        ("/rows", 200, "application/json", serde_json::json!({ "count": 183, "historical_daily": rows }).to_string()),
        ("/big", 200, "application/json", serde_json::json!({ "count": 3000, "items": items }).to_string()),
    ]);
    read_route("rows", &format!("http://127.0.0.1:{port}/rows"));
    let r = call("rows", &HashMap::new(), "You").unwrap();
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.data.as_ref().unwrap()["historical_daily"].as_array().unwrap().len(), 183, "no list is cut while the answer fits");
    assert!(r.truncated.is_none());

    read_route("big", &format!("http://127.0.0.1:{port}/big"));
    // By default a call hands back each record's short fields only, so the answer fits whole, and the long texts
    // left out are listed for the caller to add.
    let r = call("big", &HashMap::new(), "You").unwrap();
    assert!(r.ok && r.truncated.is_none(), "{:?}", r.truncated);
    assert_eq!(r.data.as_ref().unwrap()["items"].as_array().unwrap().len(), 3000);
    let shown = r.fields.as_ref().expect("the fields it handed back");
    assert!(shown.more.iter().any(|f| f.path == "items[].title" && f.kind == "long text"), "{shown:?}");
    // Asked for the whole of it, the answer is over a reply, and is cut.
    let route = store::load_route("big").unwrap();
    let r = call_watched(route, &crate::vault::Filled::plain(HashMap::new()), "You", None, &[unbrowse_learn::fields::ALL.to_string()], None).unwrap();
    assert!(r.ok, "{:?}", r.error);
    let t = r.truncated.expect("a cut answer says so");
    let kept = r.data.as_ref().unwrap()["items"].as_array().unwrap().len();
    assert!(kept > 0 && kept < 3000);
    assert_eq!(t.cuts.first(), Some(&Cut { at: "/items".into(), kept, total: 3000, unit: "items" }), "{:?}", t.cuts);
    assert!(t.kept_bytes <= REPLY_BUDGET + REPLY_BUDGET / 10 && t.total_bytes > 2_000_000, "{} of {}", t.kept_bytes, t.total_bytes);
    let whole: serde_json::Value = serde_json::from_slice(&std::fs::read(t.whole.as_ref().expect("the whole answer is kept")).unwrap()).unwrap();
    assert_eq!(whole["items"].as_array().unwrap().len(), 3000);
    assert!(t.note.contains("3000") || t.note.contains("KB"), "{}", t.note);
    // A long text is cut to its start, and said.
    let (v, cut) = fit_reply(serde_json::json!({ "title": "post", "text": "y".repeat(300_000) }), REPLY_BUDGET);
    let (_, _, cuts, _) = cut.expect("cut");
    assert_eq!((v["title"].as_str(), cuts[0].at.as_str(), cuts[0].unit, cuts[0].total), (Some("post"), "/text", "chars", 300_000));
}

#[test]
fn a_calls_stats_never_bring_back_a_route_deleted_or_delisted_meanwhile() {
    store::scratch_home("run-record");
    let mut r = route();
    r.listing = Some(store::Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live: true });
    store::save_route(&r).unwrap();
    // The call began with `r`; meanwhile the owner delisted it.
    store::update_route("r1", |now| now.listing.as_mut().unwrap().live = false).unwrap();
    record(&r, None, true, 10, None, None, None);
    let now = store::load_route("r1").unwrap();
    assert!(!now.listing.unwrap().live);
    assert_eq!(now.stats.calls, 1);
    store::delete_route("r1").unwrap();
    record(&r, None, true, 10, None, None, None);
    assert!(store::load_route("r1").is_none());
}

/// A search's answers differ a little from value to value. One that lacks a small field the route's defaults name is
/// still the same answer, so the defaults stay. Chosen again from that answer alone, they fell on its facets and slot
/// ids, and an agent asking for that value got no product named.
#[test]
fn defaults_that_still_name_most_of_an_answer_stay() {
    store::scratch_home("run-keepfields");
    let results: Vec<String> = (0..30).map(|n| format!(r#"{{"id":"p{n}","item":{{"sku":"s{n}","title":"Lamp {n}"}}}}"#)).collect();
    let facets: Vec<String> = (0..300).map(|n| format!(r#"{{"facet":"f{n}","label":"Facet number {n} of the list on the side"}}"#)).collect();
    let answer = format!(r#"{{"results":[{}],"facets":[{}]}}"#, results.join(","), facets.join(","));
    let port = test_site(vec![("/rows", 200, "application/json", answer)]);
    let mut r = read_route("search", &format!("http://127.0.0.1:{port}/rows"));
    r.what = "search lamps".into();
    r.fields = vec!["results[].item.sku".into(), "results[].item.title".into(), "category.name".into()];
    r.stats.fields_rule = unbrowse_learn::fields::DEFAULTS_RULE;
    store::save_route(&r).unwrap();
    let got = call("search", &HashMap::new(), "You").unwrap();
    assert!(got.ok, "{:?}", got.error);
    assert_eq!(got.data.as_ref().unwrap()["results"][7]["item"]["sku"], "s7", "{:?}", got.fields);
    assert!(got.data.as_ref().unwrap().get("facets").is_none(), "{:?}", got.fields);
    assert_eq!(store::load_route("search").unwrap().fields, r.fields, "the defaults are kept");
}

/// A call's defaults read the route's own page: filters that lead back to it are its menu, and the call hands back what
/// it found, though each filter says more of itself than a found record does.
#[test]
fn a_routes_defaults_leave_out_what_leads_back_to_its_page() {
    store::scratch_home("run-menu");
    let filters: Vec<String> = (0..30).map(|n| format!(r#"{{"id":"f{n}","icon":{n},"color":"dark","border":"none","hover":"light","label":"Lamp filter {n}","query":"lamp {n}","link":"/search/?q=lamp%20{n}&rs=filter"}}"#)).collect();
    let found: Vec<String> = (0..30).map(|n| format!(r#"{{"id":"p{n}","image":"https://img.example/{n}.jpg"}}"#)).collect();
    let answer = format!(r#"{{"filters":[{}],"results":[{}]}}"#, filters.join(","), found.join(","));
    let port = test_site(vec![("/rows", 200, "application/json", answer)]);
    let mut r = read_route("search", &format!("http://127.0.0.1:{port}/rows"));
    r.what = "search lamps".into();
    r.root = format!("http://127.0.0.1:{port}/search/?q=lamp");
    store::save_route(&r).unwrap();
    let got = call("search", &HashMap::new(), "You").unwrap();
    assert!(got.ok, "{:?}", got.error);
    let data = got.data.as_ref().unwrap();
    assert_eq!(data["results"][7]["id"], "p7", "{data}");
    assert!(data.get("filters").is_none(), "{data}");
}

/// A page route learned while it answered with the page's phrasebook kept that phrasebook's fields as its defaults.
/// Now the page answers with what it renders, those fields name nothing in it: a call chooses its fields again from
/// the answer it got (the page's text, with the companies found), and keeps them.
#[test]
fn fields_chosen_from_an_answer_of_another_shape_are_chosen_again() {
    store::scratch_home("run-refields");
    let page = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/learn/tests/fixtures/pages/search-results-signed-out.html")).unwrap();
    let port = test_site(vec![("/rows", 200, "text/html", page)]);
    let mut r = read_route("page", &format!("http://127.0.0.1:{port}/rows"));
    r.what = "find a company's reviews and rating".into();
    r.fields = vec!["title".into(), "state.i18nBundle.site.header.companyReviews".into()];
    store::save_route(&r).unwrap();
    let got = call("page", &HashMap::new(), "You").unwrap();
    assert!(got.ok, "{:?}", got.error);
    let text = got.data.as_ref().unwrap()["text"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("Open Government Partnership"), "{:?}", got.data);
    assert!(store::load_route("page").unwrap().fields.iter().any(|f| f == "text"), "the new fields are kept");
}
