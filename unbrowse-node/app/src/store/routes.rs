//! The routes this node keeps (`routes/<id>.json`): what each is, how it is read, written, retired and deleted, the
//! hosts the owner excluded, and the routes it holds for others (`held.json`).

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use unbrowse_learn::{Class, Graph};

use crate::sync::Locked;

use super::*;

/// The first host a route reaches that the owner excluded in Settings: its site, the page it starts from, any step's
/// host and its socket's. A route never runs, heals or is kept on a host the node never learns from, whichever host
/// the walk began on.
pub fn excluded_host(route: &Route, excluded: &[String]) -> Option<String> {
    let host_of = |url: &str| {
        let mut parts = url.splitn(4, '/');
        let (scheme, _, authority) = (parts.next().unwrap_or_default(), parts.next(), parts.next().unwrap_or_default());
        url::Url::parse(&format!("{scheme}//{authority}/")).ok().and_then(|u| u.host_str().map(String::from))
    };
    std::iter::once(Some(route.site.clone()))
        .chain(std::iter::once(host_of(&route.root)))
        .chain(route.graph.steps.iter().map(|s| host_of(&s.url)))
        .chain(route.socket.iter().map(|s| host_of(&s.url)))
        .flatten()
        .find(|h| excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(h, e)))
}

/// A value the caller supplies when the route runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RouteInput {
    pub name: String,
    pub secret: bool,
    pub default: Option<String>,
    /// A file the route uploads: the caller passes its path, inside the node's file root (`AGENT_BROWSER_FILE_ROOT`,
    /// or `~/.agent-browser/files`), and the call reads the file from there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
}

impl RouteInput {
    /// What kind of value the input takes, as route listings say it: `file` (a path) or `text`.
    pub fn kind(&self) -> &'static str {
        if self.file { "file" } else { "text" }
    }
}

/// How the route has done when called through this node.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RouteStats {
    pub calls: u64,
    pub passed: u64,
    pub last_ms: Option<u64>,
    pub last_at: Option<u64>,
    pub last_error: Option<String>,
    /// The days (UTC, counted from the epoch) the route passed on: how many there were, and the last. Two calls that
    /// pass on one day count one day, so a burst of calls is told apart from a route agents come back to.
    #[serde(default)]
    pub pass_days: u32,
    #[serde(default)]
    pub last_pass_day: u64,
}

impl RouteStats {
    /// Counts a call that passed at `at` (seconds).
    pub fn passed_at(&mut self, at: u64) {
        self.passed += 1;
        let day = at / 86_400;
        if self.pass_days == 0 || day != self.last_pass_day {
            self.pass_days += 1;
            self.last_pass_day = day;
        }
    }
}

/// What became of the route on the chain, once it is listed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Listing {
    /// The entry id on the Settlement contract (hex).
    pub entry_id: String,
    pub tx: String,
    pub listed_at: u64,
    pub live: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Route {
    pub id: String,
    pub site: String,
    /// What the route does, in the owner's words.
    pub what: String,
    pub method: String,
    /// The target's URL with every non-constant value as `{name}`.
    pub path: String,
    /// The page the flow starts from, walked again when the site drifts.
    pub root: String,
    pub inputs: Vec<RouteInput>,
    pub steps: usize,
    /// Some step needs the browser (a value only page code computes).
    pub browser_assisted: bool,
    /// Changes state on the site, so it is labelled a write. See [`changes_state`].
    pub write: bool,
    /// Learned from one sighting; a value is unconfirmed until a second.
    pub provisional: bool,
    pub learned_at: u64,
    #[serde(default)]
    pub stats: RouteStats,
    #[serde(default)]
    pub listing: Option<Listing>,
    /// Learned from the owner's own browsing through the node: it runs here with their session. Listed after sign-in
    /// like any other route, as its recipe with placeholders: the owner's session never leaves the node (spec §72.1).
    #[serde(default)]
    pub yours: bool,
    /// Learned while the owner hadn't signed in (R1.35): it stays on this node and is never listed (R2.8). `None` for a
    /// record from before this mark, read by when it was learned against the sign-in (`Route::local`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<bool>,
    /// For a route whose target is a frame sent over a socket rather than a request: how to open the socket and
    /// what to send. Its `graph` is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<SocketRoute>,
    /// For a route made from another contributor's listed body (`recipe::into_route`): where it came from. Such a route
    /// runs under this node's own session and is never this node's to list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<Fetched>,
    /// The owner's say on sharing this one route: `None` follows the `share_routes` setting, `Some(false)` keeps it
    /// off the network (delisting it sets this), `Some(true)` shares it even after an earlier delist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<bool>,
    /// The fields a call hands back by default (`unbrowse_learn::fields::defaults`): the goal's own fields and each
    /// record's name, read from the first answer big enough to trim. A caller adds any other by its path, or asks
    /// for `*`, the whole answer. Empty until then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// What agents said of the route after reading its answers (`unbrowse_judge`): the pages it doesn't do, and
    /// whether its name and its default fields are an agent's. The agent driving a page can tell an empty list, a
    /// suggestion box or the wrong tab from the answer it asked for; the node keeps what it says rather than guess it
    /// from the words.
    #[serde(default, skip_serializing_if = "Judged::is_empty")]
    pub judged: Judged,
    pub graph: Graph,
}

/// What agents judged of a route (`unbrowse_judge`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    /// The pages an agent said the route's answer doesn't do: `unbrowse_do` for one of them passes the route over and
    /// learns the page afresh, or opens it for the agent's hands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wrong: Vec<WrongPage>,
    /// `what` is an agent's words for what the route's answer is, so a learn of the same call keeps it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    /// `fields` are the paths an agent said are the answer: they stay the defaults, never chosen again by the node.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fields: bool,
    /// An agent saw that calling the route changes something on the site, whatever its method says (a GET that
    /// unsubscribes or adds to a cart): the route is a write from then on, held to the write rules and never called for
    /// a goal that only reads (R1.25).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes: bool,
}

impl Judged {
    pub fn is_empty(&self) -> bool {
        *self == Judged::default()
    }

    /// The verdict that the route doesn't do `url`'s page, if an agent gave one.
    pub fn wrong_for(&self, url: &str) -> Option<&WrongPage> {
        let page = page_key(url)?;
        self.wrong.iter().find(|w| w.page == page)
    }
}

/// A page an agent said the route doesn't do, and why, in its words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WrongPage {
    /// The page as `page_key` writes it.
    pub page: String,
    pub why: String,
    /// The agent that said so, and when.
    pub by: String,
    pub at: u64,
}

/// A page as a verdict names it: its scheme, host, path without a trailing slash, and query values in order, with no
/// fragment and no empty values. `/search/x/` and `/search/x` are one page; `?tab=marketplace` makes another.
pub fn page_key(url: &str) -> Option<String> {
    let u = url::Url::parse(url.trim()).ok()?;
    let mut query: Vec<(String, String)> = u.query_pairs().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    query.sort();
    let path = percent_encoding::percent_decode_str(u.path().trim_end_matches('/')).decode_utf8_lossy().into_owned();
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    let mut key = format!("{}://{}{port}{}", u.scheme(), u.host_str()?.to_lowercase(), path);
    if !query.is_empty() {
        key.push('?');
        key.push_str(&query.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"));
    }
    Some(key)
}

/// The listing a fetched route's body came from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fetched {
    /// The entry on the Settlement contract (hex), and the route it lists.
    pub entry_id: String,
    pub route_id: String,
    /// The contributor's identity: its ERC-8004 `agentId`, or its wallet on a devnet with no registry.
    pub agent_id: String,
    pub content_id: String,
    /// What the contributor says the route does: their words, kept as data (R2.25).
    pub listed_as: String,
    pub fetched_at: u64,
}

/// A frame sent over a page's socket, as a route: the socket's address and the headers the page chose to open it
/// with (the browser's own, such as its key, are made fresh), the frames the protocol opens with, and the frame
/// itself with the caller's values in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SocketRoute {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Frames the page sent as the socket opened, before anything of its own.
    pub opening: Vec<String>,
    /// The server spoke first (a greeting the page waited for before sending).
    pub server_first: bool,
    pub frame: Vec<Piece>,
}

/// A piece of a frame: text as it was sent, or one of the caller's values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Piece {
    Text { text: String },
    Input { name: String },
}

impl Route {
    /// Whether this route stays on the node for good, learned before the owner signed in at `since` (or with no
    /// sign-in yet): its own mark, or for a record from before the mark, when it was learned (R2.8).
    pub fn local_since(&self, since: Option<u64>) -> bool {
        self.local.unwrap_or_else(|| since.is_none_or(|t| self.learned_at < t))
    }

    pub fn from_graph(id: String, what: String, root: String, graph: Graph) -> Option<Self> {
        let target = graph.steps.last()?;
        let url: url::Url = target.url.replace('{', "%7B").replace('}', "%7D").parse().ok()?;
        let site = url.host_str()?.to_string();
        let path = target.url.splitn(4, '/').nth(3).map(|p| format!("/{p}")).unwrap_or_else(|| "/".into());
        let mut inputs: Vec<RouteInput> = Vec::new();
        for step in &graph.steps {
            for f in &step.fields {
                if let Class::Input { name, secret, default } = &f.class {
                    if !inputs.iter().any(|i| &i.name == name) {
                        // A secret's value is never kept, unless it is a login's or a card's name in the vault: then
                        // it is how every later call signs in again, or pays (asking the owner each time).
                        let kept = default.clone().filter(|d| !*secret || crate::vault::is_ref(d));
                        inputs.push(RouteInput { name: name.clone(), secret: *secret, default: kept, file: false });
                    }
                }
            }
            // A file the route uploads is an input too, taken by path; the walk's own file is never its default.
            let files = step.fields.iter().filter_map(|f| match &f.class {
                Class::File { name, .. } => Some(name.clone()),
                _ => None,
            });
            let upload = match &step.body {
                Some(unbrowse_learn::Body::Upload { input, .. }) => Some(input.clone()),
                _ => None,
            };
            for name in upload.into_iter().chain(files) {
                if !inputs.iter().any(|i| i.name == name) {
                    inputs.push(RouteInput { name, secret: false, default: None, file: true });
                }
            }
        }
        Some(Self {
            id,
            site,
            what,
            method: target.method.clone(),
            path,
            root,
            inputs,
            steps: graph.steps.len(),
            browser_assisted: graph.steps.iter().any(|s| s.needs_browser),
            write: changes_state(target),
            provisional: graph.provisional,
            learned_at: now(),
            stats: RouteStats::default(),
            listing: None,
            yours: false,
            local: None,
            socket: None,
            fetched: None,
            share: None,
            fields: Vec::new(),
            judged: Judged::default(),
            graph,
        })
    }
}

pub fn routes_dir() -> PathBuf {
    home().join("routes")
}

pub fn load_routes() -> Vec<Route> {
    let Ok(dir) = fs::read_dir(routes_dir()) else { return Vec::new() };
    let mut out: Vec<Route> = dir
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| read_json_opt(&e.path(), &unbrowse_files::ROUTE))
        .map(relabel)
        .collect();
    out.sort_by_key(|r: &Route| std::cmp::Reverse(r.learned_at));
    out
}

pub fn load_route(id: &str) -> Option<Route> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    read_json_opt(&routes_dir().join(format!("{id}.json")), &unbrowse_files::ROUTE).map(relabel)
}

/// Whether a step changes state on the site: the ledger's own rule, so a route is labelled a write exactly when a
/// call of it would be held to the write rules. One rule, in [`unbrowse_learn::ledger::writes`].
pub fn changes_state(step: &unbrowse_learn::Step) -> bool {
    unbrowse_learn::ledger::writes(step)
}

/// Whether a call of `r` changes state on the site: its target does. A route made from another contributor's body is
/// someone else's code, and every step of it runs on this node's session, so it writes when any step does: a body
/// can't hide an account-changing request in front of a read target and run it for a goal that only reads.
pub fn route_writes(r: &Route) -> bool {
    match r.fetched {
        Some(_) => r.graph.steps.iter().any(changes_state),
        None => r.graph.steps.last().is_some_and(changes_state),
    }
}

/// Routes saved before a labelling rule changed carry the old label; read them with the current one.
fn relabel(mut r: Route) -> Route {
    if !r.graph.steps.is_empty() {
        r.write = route_writes(&r);
    }
    // What an agent saw change the site is a write, whatever the rule reads of its request (R1.25).
    r.write |= r.judged.writes;
    r
}

/// Held while a route record is read and written back, so a change made from one record never undoes another made
/// meanwhile (a call's stats against the owner's delete, list or delist, or a learn).
static ROUTES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn routes_held() -> std::sync::MutexGuard<'static, ()> {
    ROUTES.locked()
}

fn write_route(route: &Route) -> Result<(), String> {
    write_json(&routes_dir().join(format!("{}.json", route.id)), &unbrowse_files::ROUTE, route)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn save_route(route: &Route) -> Result<(), String> {
    let _held = routes_held();
    write_route(route)
}

/// Changes route `id` as it is on disk now, not as some earlier copy had it. A route deleted meanwhile stays
/// deleted: `None`.
pub fn update_route(id: &str, change: impl FnOnce(&mut Route)) -> Result<Option<Route>, String> {
    let _held = routes_held();
    let Some(mut route) = load_route(id) else { return Ok(None) };
    change(&mut route);
    write_route(&route)?;
    Ok(Some(route))
}

/// Keeps a route just learned, and returns the record that now stands under its id, and whether it is the one just
/// learned. A route is named by its call, so learning the same call again can find a record already there. A
/// record with a place on the chain, or the owner's own (learned from browsing in their profile) when this learn
/// isn't, is never replaced by it: the old record stands. Anything else is learned afresh and keeps its history (its
/// stats, and whose it is).
pub fn keep_learned(mut route: Route) -> Result<(Route, bool), String> {
    let _held = routes_held();
    // Learned while the node was off the network, it stays on the node for good (R2.8); learned again after, it still does.
    let since = crate::link::on_network_now();
    route.local = Some(route.local.unwrap_or(false) || since.is_none());
    if let Some(old) = load_route(&route.id) {
        if old.listing.is_some() || (old.yours && !route.yours) {
            return Ok((old, false));
        }
        route.local = Some(route.local == Some(true) || old.local_since(since));
        route.stats = old.stats;
        route.yours |= old.yours;
        route.share = route.share.or(old.share);
        // What agents judged of the call stands through a learn of it: the pages it doesn't do, and an agent's name
        // and fields over the learn's goal and the node's own choice.
        if old.judged.named {
            route.what = old.what;
        }
        if old.judged.fields {
            route.fields = old.fields;
        }
        route.judged = old.judged;
        route.write |= route.judged.writes;
    }
    write_route(&route)?;
    Ok((route, true))
}

/// Deletes route `id` because a newer one does what it did, unless, as it is on disk now, it has a place on the
/// chain or is the owner's own: a learn never removes those. Whether it was deleted.
pub fn retire_route(id: &str) -> Result<bool, String> {
    let _held = routes_held();
    match load_route(id) {
        Some(r) if r.listing.is_none() && !r.yours => fs::remove_file(routes_dir().join(format!("{id}.json"))).map(|_| true).map_err(|e| e.to_string()),
        _ => Ok(false),
    }
}

pub fn delete_route(id: &str) -> Result<(), String> {
    let _held = routes_held();
    if load_route(id).is_none() {
        return Err(format!("no route {id}"));
    }
    fs::remove_file(routes_dir().join(format!("{id}.json"))).map_err(|e| e.to_string())
}

/// The bytes route `id`'s record takes on disk, or 0 when it has none.
pub fn route_bytes(id: &str) -> u64 {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return 0;
    }
    fs::metadata(routes_dir().join(format!("{id}.json"))).map(|m| m.len()).unwrap_or(0)
}

/// The most bytes the node's store of route bodies holds, from the `storage_gb` setting in decimal gigabytes, the
/// unit the window shows it in. A setting of 0 or below holds nothing but what is pinned.
pub fn body_bound(storage_gb: f64) -> u64 {
    if storage_gb.is_finite() && storage_gb > 0.0 {
        (storage_gb * 1e9) as u64
    } else {
        0
    }
}

/// One body in the node's store, as it is accounted for: its bytes on disk (the body's file and the route records
/// made from it), when it was last used (seconds), and whether it is pinned, which keeps it whatever the bound.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    pub content_id: String,
    pub bytes: u64,
    pub used_at: u64,
    pub pinned: bool,
}

/// The bodies to let go so the store fits within `bound`: unpinned ones only, least recently used first (two used at
/// the same moment in content id order, so the choice is the same every time), until what is left fits. Pinned bodies
/// are never chosen, even when they alone are over the bound: what is pinned is what the node can't do without.
pub fn over_bound(stored: &[Stored], bound: u64) -> Vec<String> {
    let mut total: u64 = stored.iter().map(|s| s.bytes).sum();
    let mut unpinned: Vec<&Stored> = stored.iter().filter(|s| !s.pinned).collect();
    unpinned.sort_by(|a, b| a.used_at.cmp(&b.used_at).then_with(|| a.content_id.cmp(&b.content_id)));
    let mut out = Vec::new();
    for s in unpinned {
        if total <= bound {
            break;
        }
        total = total.saturating_sub(s.bytes);
        out.push(s.content_id.clone());
    }
    out
}

/// A route this node holds for another contributor (§6 serving role, R4.3): the node stores its listing and serves
/// it, so a seeker that routes through this node names it as the server and it earns the serving share. The listing
/// is light metadata; the `storage_gb` setting bounds how many are kept.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct HeldRoute {
    pub entry_id: String,
    pub site: String,
    pub contributor: String,
    pub description: String,
    pub fee: f64,
    pub held_at: u64,
}

/// The hosts the node's browser has walked (one profile folder each). A holder serves routes for the sites it engages,
/// and these are part of what it engages.
pub fn walked_hosts() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(home().join("profiles")) else { return Vec::new() };
    dir.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|h| h.contains('.')).collect()
}

pub fn load_held() -> Vec<HeldRoute> {
    read_json(&home().join("held.json"), &unbrowse_files::HELD)
}

pub fn save_held(held: &[HeldRoute]) -> Result<(), String> {
    write_json(&home().join("held.json"), &unbrowse_files::HELD, held)
}

#[cfg(test)]
mod label_tests {
    use super::changes_state;
    use unbrowse_learn::Step;

    fn step(method: &str, url: &str, body: Option<serde_json::Value>) -> Step {
        serde_json::from_value(serde_json::json!({
            "exchange": 0, "method": method, "status": 200, "url": url, "fields": [], "needs_browser": false,
            "body": body.map(|b| serde_json::json!({ "kind": "json", "template": b, "types": {} })),
        }))
        .expect("step")
    }

    #[test]
    fn asking_posts_are_reads() {
        assert!(!changes_state(&step("GET", "https://crates.io/api/v1/crates?q={q}", None)));
        assert!(!changes_state(&step("POST", "https://x-dsn.algolia.net/1/indexes/Item_dev/query?x-algolia-agent={a}", None)));
        assert!(!changes_state(&step("POST", "https://api.example.com/v2/search", None)));
        assert!(!changes_state(&step("POST", "https://example.com/graphql", Some(serde_json::json!({ "query": "query Q { a }" })))));
        assert!(changes_state(&step("POST", "https://example.com/graphql", Some(serde_json::json!({ "query": "mutation M { a }" })))));
        assert!(changes_state(&step("POST", "https://example.com/api/cart/items", None)));
        assert!(changes_state(&step("DELETE", "https://example.com/api/search", None)));
    }
}

#[cfg(test)]
mod secret_tests {
    use super::Route;
    use unbrowse_learn::{Class, Field, Graph, Loc, Step};

    /// A route keeps no secret's value, but a vault login's name it keeps: that is how a later call signs in again.
    #[test]
    fn a_route_keeps_a_logins_name_and_no_secret() {
        let mut step: Step = serde_json::from_value(serde_json::json!({
            "exchange": 0, "method": "POST", "status": 200, "url": "https://example.com/session", "fields": [], "needs_browser": false,
        }))
        .unwrap();
        let input = |name: &str, secret: bool, value: &str| Field {
            loc: Loc::Header(name.into()),
            class: Class::Input { name: name.into(), secret, default: Some(value.into()) },
        };
        step.fields = vec![input("user", false, "me"), input("password", true, "vault:example.com:me"), input("code", true, "secret:2")];
        let route = Route::from_graph("r".into(), "sign in".into(), "https://example.com/".into(), Graph { steps: vec![step], provisional: false }).unwrap();
        let default = |n: &str| route.inputs.iter().find(|i| i.name == n).unwrap().default.clone();
        assert_eq!(default("user").as_deref(), Some("me"));
        assert_eq!(default("password").as_deref(), Some("vault:example.com:me"));
        assert_eq!(default("code"), None);
    }
}

#[cfg(test)]
mod route_record_tests {
    use super::*;

    fn route(id: &str) -> Route {
        serde_json::from_value(serde_json::json!({
            "id": id, "site": "shop.example", "what": "list items", "method": "GET", "path": "/api/items",
            "root": "https://shop.example/", "inputs": [], "steps": 1, "browser_assisted": false, "write": false,
            "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
        }))
        .unwrap()
    }

    fn listed(mut r: Route) -> Route {
        r.listing = Some(Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live: true });
        r
    }

    #[test]
    fn a_route_learned_again_never_replaces_a_listed_or_the_owners_own_record() {
        scratch_home("keep-learned");
        let mut old = listed(route("a1"));
        old.stats.calls = 9;
        save_route(&old).unwrap();
        let mut again = route("a1");
        again.what = "something else".into();
        let (stands, kept) = keep_learned(again).unwrap();
        assert!(!kept);
        assert_eq!(stands.what, "list items");
        let on_disk = load_route("a1").unwrap();
        assert!(on_disk.listing.is_some() && on_disk.stats.calls == 9);

        let mut mine = route("b1");
        mine.yours = true;
        save_route(&mine).unwrap();
        let (stands, kept) = keep_learned(route("b1")).unwrap();
        assert!(!kept && stands.yours);
        // The owner's own browsing learns it afresh, and it stays theirs.
        let mut theirs = route("b1");
        theirs.yours = true;
        theirs.what = "list new items".into();
        assert!(keep_learned(theirs).unwrap().1);
        assert_eq!(load_route("b1").unwrap().what, "list new items");

        // Anything else is learned afresh, keeping its stats.
        let mut plain = route("c1");
        plain.stats.calls = 4;
        save_route(&plain).unwrap();
        let mut fresh = route("c1");
        fresh.what = "list all items".into();
        let (now, kept) = keep_learned(fresh).unwrap();
        assert!(kept && now.what == "list all items" && now.stats.calls == 4);
    }

    #[test]
    fn a_route_retired_by_a_learn_is_never_listed_or_the_owners_own() {
        scratch_home("retire");
        save_route(&listed(route("l1"))).unwrap();
        let mut mine = route("m1");
        mine.yours = true;
        save_route(&mine).unwrap();
        save_route(&route("p1")).unwrap();
        assert!(!retire_route("l1").unwrap() && load_route("l1").is_some());
        assert!(!retire_route("m1").unwrap() && load_route("m1").is_some());
        assert!(retire_route("p1").unwrap() && load_route("p1").is_none());
    }

    /// A change made from a copy read before is made on the record as it is now: a route deleted meanwhile stays
    /// deleted, and a listing ended meanwhile stays ended.
    #[test]
    fn a_change_never_brings_back_what_the_owner_changed_meanwhile() {
        scratch_home("update");
        save_route(&listed(route("d1"))).unwrap();
        let before = load_route("d1").unwrap();
        delete_route("d1").unwrap();
        assert!(update_route(&before.id, |r| r.stats.calls += 1).unwrap().is_none());
        assert!(load_route("d1").is_none());

        save_route(&listed(route("d2"))).unwrap();
        update_route("d2", |r| r.listing.as_mut().unwrap().live = false).unwrap();
        update_route("d2", |r| r.stats.calls += 1).unwrap();
        let now = load_route("d2").unwrap();
        assert!(!now.listing.unwrap().live);
        assert_eq!(now.stats.calls, 1);
    }

    #[test]
    fn two_writers_of_one_record_never_leave_it_torn() {
        let home = scratch_home("torn");
        save_route(&route("t1")).unwrap();
        let writers: Vec<_> = (0..2)
            .map(|w| {
                let home = home.clone();
                std::thread::spawn(move || {
                    use_home(&home);
                    for i in 0..200 {
                        let mut r = route("t1");
                        r.stats.last_error = Some("x".repeat(if w == 0 { 10 } else { 4000 } + i));
                        write_json(&routes_dir().join("t1.json"), &unbrowse_files::ROUTE, &r).unwrap();
                    }
                })
            })
            .collect();
        for _ in 0..200 {
            assert!(read_json_opt::<Route>(&routes_dir().join("t1.json"), &unbrowse_files::ROUTE).is_some());
        }
        for w in writers {
            w.join().unwrap();
        }
        assert!(load_route("t1").is_some());
    }

    #[test]
    fn a_file_that_doesnt_read_is_never_read_as_empty() {
        let home = scratch_home("strict");
        let path = home.join("agents.json");
        assert_eq!(read_json_strict::<Vec<u32>>(&path, &unbrowse_files::AGENTS).unwrap(), Vec::<u32>::new(), "missing is empty");
        fs::write(&path, "{").unwrap();
        assert!(read_json_strict::<Vec<u32>>(&path, &unbrowse_files::AGENTS).is_err());
    }
}

#[cfg(test)]
mod file_input_tests {
    use super::Route;
    use unbrowse_learn::Graph;

    /// A route that uploads lists its file as an input of kind `file`, with no default: the walk's own file is never
    /// sent again on its own.
    #[test]
    fn an_upload_lists_its_file_as_a_file_input() {
        let graph: Graph = serde_json::from_value(serde_json::json!({
            "steps": [
                { "exchange": 0, "method": "POST", "status": 200, "url": "https://upload.video.example/upload/studio", "needs_browser": false,
                  "fields": [{ "loc": { "in": "header", "key": "x-goog-upload-header-content-length" }, "class": "file", "name": "file", "of": "size" }] },
                { "exchange": 1, "method": "POST", "status": 200, "url": "https://upload.video.example/", "needs_browser": false, "fields": [],
                  "body": { "kind": "upload", "input": "file", "protocol": { "kind": "google_resumable", "chunk": 104857600 } } },
                { "exchange": 2, "method": "POST", "status": 200, "url": "https://studio.video.example/api/create", "needs_browser": false,
                  "fields": [{ "loc": { "in": "json", "key": "/title" }, "class": "input", "name": "title", "secret": false, "default": "x" }],
                  "body": { "kind": "json", "template": { "title": null }, "types": { "/title": "string" } } }
            ],
            "provisional": false
        }))
        .unwrap();
        let route = Route::from_graph("r".into(), "post a video".into(), "https://studio.video.example/".into(), graph).unwrap();
        let file = route.inputs.iter().find(|i| i.name == "file").expect("the file is an input");
        assert!(file.file && file.default.is_none() && !file.secret);
        assert_eq!(file.kind(), "file");
        assert_eq!(route.inputs.iter().filter(|i| i.name == "file").count(), 1, "listed once though two steps use it");
        assert_eq!(route.inputs.iter().find(|i| i.name == "title").unwrap().kind(), "text");
        let saved = |name: &str| serde_json::to_value(route.inputs.iter().find(|i| i.name == name).unwrap()).unwrap();
        assert_eq!(saved("file")["file"], true);
        assert!(saved("title").get("file").is_none(), "a text input is saved as before");
    }
}
