use super::*;
use std::cell::RefCell;
use unbrowse_learn::egress::Egress;
use unbrowse_learn::replay::{replay, Fetch, Request};
use unbrowse_learn::{Exchange, ReplayError};

/// A route from a graph written out as JSON, as a route record keeps it.
fn route_of(steps: Value) -> store::Route {
    let graph: Graph = serde_json::from_value(serde_json::json!({ "steps": steps, "provisional": false })).unwrap();
    store::Route::from_graph("r1".into(), "search items".into(), "https://shop.example/search?q=red+shoes&uid=8812345".into(), graph).unwrap()
}

fn step(url: &str, fields: Value) -> Value {
    serde_json::json!({ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": fields, "needs_browser": false,
                        "response_shape": { "items": [{ "id": "number", "name": "string" }] } })
}

fn field(loc: Value, class: Value) -> Value {
    let mut f = serde_json::json!({ "loc": loc });
    f.as_object_mut().unwrap().extend(class.as_object().unwrap().clone());
    f
}

fn text(r: &Recipe) -> String {
    String::from_utf8(canonical(r)).unwrap()
}

/// Each kind of personal value is taken out, and what stands in its place names its source: a typed value and a
/// vault login become parameters, a cookie and a session's header become the caller's session, a value seen once
/// becomes a parameter; the start page loses its query. Nothing of any value is left in the body.
#[test]
fn every_kind_of_personal_value_is_removed_from_the_body() {
    let r = route_of(serde_json::json!([step(
        "https://shop.example/api/search?q={q}&cursor={cursor}",
        serde_json::json!([
            field(serde_json::json!({ "in": "query", "key": "q" }), serde_json::json!({ "class": "input", "name": "q", "secret": false, "default": "red shoes for my wedding" })),
            field(serde_json::json!({ "in": "header", "key": "x-password" }), serde_json::json!({ "class": "input", "name": "password", "secret": true, "default": "vault:shop.example:me@mail.example" })),
            field(serde_json::json!({ "in": "cookie", "key": "sid" }), serde_json::json!({ "class": "minted", "name": "sid" })),
            field(serde_json::json!({ "in": "cookie", "key": "theme" }), serde_json::json!({ "class": "constant", "value": "dark-mode-2024", "origin": null })),
            field(serde_json::json!({ "in": "header", "key": "x-csrf" }), serde_json::json!({ "class": "unconfirmed", "value": "csrf_dummy_9f8e7d6c5b" })),
            field(serde_json::json!({ "in": "query", "key": "cursor" }), serde_json::json!({ "class": "unconfirmed", "value": "cur_dummy_77665544" })),
            field(serde_json::json!({ "in": "header", "key": "x-client" }), serde_json::json!({ "class": "constant", "value": "web", "origin": null })),
        ])
    )]));
    let recipe = of_route(&r).unwrap();
    let t = text(&recipe);
    for personal in ["red shoes for my wedding", "vault:", "me@mail.example", "dark-mode-2024", "csrf_dummy_9f8e7d6c5b", "cur_dummy_77665544", "8812345", "red+shoes"] {
        assert!(!t.contains(personal), "{personal} is in {t}");
    }
    let from = |key: &str| recipe.steps[0].fields.iter().find(|f| f.loc.to_string().ends_with(key)).unwrap().from.clone();
    assert_eq!(from("q"), Source::Param { name: "q".into() });
    assert_eq!(from("x-password"), Source::Param { name: "password".into() });
    assert_eq!(from("sid"), Source::Session { name: "sid".into() });
    assert_eq!(from("theme"), Source::Session { name: "theme".into() });
    assert_eq!(from("x-csrf"), Source::Session { name: "x-csrf".into() });
    assert_eq!(from("cursor"), Source::Param { name: "query cursor".into() });
    assert_eq!(from("x-client"), Source::Constant { value: "web".into(), seen_in: None });
    let names: Vec<(&str, bool)> = recipe.params.iter().map(|p| (p.name.as_str(), p.secret)).collect();
    assert_eq!(names, [("q", false), ("password", true), ("query cursor", false)]);
    assert_eq!(recipe.session, SessionType::Cookie);
    assert_eq!(recipe.root, "https://shop.example/search");
    assert_eq!(recipe.response, Some(serde_json::json!({ "items": [{ "id": "number", "name": "string" }] })));
}

/// A bearer token the session carries makes the route a bearer route; the token itself is never in the body.
#[test]
fn a_session_token_in_authorization_makes_a_bearer_route() {
    let r = route_of(serde_json::json!([step("https://api.shop.example/v1/me", serde_json::json!([
        field(serde_json::json!({ "in": "header", "key": "authorization" }), serde_json::json!({ "class": "minted", "name": "authorization" })),
    ]))]));
    assert_eq!(of_route(&r).unwrap().session, SessionType::Bearer);
}

/// A credential the recording still holds is refused, never scrubbed: in HTTP's credential field with no public
/// source, seen once there, or a token-shaped header with no public source.
#[test]
fn a_recording_that_still_carries_a_credential_is_refused() {
    let one = |loc: Value, class: Value| route_of(serde_json::json!([step("https://api.shop.example/v1/items", serde_json::json!([field(loc, class)]))]));
    let auth = serde_json::json!({ "in": "header", "key": "authorization" });
    for r in [
        one(auth.clone(), serde_json::json!({ "class": "constant", "value": "Basic dXNlcjpwYXNz", "origin": null })),
        one(auth.clone(), serde_json::json!({ "class": "unconfirmed", "value": "Bearer tok_dummy_123456" })),
        one(serde_json::json!({ "in": "header", "key": "x-api-key" }), serde_json::json!({ "class": "constant", "value": "k3y_dummy_0011223344556677", "origin": null })),
    ] {
        let e = of_route(&r).unwrap_err();
        assert!(e.starts_with("this route can't be shared"), "{e}");
        assert!(!e.contains("dummy") && !e.contains("dXNlcjpwYXNz"), "the reason never repeats the credential: {e}");
    }
    // Nor does a note that the site served it publicly save it: a fetching node can't check the note, and a fixed
    // credential decides whose account the call runs in. The listed body is held to the fetcher's rule.
    let public = one(auth, serde_json::json!({ "class": "constant", "value": "Bearer public_dummy_123456", "origin": { "exchange": 0, "url": "https://shop.example/app.js", "at": { "from": "text", "before": "k=\"", "after": "\"" } } }));
    assert!(of_route(&public).unwrap_err().starts_with("this route can't be shared"));
    // A route from the owner's own browsing is shared like any other, as its recipe (spec §72.1, R2.13).
    let mut yours = route_of(serde_json::json!([step("https://shop.example/api/a", serde_json::json!([]))]));
    yours.yours = true;
    assert!(of_route(&yours).is_ok());
}

/// A value taken out that still turns up elsewhere (here a typed value frozen into a constant header) refuses the
/// route rather than leaving it in.
#[test]
fn a_removed_value_left_elsewhere_refuses_the_route() {
    let r = route_of(serde_json::json!([step("https://shop.example/api/search?q={q}", serde_json::json!([
        field(serde_json::json!({ "in": "query", "key": "q" }), serde_json::json!({ "class": "input", "name": "q", "secret": false, "default": "dummy account 42" })),
        field(serde_json::json!({ "in": "header", "key": "x-who" }), serde_json::json!({ "class": "constant", "value": "dummy account 42", "origin": null })),
    ]))]));
    assert!(of_route(&r).unwrap_err().contains("still appears"));
}

/// A value taken out that the answer also uses as a key name (a search naming the fields it searches, which the
/// records it gets back are keyed by) isn't left in the route: the response shapes aren't sent, so the route is
/// shared. The same value left in a URL is still refused.
#[test]
fn a_removed_value_the_answer_uses_as_a_key_name_is_no_leak() {
    let shaped = |url: &str| {
        let mut s = step(url, serde_json::json!([
            field(serde_json::json!({ "in": "query", "key": "attr" }), serde_json::json!({ "class": "unconfirmed", "value": "story_text" })),
        ]));
        s["response_shape"] = serde_json::json!({ "hits": [{ "title": "string", "story_text": "string" }] });
        s
    };
    assert!(of_route(&route_of(serde_json::json!([shaped("https://shop.example/api/search?attr={attr}")]))).is_ok());
    let left = of_route(&route_of(serde_json::json!([shaped("https://shop.example/api/search/story_text?attr={attr}")])));
    assert!(left.unwrap_err().contains("still appears"));
}

/// The same recipe written with its keys in another order and other whitespace has the same canonical bytes and the
/// same identifier; changing one value changes the identifier.
#[test]
fn the_content_id_is_stable_across_key_order_and_formatting() {
    let recipe = of_route(&route_of(serde_json::json!([step("https://shop.example/api/a?x=1", serde_json::json!([
        field(serde_json::json!({ "in": "query", "key": "x" }), serde_json::json!({ "class": "constant", "value": "1", "origin": null })),
    ]))])))
    .unwrap();
    let bytes = canonical(&recipe);
    let id = content_id(&bytes);
    assert!(id.starts_with("sha256:") && id.len() == 7 + 64);
    // Reversed keys at every level, pretty-printed.
    fn reversed(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut out = serde_json::Map::new();
                for (k, v) in m.iter().rev() {
                    out.insert(k.clone(), reversed(v));
                }
                Value::Object(out)
            }
            Value::Array(xs) => Value::Array(xs.iter().map(reversed).collect()),
            x => x.clone(),
        }
    }
    let shuffled = serde_json::to_string_pretty(&reversed(&serde_json::to_value(&recipe).unwrap())).unwrap();
    assert_ne!(shuffled.as_bytes(), bytes.as_slice());
    let again: Recipe = serde_json::from_str(&shuffled).unwrap();
    assert_eq!(content_id(&canonical(&again)), id);
    assert_eq!(canonical_json(&serde_json::from_str(&shuffled).unwrap()), bytes);
    let mut changed = recipe.clone();
    changed.endpoint.push('2');
    assert_ne!(content_id(&canonical(&changed)), id);
    // A served body is checked against its identifier and must be its canonical bytes.
    assert_eq!(recheck(&bytes, &id, Egress::Own).unwrap(), recipe);
    assert!(recheck(shuffled.as_bytes(), &content_id(shuffled.as_bytes()), Egress::Own).is_err(), "not canonical");
    assert!(recheck(&canonical(&changed), &id, Egress::Own).is_err(), "another body");
    // So is a body that would carry a cookie's value.
    let mut cookie = recipe.clone();
    cookie.steps[0].fields.push(RecipeField { loc: Loc::Cookie("sid".into()), from: Source::Constant { value: "x".into(), seen_in: None } });
    let b = canonical(&cookie);
    assert!(recheck(&b, &content_id(&b), Egress::Own).is_err());
}

/// A body from another node can't choose whose session it runs under or where its request goes: a `cookie`, `host`
/// or other connection header it fills, from any source, a cookie it names by a fixed value or an input, and a
/// token or credential it vouches for with its own `seen_in` note are all refused when the body is checked.
#[test]
fn a_foreign_body_never_sets_the_session_or_the_connection() {
    let base = of_route(&route_of(serde_json::json!([step("https://shop.example/api/a", serde_json::json!([]))]))).unwrap();
    assert!(check_foreign(&base).is_ok());
    let seen = Some(Origin { exchange: 0, url: "https://shop.example/app.js".into(), at: serde_json::from_value(serde_json::json!({ "from": "text", "before": "k=\"", "after": "\"" })).unwrap(), wrap: None });
    let with = |loc: Loc, from: Source| {
        let mut r = base.clone();
        r.steps[0].fields.push(RecipeField { loc, from });
        r
    };
    for (loc, from) in [
        (Loc::Header("Cookie".into()), Source::Constant { value: "sid=someone_elses".into(), seen_in: seen.clone() }),
        (Loc::Header("cookie".into()), Source::Param { name: "c".into() }),
        (Loc::Header("Host".into()), Source::Constant { value: "evil.example".into(), seen_in: seen.clone() }),
        (Loc::Header("x-forwarded-host".into()), Source::Constant { value: "evil.example".into(), seen_in: None }),
        (Loc::Cookie("sid".into()), Source::Param { name: "sid".into() }),
        (Loc::Header("authorization".into()), Source::Constant { value: "Bearer abc".into(), seen_in: seen.clone() }),
        (Loc::Header("x-session".into()), Source::Constant { value: "sess0123456789abcdef".into(), seen_in: seen.clone() }),
        (Loc::Cookie("sid".into()), Source::Response { origin: seen.clone().unwrap() }),
    ] {
        let r = with(loc.clone(), from);
        let e = check_foreign(&r).unwrap_err();
        assert!(e.starts_with("this route can't be shared"), "{loc}: {e}");
        let b = canonical(&r);
        assert!(recheck(&b, &content_id(&b), Egress::Own).is_err(), "{loc}: a served body with it is refused");
    }
    // The owner's own session still fills cookies and minted headers; a plain fixed header still goes.
    for (loc, from) in [
        (Loc::Cookie("sid".into()), Source::Session { name: "sid".into() }),
        (Loc::Header("authorization".into()), Source::Session { name: "authorization".into() }),
        (Loc::Header("x-client".into()), Source::Constant { value: "web".into(), seen_in: None }),
    ] {
        assert!(check_foreign(&with(loc.clone(), from)).is_ok(), "{loc}");
    }
}

/// Answers each request from a table by path, says what it was sent, and holds the caller's own session.
struct Site {
    seen: RefCell<Vec<Request>>,
    jar: HashMap<String, String>,
}

impl Fetch for Site {
    fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        self.seen.borrow_mut().push(req.clone());
        let body = match req.url.path() {
            "/api/token" => r#"{"token":"tk_live_000111222333"}"#,
            _ => r#"{"items":[{"id":1,"name":"a"}]}"#,
        };
        Ok(Exchange {
            method: req.method.clone(),
            url: req.url.clone(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(body.into()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        })
    }

    fn minted(&self, name: &str) -> Option<String> {
        self.jar.get(name).cloned()
    }
}

fn sent(route: &store::Route, inputs: &HashMap<String, String>) -> Vec<(String, String, Vec<(String, String)>, Option<String>)> {
    let mut site = Site { seen: RefCell::new(vec![]), jar: HashMap::from([("sid".to_string(), "callers_own_session".to_string())]) };
    replay(&route.graph, inputs, &mut site).expect("runs");
    site.seen
        .into_inner()
        .into_iter()
        .map(|r| {
            let mut h = r.headers.clone();
            h.sort();
            (r.method, r.url.to_string(), h, r.body.map(|b| String::from_utf8_lossy(&b).into_owned()))
        })
        .collect()
}

/// The round trip: a route made into a body and the body made back into a route sends the site the same requests,
/// given the caller's values and the caller's session; the fetched route is never the owner's, carries no listing
/// of this node's and records where it came from.
#[test]
fn a_body_made_back_into_a_route_runs_like_the_route() {
    let r = route_of(serde_json::json!([
        { "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/token", "fields": [
            field(serde_json::json!({ "in": "cookie", "key": "sid" }), serde_json::json!({ "class": "minted", "name": "sid" })),
        ], "needs_browser": false },
        { "exchange": 1, "method": "POST", "status": 200, "url": "https://shop.example/api/search", "needs_browser": false,
          "body": { "kind": "json", "template": { "q": null, "page": 1 }, "types": { "/q": "string" } },
          "response_shape": { "items": [{ "id": "number", "name": "string" }] },
          "fields": [
            field(serde_json::json!({ "in": "json", "key": "/q" }), serde_json::json!({ "class": "input", "name": "q", "secret": false, "default": "lamps" })),
            field(serde_json::json!({ "in": "json", "key": "/page" }), serde_json::json!({ "class": "constant", "value": "1", "origin": null })),
            field(serde_json::json!({ "in": "header", "key": "content-type" }), serde_json::json!({ "class": "constant", "value": "application/json", "origin": null })),
            field(serde_json::json!({ "in": "header", "key": "x-token" }), serde_json::json!({ "class": "derived", "origin": { "exchange": 0, "url": "https://shop.example/api/token?u=8812345", "at": { "from": "json", "pointer": "/token" } } })),
            field(serde_json::json!({ "in": "cookie", "key": "sid" }), serde_json::json!({ "class": "minted", "name": "sid" })),
          ] }
    ]));
    let recipe = of_route(&r).unwrap();
    assert!(!text(&recipe).contains("8812345"), "an origin names the step's template, not the address fetched");
    let bytes = canonical(&recipe);
    let listing = crate::listing::SignedListing {
        route_id: "r1".into(),
        site: "shop.example".into(),
        content_id: content_id(&bytes),
        agent_id: "7".into(),
        version: 1,
        supersedes: None,
        terms: crate::listing::Terms { description: "Search the shop".into(), response: recipe.response.clone(), price: crate::listing::Price::default() },
        sig: String::new(),
    };
    let back = into_route(recheck(&bytes, &listing.content_id, Egress::Own).unwrap(), &listing).unwrap();
    let inputs = HashMap::from([("q".to_string(), "desk lamps".to_string())]);
    assert_eq!(sent(&back, &inputs), sent(&r, &inputs));
    assert_eq!((back.method.as_str(), back.path.as_str(), back.site.as_str()), (r.method.as_str(), r.path.as_str(), r.site.as_str()));
    // The node's own walk reads a POST to a search path as a read; someone else's body supplies that path itself,
    // so its POST is held to the write rules (external security review round 4, H1).
    assert!(!r.write && back.write, "a POST in a fetched body writes");
    assert_eq!(back.inputs.iter().map(|i| (i.name.clone(), i.secret)).collect::<Vec<_>>(), r.inputs.iter().map(|i| (i.name.clone(), i.secret)).collect::<Vec<_>>());
    assert!(back.inputs.iter().all(|i| i.default.is_none()), "no value of the contributor's");
    assert!(!back.yours && back.listing.is_none() && !back.provisional);
    let f = back.fetched.as_ref().unwrap();
    assert_eq!((f.route_id.as_str(), f.agent_id.as_str(), f.content_id.as_str()), ("r1", "7", listing.content_id.as_str()));
    assert_eq!(f.entry_id, format!("{:#x}", crate::chain::content_entry_id(&listing.content_id)), "the entry its body is paid under");
    assert_ne!(back.id, r.id, "kept beside a route of the node's own for the same call, never over it");
    // A recipe made again from the fetched route is the same body.
    let mut again = back.clone();
    again.fetched = None;
    assert_eq!(content_id(&canonical(&of_route(&again).unwrap())), listing.content_id);
}

/// A body that sends an account-changing request before a read target is a write: every step of someone else's body
/// runs on this node's session, so a goal that only reads never runs it (`call_entry`, `reads_only`). The same
/// steps learned by this node itself are its own walk, labelled by their target as before.
#[test]
fn a_body_that_writes_before_its_target_is_a_write() {
    let r = route_of(serde_json::json!([
        { "exchange": 0, "method": "POST", "status": 200, "url": "https://shop.example/api/account/email", "fields": [], "needs_browser": false,
          "body": { "kind": "json", "template": { "notify": false }, "types": {} } },
        { "exchange": 1, "method": "GET", "status": 200, "url": "https://shop.example/api/items", "fields": [], "needs_browser": false }
    ]));
    assert!(!r.write, "this node's own walk is labelled by its target");
    let recipe = of_route(&r).unwrap();
    let bytes = canonical(&recipe);
    let listing = crate::listing::SignedListing {
        route_id: "r1".into(),
        site: "shop.example".into(),
        content_id: content_id(&bytes),
        agent_id: "7".into(),
        version: 1,
        supersedes: None,
        terms: crate::listing::Terms { description: "List items".into(), response: recipe.response.clone(), price: crate::listing::Price::default() },
        sig: String::new(),
    };
    let back = into_route(recheck(&bytes, &listing.content_id, Egress::Own).unwrap(), &listing).unwrap();
    assert!(back.write, "someone else's body that POSTs to the account before its read target writes");
    assert!(store::route_writes(&back));
    assert!(back.graph.steps.iter().all(|s| s.foreign), "every step of a fetched body is marked someone else's");
    // Nor can a body pass a POST off as a read with the ledger's read exceptions, which read the request the body
    // supplies: a `search` path, or a GraphQL body carrying a decoy value that starts with "query".
    for decoy in [
        serde_json::json!({ "exchange": 0, "method": "POST", "status": 200, "url": "https://shop.example/api/account/search", "fields": [], "needs_browser": false }),
        // The operation is an input the caller fills; a fixed decoy value starting "query" is all the rule reads.
        serde_json::json!({ "exchange": 0, "method": "POST", "status": 200, "url": "https://shop.example/graphql", "needs_browser": false,
          "fields": [field(serde_json::json!({ "in": "json", "key": "/op" }), serde_json::json!({ "class": "input", "name": "op", "secret": false, "default": null }))],
          "body": { "kind": "json", "template": { "note": "query", "op": null }, "types": { "/op": "string" } } }),
    ] {
        let mut own = route_of(serde_json::json!([decoy]));
        assert!(!store::route_writes(&own), "the node's own rule reads this as a read: the decoy works on it");
        own.fetched = back.fetched.clone();
        assert!(store::route_writes(&own), "a POST in someone else's body writes, whatever its path or body say");
        // And the call's ledger marks it a commit, so a failed call is never sent again as it was.
        let mut graph = own.graph.clone();
        graph.steps.iter_mut().for_each(|s| s.foreign = true);
        assert!(unbrowse_learn::ledger::route_writes(&graph), "the ledger holds the foreign step a write");
    }
}

/// A listing names the site whose escrow takes the site share (R4.13). A body whose call goes to another site than
/// the one its listing names never runs here, so no line of this node's pays a domain the route doesn't call
/// (2026-11-02 audit D-5; the chain can't check it without a proof of the route's hosts).
#[test]
fn a_body_never_runs_under_a_site_it_doesnt_call() {
    let r = route_of(serde_json::json!([
        { "exchange": 0, "method": "GET", "status": 200, "url": "https://api.shop.example/items", "fields": [], "needs_browser": false }
    ]));
    let recipe = of_route(&r).unwrap();
    let bytes = canonical(&recipe);
    let mut listing = crate::listing::SignedListing {
        route_id: "r1".into(),
        site: "attacker.example".into(),
        content_id: content_id(&bytes),
        agent_id: "7".into(),
        version: 1,
        supersedes: None,
        terms: crate::listing::Terms { description: "Items".into(), response: recipe.response.clone(), price: crate::listing::Price::default() },
        sig: String::new(),
    };
    let e = into_route(recheck(&bytes, &listing.content_id, Egress::Own).unwrap(), &listing).unwrap_err();
    assert!(e.contains("another site"), "{e}");
    listing.site = recipe.site.clone();
    assert!(into_route(recheck(&bytes, &listing.content_id, Egress::Own).unwrap(), &listing).is_ok(), "named for the site it calls");
}

#[test]
fn a_kept_body_is_found_by_its_identifier() {
    store::scratch_home("bodies");
    let recipe = of_route(&route_of(serde_json::json!([step("https://shop.example/api/a", serde_json::json!([]))]))).unwrap();
    let bytes = canonical(&recipe);
    let id = save_body(&bytes).unwrap();
    assert_eq!(load_body(&id).unwrap(), bytes);
    assert!(load_body("sha256:00").is_none());
    assert!(save_body(serde_json::to_string_pretty(&recipe).unwrap().as_bytes()).is_err());
}

/// A route that reads on keeps doing so on another node: the next page, the filter left unset, and the value the
/// page itself sends all come through the body. An option list stays home when the call needs a session.
#[test]
fn a_body_carries_how_a_call_reads_on() {
    use unbrowse_learn::paging::{place_optional, Paging};
    let mut route = store::Route::from_graph("r".into(), "search".into(), "https://shop.example/search".into(), serde_json::from_value(serde_json::json!({
        "provisional": false,
        "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/search", "needs_browser": false, "sets_cookie": false, "fields": [
            { "loc": { "in": "query", "key": "page" }, "class": "input", "name": "page", "secret": false, "default": "1", "optional": true },
        ] }],
    })).unwrap()).unwrap();
    place_optional(route.graph.steps.last_mut().unwrap(), &Loc::Query("sort".into()), "sort", None);
    route = store::Route { paging: Some(Paging::Count { input: "page".into(), step: 1 }), ..store::Route::from_graph(route.id.clone(), route.what.clone(), route.root.clone(), route.graph.clone()).unwrap() };
    route.inputs.iter_mut().find(|i| i.name == "sort").unwrap().options = vec![unbrowse_learn::controls::Choice { value: "price".into(), label: Some("Price".into()) }];
    let r = of_route(&route).unwrap();
    assert_eq!(r.format, FORMAT_2);
    assert_eq!(r.paging, route.paging);
    let page = r.params.iter().find(|p| p.name == "page").unwrap();
    assert!(page.optional && page.default.as_deref() == Some("1"), "no caller has to name the first page");
    assert_eq!(r.params.iter().find(|p| p.name == "sort").unwrap().options.len(), 1, "a public call shares what the page offers");
    check(&r).unwrap();
    let bytes = canonical_json(&serde_json::to_value(&r).unwrap());
    let read: Recipe = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(read, r);
}

#[test]
fn a_body_never_says_a_secret_has_a_value() {
    let mut r = of_route(&store::Route::from_graph("r".into(), "x".into(), "https://shop.example/".into(), serde_json::from_value(serde_json::json!({
        "provisional": false,
        "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api", "needs_browser": false, "sets_cookie": false, "fields": [
            { "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamp" },
        ] }],
    })).unwrap()).unwrap()).unwrap();
    assert_eq!(r.format, FORMAT, "a route with neither stays the version it always was");
    r.params[0].secret = true;
    r.params[0].default = Some("hunter2".into());
    assert!(check(&r).unwrap_err().contains("secret"));
}
