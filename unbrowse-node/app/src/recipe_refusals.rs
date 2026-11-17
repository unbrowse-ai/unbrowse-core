//! A reading of a node's routes folder: why each route `recipe::of_route` refuses is refused, by class, and for the
//! classes a need could cover (the session; a token or authorization header) whether a step of the same site could
//! give the thing. Counts only: no value, no site, no route id is printed.
//!
//! `UNBROWSE_ROUTES=<a node's routes folder> cargo test -p unbrowse-node-app --bin unbrowse-node why_routes_are_refused -- --nocapture`.
//! It reads the folder and writes nothing to it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use unbrowse_learn::graph::Class;
use unbrowse_learn::provenance::At;
use unbrowse_learn::slots::Loc;

use crate::recipe;
use crate::store::{self, Route};

/// The class of a refusal, read from the words of the reason `of_route` gave (its reasons name places and patterns,
/// never values).
fn class_of(why: &str) -> &'static str {
    let has = |s: &str| why.contains(s);
    if has("socket") {
        "a socket"
    } else if has("not read by this node's current rules") {
        "its walk was not read by the current rules"
    } else if has("sends a value nothing the site served") {
        "a value the page made, on a walk held to the stricter sources"
    } else if has("upload") {
        "an upload from this machine"
    } else if has("credential the site never served publicly") {
        "an authorization value with no public source"
    } else if has("credential seen once") {
        "an authorization value seen once, with no source"
    } else if has("credential from an answer to a request the body chose") {
        "a credential from an answer to a request the body chose (an in-route sign-in)"
    } else if has("carries a token the walk saw no public source") {
        "a token-shaped header with no public source"
    } else if has("carries a credential (") {
        "a value the detector reads as a credential, no public source"
    } else if has("is personal and still appears") {
        "a personal value still showing elsewhere"
    } else if has("fragment") {
        "the walked address's fragment"
    } else if has("owner's session gave") {
        "a value the owner's session gave still showing"
    } else if why.starts_with(recipe::LEAK_REFUSAL) {
        "the detector, over the body's bytes"
    } else if has("cookie the body fills itself") || has("connection or cookie header") {
        "a cookie or connection header the body fills itself"
    } else if has("says itself which page") {
        "a header saying which page the request comes from"
    } else if has("no target step") {
        "no target step"
    } else {
        "other"
    }
}

/// The classes a need covers first: a header the caller's session (or a giver) supplies, instead of a value the walk
/// sent as walked.
fn header_class(class: &str) -> bool {
    class.starts_with("an authorization value") || class.starts_with("a token-shaped header") || class.starts_with("a credential from an answer")
}

/// The headers of `route` that carry a value with no source in its own walk (or from an answer to a request the body
/// chose), shaped as a credential or a token: what a need for the header would stand for.
fn unsourced_headers(route: &Route) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in &route.graph.steps {
        for f in &s.fields {
            let Loc::Header(h) = &f.loc else { continue };
            let credential = recipe::credential_field(&f.loc);
            match &f.class {
                Class::Constant { value, origin: None } if credential || recipe::session_shaped(h, value) => {
                    out.insert(h.to_ascii_lowercase());
                }
                Class::Unconfirmed { value } if credential || recipe::session_shaped(h, value) => {
                    out.insert(h.to_ascii_lowercase());
                }
                Class::Derived { .. } if credential => {
                    out.insert(h.to_ascii_lowercase());
                }
                _ => {}
            }
        }
    }
    out
}

/// The cookies `route` sends from the session (a jar's, minted, or a constant a shared body turns into the session's).
fn session_cookies(route: &Route) -> BTreeSet<String> {
    route.graph.steps.iter().flat_map(|s| &s.fields).filter_map(|f| match (&f.loc, &f.class) {
        (Loc::Cookie(n), _) => Some(n.clone()),
        (_, Class::Minted { name }) => Some(name.clone()),
        _ => None,
    }).collect()
}

/// What the steps of one site give, read from what each route records.
#[derive(Default)]
struct Gives {
    /// Header name -> a step of some route of the site reads that header's value from an answer, at a place.
    header_from_answer: BTreeSet<String>,
    /// Cookie name -> a step of some route of the site reads the cookie a reply set, by name.
    cookie_set: BTreeSet<String>,
    /// Some route of the site has a step that is not a read and set a cookie: a sign-in or a choice.
    establishes: bool,
}

fn gives_of(routes: &[&Route]) -> Gives {
    let mut g = Gives::default();
    for r in routes {
        for s in &r.graph.steps {
            if !matches!(s.method.as_str(), "GET" | "HEAD") && s.sets_cookie {
                g.establishes = true;
            }
            for f in &s.fields {
                if let Class::Derived { origin } = &f.class {
                    if let At::SetCookie { name } = &origin.at {
                        g.cookie_set.insert(name.clone());
                    }
                    if let Loc::Header(h) = &f.loc {
                        if matches!(origin.at, At::Json { .. } | At::Header { .. } | At::Text { .. }) {
                            g.header_from_answer.insert(h.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
    }
    g
}

/// The route with each unsourced credential header read as the caller's session's (`Minted`): what `of_route` would
/// say of it if the header were a need some giver meets.
fn as_needing(route: &Route, headers: &BTreeSet<String>) -> Route {
    let mut r = route.clone();
    for s in &mut r.graph.steps {
        for f in &mut s.fields {
            if let Loc::Header(h) = &f.loc {
                if headers.contains(&h.to_ascii_lowercase()) {
                    f.class = Class::Minted { name: h.to_ascii_lowercase() };
                }
            }
        }
    }
    r
}

fn reading(routes: &[Route], gives: &BTreeMap<&String, Gives>, out: &mut String) -> usize {
    let (mut listable, mut refused) = (0usize, 0usize);
    let mut classes: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut refused_sites: BTreeSet<&String> = BTreeSet::new();
    // For the header classes: a giver of the header among the site's routes, an in-route giver, none.
    let (mut header_refused, mut header_given_elsewhere, mut header_given_in_route, mut header_unmet) = (0usize, 0usize, 0usize, 0usize);
    // For every refused route that sends a session cookie: a named giver, only a sign-in-shaped step, none.
    let (mut session_refused, mut session_named, mut session_establishing_only, mut session_unmet) = (0usize, 0usize, 0usize, 0usize);
    // What `of_route` says once the headers are needs: listable, or refused for another class.
    let mut then_listable = 0usize;
    let mut then_listable_with_giver = 0usize;
    let mut then_refused: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut listable_with_session = 0usize;
    for r in routes {
        let cookies = session_cookies(r);
        match recipe::of_route(r) {
            Ok(_) => {
                listable += 1;
                listable_with_session += usize::from(!cookies.is_empty());
            }
            Err(why) => {
                refused += 1;
                refused_sites.insert(&r.site);
                let class = class_of(&why);
                *classes.entry(class).or_default() += 1;
                let g = &gives[&r.site];
                if !cookies.is_empty() {
                    session_refused += 1;
                    if cookies.iter().any(|c| g.cookie_set.contains(c)) {
                        session_named += 1;
                    } else if g.establishes {
                        session_establishing_only += 1;
                    } else {
                        session_unmet += 1;
                    }
                }
                if header_class(class) {
                    header_refused += 1;
                    let hs = unsourced_headers(r);
                    let in_route = class.starts_with("a credential from an answer");
                    let elsewhere = hs.iter().any(|h| g.header_from_answer.contains(h));
                    if in_route {
                        header_given_in_route += 1;
                    } else if elsewhere {
                        header_given_elsewhere += 1;
                    } else {
                        header_unmet += 1;
                    }
                    match recipe::of_route(&as_needing(r, &hs)) {
                        Ok(_) => {
                            then_listable += 1;
                            then_listable_with_giver += usize::from(in_route || elsewhere);
                        }
                        Err(w) => *then_refused.entry(class_of(&w)).or_default() += 1,
                    }
                }
            }
        }
    }
        out.push_str(&format!("`recipe::of_route`: {listable} listable ({listable_with_session} of them send a session cookie), {refused} refused, on {} sites.\n\n", refused_sites.len()));
    out.push_str("| Why refused (the first reason `of_route` gives) | Routes |\n|---|---|\n");
    let mut sorted: Vec<_> = classes.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1));
    for (c, n) in sorted {
        out.push_str(&format!("| {c} | {n} |\n"));
    }
    out.push_str(&format!("\nThe header classes (authorization, token-shaped header, in-route sign-in token): {header_refused} refused routes.\n\n"));
    out.push_str("| A giver of the header | Routes |\n|---|---|\n");
    out.push_str(&format!("| in the route itself (a step whose answer holds it, to which the body sends the caller's values) | {header_given_in_route} |\n"));
    out.push_str(&format!("| another route of the same site reads that header from an answer | {header_given_elsewhere} |\n"));
    out.push_str(&format!("| none among the site's routes | {header_unmet} |\n"));
    out.push_str(&format!("\nWith each such header read as a need (`Minted`, met by the caller's session or a giver): {then_listable} would compile and pass the checks, {then_listable_with_giver} of them with a giver among routes; still refused:\n\n"));
    for (c, n) in &then_refused {
        out.push_str(&format!("- {c}: {n}\n"));
    }
    out.push_str(&format!("\nThe session: {session_refused} refused routes send a session cookie (for other reasons refused; a cookie alone never refuses a body).\n\n"));
    out.push_str("| A giver of the session cookie | Routes |\n|---|---|\n");
    out.push_str(&format!("| a step of the site's routes reads that cookie, by name, from a reply that set it | {session_named} |\n"));
    out.push_str(&format!("| no named giver, but the site has a step that is not a read and set a cookie (a sign-in or a choice) | {session_establishing_only} |\n"));
    out.push_str(&format!("| none among the site's routes | {session_unmet} |\n"));
    listable + refused
}

/// What a refused route's session-bound values are, and what `of_route` says once each is a need: a cookie a step of the
/// route itself read from a reply that set it (the body would fill it itself), a header that repeats a cookie's value
/// (a page copying its session cookie into a header), and a credential or token header with no public source.
fn as_needs(route: &Route) -> (Route, BTreeSet<&'static str>) {
    let mut r = route.clone();
    let mut kinds = BTreeSet::new();
    let cookie_values: BTreeSet<String> = route.graph.steps.iter().flat_map(|s| &s.fields).filter_map(|f| match (&f.loc, &f.class) {
        (Loc::Cookie(_), Class::Constant { value, .. } | Class::Unconfirmed { value }) if value.len() >= 8 => Some(value.clone()),
        _ => None,
    }).collect();
    let headers = unsourced_headers(route);
    for s in &mut r.graph.steps {
        for f in &mut s.fields {
            let to = match (&f.loc, &f.class) {
                (Loc::Cookie(n), Class::Derived { origin }) if matches!(origin.at, At::SetCookie { .. }) => Some(("a cookie the route's own step set", n.clone())),
                (Loc::Cookie(n), Class::Input { .. } | Class::Derived { .. }) => Some(("a cookie the body would fill from an input or an answer", n.clone())),
                (Loc::Header(h), Class::Constant { value, .. } | Class::Unconfirmed { value }) if cookie_values.contains(value) => Some(("a header repeating a cookie's value", h.to_ascii_lowercase())),
                (Loc::Header(h), _) if headers.contains(&h.to_ascii_lowercase()) => Some(("a credential or token header with no public source", h.to_ascii_lowercase())),
                _ => None,
            };
            if let Some((kind, name)) = to {
                kinds.insert(kind);
                f.class = Class::Minted { name };
            }
        }
    }
    (r, kinds)
}

fn needs_reading(routes: &[Route], gives: &BTreeMap<&String, Gives>, out: &mut String) {
    let mut personal: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_kinds: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut still: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut refused, mut touched, mut passes, mut passes_with_giver) = (0usize, 0usize, 0usize, 0usize);
    for r in routes {
        let Err(why) = recipe::of_route(r) else { continue };
        refused += 1;
        if class_of(&why).starts_with("a personal value") {
            let kind = why.split("the value at step ").nth(1).and_then(|t| t.split_whitespace().nth(1)).unwrap_or("?").trim_end_matches(['[', ']', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']).to_string();
            *personal.entry(kind).or_default() += 1;
        }
        let (needy, kinds) = as_needs(r);
        if kinds.is_empty() {
            continue;
        }
        touched += 1;
        let key = kinds.iter().copied().collect::<Vec<_>>().join(" + ");
        let e = by_kinds.entry(key).or_default();
        e.0 += 1;
        // A giver: the route's own step that set the cookie, another route of the site that sets it by name or reads
        // the header from an answer, or a sign-in-shaped step of the site.
        let g = &gives[&r.site];
        let own = kinds.contains("a cookie the route's own step set");
        let named = needy.graph.steps.iter().flat_map(|s| &s.fields).any(|f| match (&f.loc, &f.class) {
            (Loc::Cookie(n), Class::Minted { .. }) => g.cookie_set.contains(n),
            (Loc::Header(h), Class::Minted { .. }) => g.header_from_answer.contains(&h.to_ascii_lowercase()),
            _ => false,
        });
        let giver = own || named || g.establishes;
        match recipe::of_route(&needy) {
            Ok(_) => {
                passes += 1;
                e.1 += 1;
                if giver {
                    passes_with_giver += 1;
                    e.2 += 1;
                }
            }
            Err(w) => *still.entry(class_of(&w)).or_default() += 1,
        }
    }
    out.push_str(&format!("\n### The needs reading\n\nOf {refused} refused routes, the personal value still showing is, by its place: {}.\n\n",
        personal.iter().map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", ")));
    out.push_str(&format!("{touched} refused routes have a session-bound value a need would stand for. Each such value read as a need (`Minted`), `of_route` then passes {passes}; {passes_with_giver} of them have a possible giver (the route's own step, a named giver of the site, or a sign-in-shaped step of the site).\n\n"));
    out.push_str("| Session-bound values in the route | Routes | Then listable | With a possible giver |\n|---|---|---|---|\n");
    for (k, (n, p, g)) in &by_kinds {
        out.push_str(&format!("| {k} | {n} | {p} | {g} |\n"));
    }
    out.push_str("\nStill refused once those are needs:\n\n");
    for (c, n) in &still {
        out.push_str(&format!("- {c}: {n}\n"));
    }
}

#[test]
fn why_routes_are_refused() {
    let _offline = unbrowse_learn::http::offline();
    let Some(dir) = std::env::var_os("UNBROWSE_ROUTES") else { return };
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).expect("the routes folder").filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    let mut routes: Vec<Route> = Vec::new();
    let mut unread = 0usize;
    for file in &files {
        match std::fs::read(file).ok().and_then(|b| unbrowse_files::ROUTE.read::<Route>(&b).ok()) {
            Some(r) => routes.push(r),
            None => unread += 1,
        }
    }
    let mut by_site: BTreeMap<String, Vec<&Route>> = BTreeMap::new();
    for r in &routes {
        by_site.entry(r.site.clone()).or_default().push(r);
    }
    let gives: BTreeMap<&String, Gives> = by_site.iter().map(|(s, rs)| (s, gives_of(rs))).collect();

    let mut out = format!("{} route files: {} read, {unread} not read by this build; {} sites.\n\n## As the routes stand\n\n", files.len(), routes.len(), by_site.len());
    assert_eq!(reading(&routes, &gives, &mut out), routes.len());
    // Beneath the gate of a walk not read by the current rules: each route as if its walk were read again by them and
    // found clean (no fragment, nothing the page made). A reading of what the next reasons are, never a listing.
    let lifted: Vec<Route> = routes.iter().cloned().map(|mut r| {
        if r.read_by == Some(store::ReadBy::current()) {
            return r;
        }
        r.read_by = Some(store::ReadBy::current());
        r.walk_without_fragment = true;
        r.page_made = Some(Vec::new());
        r
    }).collect();
    out.push_str("\n## Beneath the walk-reading gate (each walk as if read again by the current rules and found clean)\n\n");
    assert_eq!(reading(&lifted, &gives, &mut out), routes.len());
    needs_reading(&lifted, &gives, &mut out);
    eprintln!("{out}");
    if let Some(p) = std::env::var_os("NEEDS_OUT") {
        std::fs::write(p, out).expect("the report");
    }
}
