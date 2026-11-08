//! Which routes feed which: a route whose answer lists the values another route of the site takes.
//!
//! A route's own graph says where each value of one call comes from, within that call. Between routes nothing did: a
//! search and the detail page of one of its results were two records with nothing joining them, so a detail route
//! learned straight from its own page had a slug with no source, and no way to say it was anyone's to know.
//!
//! An edge is read off an answer when it comes back, from two properties of what it lists:
//!
//! - **the value itself**: a record in the answer holds, whole, a value the other route takes (its default, or one
//!   the page offers for it). A value the call was itself asked with is not one: an answer that says back what it
//!   was asked is no list of what to ask next.
//! - **an address**: a record in the answer links to the other route's own address, with every fixed part of it the
//!   same; the piece in the input's place is a value the input takes. An address made only of variable parts fixes
//!   nothing, so it never matches on shape alone.
//!
//! The edge is kept on the route it feeds (`store::Route::feeds`) and handed to the caller of the route that feeds it
//! (`Next`), so a list's caller sees which route reads each record further. When the feeding route sends no session
//! and its answer carried the other route's own default, that default is the site's to show anyone, not the
//! contributor's: `recipe::compile` doesn't take it for a personal value.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unbrowse_learn::provenance::MIN_TRACEABLE;
use unbrowse_learn::{Class, Loc};

use crate::store::{self, Route};

/// The most listed values read from one answer, and from one list in it.
const MOST_VALUES: usize = 20_000;
const MOST_RECORDS: usize = 500;

/// Another route whose answers carry the values one of this route's inputs takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    /// The input of this route the values go to.
    pub input: String,
    /// The route whose answer lists them.
    pub route: String,
    /// Where in that answer, by the path a caller names a field with (`items[].slug`).
    pub at: String,
    /// When the field holds an address of this route's, the part of it that is the value (a path segment, a query
    /// value). None when the field holds the value whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<Loc>,
    /// This route's own default, as an answer of that route showed it to a call that sent no session: the value is
    /// the site's to show anyone, not the contributor's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
}

/// A route the answer just given feeds: what a caller can call next with a value from it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Next {
    pub route: String,
    pub what: String,
    /// The input of that route the value goes to.
    pub input: String,
    /// The field of this answer that holds it.
    pub at: String,
    /// The part of the field's address that is the value, when the field is an address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Loc>,
}

impl Route {
    /// Whether this route's own `default` for `input` was shown by another route's answer to a call that sent no
    /// session: the site's to show anyone.
    pub fn shown_publicly(&self, input: &str, default: &str) -> bool {
        self.feeds.iter().any(|f| f.input == input && f.shown.as_deref() == Some(default))
    }
}

/// Reads `answer`, the answer `called` just gave a call asked with `asked`, for the values the site's other routes
/// take: keeps each edge found on the route it feeds, and returns every route this answer feeds.
pub fn follow(called: &Route, answer: &Value, asked: &[String]) -> Vec<Next> {
    let listed = listed(answer);
    if listed.is_empty() {
        return Vec::new();
    }
    let site = unbrowse_learn::site_of(&called.site);
    let others: Vec<Route> = store::load_routes().into_iter().filter(|r| r.id != called.id && r.socket.is_none() && unbrowse_learn::site_of(&r.site) == site).collect();
    if others.is_empty() {
        return Vec::new();
    }
    let base = url::Url::parse(&called.root).ok();
    let links: Vec<(&str, url::Url)> = listed.iter().filter_map(|(at, v)| Some((at.as_str(), link(base.as_ref(), v)?))).collect();
    let public = sends_no_session(called);
    let mut next = Vec::new();
    for other in others {
        let found: Vec<Feed> = other.inputs.iter().filter(|i| !i.secret && !i.file).filter_map(|i| feed_of(called, &other, i, &listed, &links, asked, public)).collect();
        let feeds = if found.iter().any(|f| keeps_more(&other.feeds, f)) {
            match store::update_route(&other.id, |now| found.iter().for_each(|f| keep(&mut now.feeds, f.clone()))) {
                Ok(Some(now)) => now.feeds,
                _ => continue,
            }
        } else {
            other.feeds.clone()
        };
        for f in feeds.into_iter().filter(|f| f.route == called.id && listed.iter().any(|(at, _)| *at == f.at)) {
            let n = Next { route: other.id.clone(), what: other.what.clone(), input: f.input, at: f.at, part: f.part };
            if !next.contains(&n) {
                next.push(n);
            }
        }
    }
    next
}

/// The edge from `called` to `input` of `other`, read from what the answer lists: a record holding one of the input's
/// known values whole, first, and failing that a record linking to `other`'s own address.
fn feed_of(called: &Route, other: &Route, input: &store::RouteInput, listed: &[(String, String)], links: &[(&str, url::Url)], asked: &[String], public: bool) -> Option<Feed> {
    let default = input.default.as_deref();
    let known: Vec<&str> = default.into_iter().chain(input.options.iter().map(|c| c.value.as_str())).filter(|v| v.chars().count() >= MIN_TRACEABLE && !asked.iter().any(|a| a == v)).collect();
    let whole = listed.iter().find(|(_, v)| known.contains(&v.as_str())).map(|(at, v)| (at.clone(), None, v.clone()));
    let found = whole.or_else(|| {
        let shape = Shape::of(other, &input.name)?;
        let mut taken = links.iter().filter_map(|(at, u)| Some((at.to_string(), Some(shape.slot.clone()), shape.takes(u)?)));
        let first = taken.next()?;
        // An answer that links to the default's own page says so of that value; any other record says the input's shape.
        Some(std::iter::once(first.clone()).chain(taken).find(|(_, _, v)| Some(v.as_str()) == default).unwrap_or(first))
    })?;
    let (at, part, value) = found;
    let shown = (public && Some(value.as_str()) == default).then(|| value.clone());
    Some(Feed { input: input.name.clone(), route: called.id.clone(), at, part, shown })
}

/// Whether keeping `f` would change `feeds`: a new edge, a field moved, or a default shown publicly for the first time.
fn keeps_more(feeds: &[Feed], f: &Feed) -> bool {
    let mut after = feeds.to_vec();
    keep(&mut after, f.clone());
    after != feeds
}

/// Keeps `f` among `feeds`, one edge per feeding route and input. A default once shown publicly stays shown.
fn keep(feeds: &mut Vec<Feed>, mut f: Feed) {
    match feeds.iter_mut().find(|e| e.route == f.route && e.input == f.input) {
        Some(e) => {
            if f.shown.is_none() && e.shown.is_some() {
                f.shown = e.shown.take();
            }
            *e = f;
        }
        None => feeds.push(f),
    }
}

/// Whether a call of `route` sends nothing of anyone's session: no cookie the walk didn't see the site hand out, no
/// value the node minted, no header seen once with no source, no secret, and no credential. What it answers is what the
/// site shows anyone. A write is never counted: what it answers is what that one call made.
pub fn sends_no_session(route: &Route) -> bool {
    !route.write
        && !route.judged.writes
        && route.socket.is_none()
        && !route.inputs.iter().any(|i| i.secret)
        && route.graph.steps.iter().flat_map(|s| &s.fields).all(|f| match (&f.class, &f.loc) {
            (Class::Derived { .. }, _) => true,
            (Class::Minted { .. }, _) => false,
            (_, Loc::Cookie(_)) => false,
            (Class::Unconfirmed { .. }, Loc::Header(_)) => false,
            (_, loc) => !crate::recipe::credential_field(loc),
        })
}

/// The address of a step that carries an input: its host, and its path pieces, each fixed or a value's place, and
/// where in it the input sits.
struct Shape {
    host: String,
    pieces: Vec<Option<String>>,
    slot: Loc,
}

impl Shape {
    /// The address of the step of `route` whose path or query carries `input`. None when no step's address does, or
    /// when its path has no fixed piece: an address made only of values fixes nothing to match.
    fn of(route: &Route, input: &str) -> Option<Shape> {
        route.graph.steps.iter().find_map(|s| {
            let slot = s.fields.iter().find_map(|f| match (&f.class, &f.loc) {
                (Class::Input { name, .. }, loc @ (Loc::Path(_) | Loc::Query(_))) if name == input => Some(loc.clone()),
                _ => None,
            })?;
            let u = url::Url::parse(&s.url).ok()?;
            let pieces: Vec<Option<String>> = segments(&u).into_iter().map(|p| (!(p.starts_with('{') && p.ends_with('}'))).then_some(p)).collect();
            pieces.iter().any(|p| p.as_deref().is_some_and(|p| !p.is_empty())).then(|| Shape { host: u.host_str().unwrap_or_default().to_lowercase(), pieces, slot })
        })
    }

    /// The value `u` puts in the input's place, when `u` is an address of this shape: the same host, as many path
    /// pieces, each fixed one the same and each value's place filled.
    fn takes(&self, u: &url::Url) -> Option<String> {
        if u.host_str()?.to_lowercase() != self.host {
            return None;
        }
        let got = segments(u);
        if got.len() != self.pieces.len() || got.iter().zip(&self.pieces).any(|(g, p)| g.is_empty() || p.as_ref().is_some_and(|p| p != g)) {
            return None;
        }
        let v = match &self.slot {
            Loc::Path(n) => got.get(*n)?.clone(),
            Loc::Query(k) => u.query_pairs().find(|(q, _)| q == k)?.1.into_owned(),
            _ => return None,
        };
        (!v.is_empty()).then_some(v)
    }
}

/// The pieces of `u`'s path, decoded, without the empty one a trailing slash leaves.
fn segments(u: &url::Url) -> Vec<String> {
    let mut s: Vec<String> = u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default();
    if s.last().is_some_and(String::is_empty) {
        s.pop();
    }
    s
}

/// `v` as an address, when it is one: whole, or a path on the answer's own site.
fn link(base: Option<&url::Url>, v: &str) -> Option<url::Url> {
    if v.len() > 2048 || v.contains(char::is_whitespace) {
        return None;
    }
    if v.starts_with("https://") || v.starts_with("http://") {
        return url::Url::parse(v).ok();
    }
    (v.starts_with('/') && !v.starts_with("//")).then(|| base?.join(v).ok()).flatten()
}

/// Every value the answer lists, in a list of records or of values, as text, with the path a caller names its field
/// by (`unbrowse_learn::fields::paths`). A value outside any list is one thing's, not a list of what to ask next.
pub fn listed(answer: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    walk(answer, "", false, 0, &mut out);
    out
}

fn walk(v: &Value, prefix: &str, in_list: bool, depth: usize, out: &mut Vec<(String, String)>) {
    if out.len() >= MOST_VALUES || depth > 12 {
        return;
    }
    let join = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
    match v {
        Value::Object(map) if unbrowse_learn::fields::keyed_records(map) => {
            let each = format!("{prefix}{{}}");
            map.values().take(MOST_RECORDS).for_each(|r| walk(r, &each, true, depth + 1, out));
        }
        Value::Object(map) => map.iter().for_each(|(k, x)| walk(x, &join(k), in_list, depth + 1, out)),
        Value::Array(items) if items.iter().any(|i| i.is_object() || i.is_array()) => {
            let each = format!("{prefix}[]");
            items.iter().take(MOST_RECORDS).for_each(|i| walk(i, &each, true, depth + 1, out));
        }
        Value::Array(items) => items.iter().take(MOST_RECORDS).for_each(|i| walk(i, prefix, true, depth + 1, out)),
        Value::String(s) if in_list => out.push((path(prefix), s.clone())),
        Value::Number(n) if in_list => out.push((path(prefix), n.to_string())),
        _ => {}
    }
}

fn path(prefix: &str) -> String {
    if prefix.is_empty() { ".".into() } else { prefix.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A route on `site` whose one step is `url`, with `fields` as its graph says them.
    fn route(id: &str, site: &str, url: &str, fields: Value, inputs: Value) -> Route {
        serde_json::from_value(json!({
            "id": id, "site": site, "what": format!("route {id}"), "method": "GET", "path": "/", "root": format!("https://{site}/"),
            "inputs": inputs, "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": fields, "needs_browser": false }] }
        }))
        .unwrap()
    }

    fn input(name: &str, default: &str) -> Value {
        json!({ "name": name, "secret": false, "default": default })
    }

    /// A page that reads one record by its slug, learned straight from that record's page.
    fn detail(site: &str) -> Route {
        route(
            "detail",
            site,
            &format!("https://{site}/listing/{{path[1]}}/"),
            json!([{ "loc": { "in": "path", "key": 0 }, "class": "constant", "value": "listing", "origin": null },
                   { "loc": { "in": "path", "key": 1 }, "class": "input", "name": "listing", "secret": false, "default": "spruce-cafe" }]),
            json!([input("listing", "spruce-cafe")]),
        )
    }

    fn list(site: &str) -> Route {
        route("list", site, &format!("https://{site}/api/listings?page=1"), json!([]), json!([]))
    }

    #[test]
    fn a_list_that_links_to_a_records_page_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-links");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "title": "Places", "links": [
            { "url": "https://pets.example/about/", "text": "About" },
            { "url": "/listing/maple-house/", "text": "Maple House" },
            { "url": "https://pets.example/listing/spruce-cafe/", "text": "Spruce" },
        ]});
        let next = follow(&list("pets.example"), &answer, &[]);
        assert_eq!(next, vec![Next { route: "detail".into(), what: "route detail".into(), input: "listing".into(), at: "links[].url".into(), part: Some(Loc::Path(1)) }]);
        let kept = store::load_route("detail").unwrap();
        assert_eq!(kept.feeds.len(), 1);
        assert!(kept.shown_publicly("listing", "spruce-cafe"), "the list showed the default's own page to a call with no session: {:?}", kept.feeds);
    }

    #[test]
    fn a_list_holding_a_records_value_whole_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-whole");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] });
        let next = follow(&list("pets.example"), &answer, &[]);
        assert_eq!(next.iter().map(|n| (n.at.as_str(), n.part.clone())).collect::<Vec<_>>(), [("results[].slug", None)]);
        assert!(store::load_route("detail").unwrap().shown_publicly("listing", "spruce-cafe"));
    }

    /// An answer that names what it was asked (a search's own words, in a tracking record) lists nothing to ask next.
    #[test]
    fn an_answer_saying_back_its_ask_feeds_nothing() {
        store::scratch_home("feeds-echo");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "events": [{ "query": "spruce-cafe" }] });
        assert!(follow(&list("pets.example"), &answer, &["spruce-cafe".into()]).is_empty());
        assert!(store::load_route("detail").unwrap().feeds.is_empty());
    }

    /// An address made only of values (`/{a}/{b}/{c}`) is the shape of nearly every link: it fixes nothing.
    #[test]
    fn an_address_of_values_alone_matches_no_link() {
        store::scratch_home("feeds-shapeless");
        let any = route(
            "any",
            "mag.example",
            "https://mag.example/{path[0]}/{path[1]}/{path[2]}",
            json!([{ "loc": { "in": "path", "key": 0 }, "class": "input", "name": "part0", "secret": false, "default": "dining" },
                   { "loc": { "in": "path", "key": 1 }, "class": "input", "name": "part1", "secret": false, "default": "guides" },
                   { "loc": { "in": "path", "key": 2 }, "class": "input", "name": "part2", "secret": false, "default": "best-bars-2026" }]),
            json!([input("part0", "dining"), input("part1", "guides"), input("part2", "best-bars-2026")]),
        );
        store::save_route(&any).unwrap();
        let answer = json!({ "links": [{ "url": "/style/fashion/autumn-coats" }, { "url": "/travel/asia/kyoto-inns" }] });
        assert!(follow(&list("mag.example"), &answer, &[]).is_empty());
    }

    /// A list behind the owner's session links to records only they can see: the edge is kept, the default stays theirs.
    #[test]
    fn a_list_read_with_a_session_never_makes_a_default_public() {
        store::scratch_home("feeds-session");
        store::save_route(&detail("pets.example")).unwrap();
        let mine = route("mine", "pets.example", "https://pets.example/api/my/saved",
            json!([{ "loc": { "in": "cookie", "key": "sid" }, "class": "minted", "name": "sid" }]), json!([]));
        let answer = json!({ "saved": [{ "slug": "spruce-cafe" }] });
        assert_eq!(follow(&mine, &answer, &[]).len(), 1);
        let kept = store::load_route("detail").unwrap();
        assert_eq!(kept.feeds.len(), 1);
        assert!(!kept.shown_publicly("listing", "spruce-cafe"));
    }

    #[test]
    fn another_sites_list_feeds_nothing() {
        store::scratch_home("feeds-other-site");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "spruce-cafe" }] });
        assert!(follow(&list("cafes.example"), &answer, &[]).is_empty());
    }

    #[test]
    fn listed_values_are_read_by_the_paths_fields_names() {
        let v = json!({ "count": 2, "data": { "results": [{ "listingCard": { "id": 1467119423, "title": "Kit" } }] }, "tags": ["a", "b"] });
        let got = listed(&v);
        assert!(got.contains(&("data.results[].listingCard.id".into(), "1467119423".into())), "{got:?}");
        assert!(got.contains(&("tags".into(), "b".into())));
        assert!(!got.iter().any(|(p, _)| p == "count"), "a value outside a list is no list: {got:?}");
    }
}
