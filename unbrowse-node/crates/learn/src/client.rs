//! The calling harness: a learned route plus the machinery to call it, with the
//! browser only where a site insists.
//!
//! Everything per-site is data — the [`Graph`] and the session store. The
//! mechanisms are general:
//!
//! - every step is plain HTTP first;
//! - a step the site walls (403) is re-run in the node's browser, whose answer
//!   is then cached for the rest of the run, and whose cookies refresh the
//!   session store;
//! - browser-minted values (`Class::Minted`, cookies and session header tokens)
//!   come from the store, so a minted session carries across calls.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::Value;

use crate::graph::Graph;
use crate::ledger::{route_writes, Ledger, Retry};
use crate::mint::BrowserMint;
use crate::replay::{replay_ledgered, Fetch, HttpFetch, ReplayError, Request};
use crate::trace::Exchange;
use crate::slots::Loc;

/// A learned route plus the machinery to call it.
pub struct RouteClient {
    graph: Graph,
    /// Where minted session values persist, one file per site: `<dir>/<host>.json`.
    store: Option<PathBuf>,
    /// The node's browser, used for steps a site walls. None: plain only.
    browser: Option<BrowserMint>,
    /// Loaded minted values, by name (cookie or header).
    jar: HashMap<String, String>,
    /// Chrome-shaped transport for the plain side of every call.
    chrome: bool,
    /// The page where the flow starts. When a call fails because the site has
    /// drifted, the browser walks this root again, the chain is recomputed
    /// from the fresh sighting, and the call is retried: a route works across
    /// time by tracing back to the root, not by going stale.
    root: Option<String>,
    /// The target's method and a distinctive path fragment, so the recomputed
    /// chain can find it in the fresh trace.
    target: Option<(String, String)>,
    /// Secrets the agent typed during browsing: every form of each value is masked
    /// before anything is logged or returned to a model's context.
    secrets: crate::auth::Secrets,
    /// Whether the route writes: a read may be healed and retried, a write only when it sent nothing.
    writes: bool,
}

impl RouteClient {
    pub fn new(graph: Graph) -> Self {
        let writes = route_writes(&graph);
        Self { graph, store: None, browser: None, jar: HashMap::new(), chrome: false, root: None, target: None, secrets: crate::auth::Secrets::new(), writes }
    }

    /// Teaches the client where the flow starts: on a failed call, the browser
    /// walks `root` once more, the graph is rebuilt from that sighting (root to
    /// `target_path`), and the call is retried with the recomputed chain.
    pub fn with_root(mut self, root: &str, target_method: &str, target_path: &str) -> Self {
        self.root = Some(root.to_string());
        self.target = Some((target_method.to_string(), target_path.to_string()));
        self
    }

    /// Registers a secret the agent typed (a password, a one-time code) so every
    /// encoded form of it is masked before the value reaches a log or a model.
    pub fn register_secret(&mut self, value: &str) {
        self.secrets.register(value);
    }

    /// Masks all registered secrets in `text`.
    fn mask(&self, text: &str) -> String {
        self.secrets.mask(text)
    }

    /// Persists minted session values under `dir`, one JSON file per host, loaded
    /// before each call and saved after it: a minted session carries across calls.
    /// Chrome-shaped transport: the wire speaks as a browser does while the
    /// client stays itself. For walls that judge the transport before any
    /// challenge runs.
    pub fn with_chrome_transport(mut self) -> Self {
        self.chrome = true;
        self
    }

    pub fn with_session_store(mut self, dir: impl Into<PathBuf>) -> Self {
        self.store = Some(dir.into());
        self.load_jar();
        self
    }

    /// Uses the node's browser (the fork's `agent-browser` CLI) for steps the
    /// site walls. Without it, a walled step fails the call honestly.
    pub fn with_browser(mut self, browser: &str) -> Self {
        let host = self.graph.steps.last().map(|s| s.url.split('/').nth(2).unwrap_or("site").to_string());
        self.browser = host.map(|host| BrowserMint {
            frames: None,
            browser: browser.to_string(),
            cdp_endpoint: None,
            user_agent: Some("unbrowse-node/0.1.0".to_string()),
            session: "route-client".into(),
            capture_dir: std::env::temp_dir().join("route-client-capture"),
            profile: dirs::home_dir().map(|h| h.join(".unbrowse/profiles").join(&host).to_string_lossy().into_owned()),
            _host: host,
        });
        self
    }

    /// Walks in a browser already running, at its DevTools address, rather than launching one: the site's profile
    /// can only be open in one browser at a time.
    pub fn with_cdp(mut self, endpoint: Option<String>) -> Self {
        if let Some(b) = self.browser.as_mut() {
            b.cdp_endpoint = endpoint;
        }
        self
    }

    /// Sends pictures of a heal's walk to `sink`, for whoever watches it.
    pub fn with_frames(mut self, sink: agent_browser_core::screencast::FrameSink) -> Self {
        if let Some(b) = self.browser.as_mut() {
            b.frames = Some(sink);
        }
        self
    }

    /// Persists the learned graph beside the session store, so a later call
    /// doesn't re-parse the captures it was learned from: a healed route is
    /// paid for once, not per process.
    fn save_graph(&self) {
        let Some(dir) = &self.store else { return };
        let Some(host) = self.host() else { return };
        let path = dir.join(format!("{host}.graph.json"));
        if let Ok(json) = serde_json::to_string(&self.graph) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Loads a previously saved graph for a host, if one exists.
    pub fn load_graph(dir: &std::path::Path, host: &str) -> Option<Graph> {
        let path = dir.join(format!("{host}.graph.json"));
        let json = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&json).ok()
    }

    fn load_jar(&mut self) {
        if let (Some(dir), Some(host)) = (&self.store, self.host()) {
            let path = dir.join(format!("{host}.json"));
            if let Some(jar) = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()) {
                self.jar = jar;
            }
        }
    }

    fn save_jar(&self) {
        if let (Some(dir), Some(host)) = (&self.store, self.host()) {
            let _ = std::fs::create_dir_all(dir);
            if let Ok(json) = serde_json::to_string_pretty(&self.jar) {
                let _ = std::fs::write(dir.join(format!("{host}.json")), json);
            }
        }
    }

    fn host(&self) -> Option<String> {
        self.graph.steps.last().map(|s| s.url.split('/').nth(2).unwrap_or("site").to_string())
    }

    /// Calls the route with `inputs` and returns the target's parsed JSON body.
    pub fn call(&mut self, inputs: &HashMap<String, String>) -> Result<Value, ReplayError> {
        self.call_with_ledger(inputs).0
    }

    /// Calls the route, and says what the call did to the site whether or not it answered: a write that may have
    /// reached the site is never sent twice, and the ledger is how the caller learns it must check before retrying.
    pub fn call_with_ledger(&mut self, inputs: &HashMap<String, String>) -> (Result<Value, ReplayError>, Ledger) {
        self.writes = route_writes(&self.graph);
        // Target-first: the chain's job is to mint the session, and a warm jar
        // may already carry it. The target exchange runs alone; its fields that
        // derive from earlier steps fail fast (SourceMissing) and the full
        // chain runs instead — so the fast path only wins when it can, and a
        // route's side effects (a login POST that refreshes the session) are
        // only skipped when the minted values already answer.
        if self.graph.steps.len() > 1 {
            let mut target_only = self.graph.clone();
            let target = target_only.steps.pop().expect("steps.len() > 1");
            target_only.steps = vec![target];
            let (answer, ledger) = self.run_with(&target_only, inputs);
            if let Ok(v) = answer {
                return (Ok(v), ledger);
            }
            // The target alone may have been the route's commit. Running the full chain would send it a second
            // time, so a target-first attempt that may have written ends the call here.
            if ledger.retry(self.writes) != Retry::AsIs {
                eprintln!("   [call] the target-first attempt may have committed; the chain is not run again");
                return (answer, ledger);
            }
        }
        let (first, first_ledger) = self.run(inputs);
        if first.is_ok() {
            return (first, first_ledger);
        }
        if let Err(e) = &first {
            eprintln!("   [call] failed before any heal: {}", self.mask(&e.to_string().chars().take(300).collect::<String>()));
        }
        // A write the site may already hold is not healed: a re-walk and a retry would send the commit twice.
        let retry = first_ledger.retry(self.writes);
        if retry != Retry::AsIs {
            eprintln!("   [call] the site may hold this write ({}); a heal would send it again", match retry {
                Retry::Never => "confirmed",
                _ => "unconfirmed",
            });
            return (first, first_ledger);
        }
        // The call failed. If the site has drifted — a step now answers 422, a
        // field the site renamed — the recorded chain is no longer the site's
        // truth. Trace to the root: one fresh browser sighting, the chain
        // recomputed from it, and one retry.
        let (Some(root), Some((method, frag))) = (self.root.clone(), self.target.clone()) else {
            return (first, first_ledger);
        };
        let Some(mint) = self.browser.as_mut() else { return (first, first_ledger) };
        // One re-walk per site at a time: a burst of calls that all fail must not open a browser each.
        let Some(_healing) = HealGuard::take(&root) else {
            eprintln!("   [heal] {root} is already being re-walked; this call fails instead of opening another browser");
            return (first, first_ledger);
        };
        let sighting = match mint.sight(&root) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("   [heal] root sighting failed: {e}");
                return (first, first_ledger);
            }
        };
        // The fresh walk's session values join the jar: the recomputed chain's
        // Minted fields draw from the session that just minted them.
        for (k, v) in sighting.session.cookies.into_iter().chain(sighting.session.tokens) {
            self.jar.insert(k, v);
        }
        let mut g = match crate::graph::build(
            &[sighting.trace],
            |ex| ex.method == method && ex.url.path().contains(&frag),
        ) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("   [heal] rebuild failed: {e}");
                return (first, first_ledger);
            }
        };
        if !carry_inputs(&self.graph, &mut g) {
            eprintln!("   [heal] the fresh sighting has no place for the route's inputs; keeping the old chain");
            return (first, first_ledger);
        }
        eprintln!("   [heal] route drifted; chain recomputed from a fresh root sighting ({} steps)", g.steps.len());
        self.graph = g;
        self.save_graph();
        let (retried, retried_ledger) = self.run(inputs);
        match retried {
            Ok(v) => (Ok(v), retried_ledger),
            Err(e) => {
                eprintln!("   [heal] retry: {e}");
                (first, first_ledger.fold(retried_ledger))
            }
        }
    }

    fn run(&mut self, inputs: &HashMap<String, String>) -> (Result<Value, ReplayError>, Ledger) {
        let graph = self.graph.clone();
        self.run_with(&graph, inputs)
    }

    /// One replay of the given graph: the fast path's single-step graph and
    /// the full chain share this.
    fn run_with(&mut self, graph: &Graph, inputs: &HashMap<String, String>) -> (Result<Value, ReplayError>, Ledger) {
        // A step exists only to carry the session when everything downstream
        // takes from its response is a cookie: then the store serves those
        // values (fresh from the last mint) and the step never touches the
        // network — an ads endpoint whose body the capture lost can't break
        // the route.
        let mut session_steps: HashMap<usize, Vec<String>> = HashMap::new();
        for (n, step) in graph.steps.iter().enumerate() {
            let mut serves: Vec<String> = Vec::new();
            let mut only_session = true;
            for later in graph.steps.iter().skip(n + 1) {
                for f in &later.fields {
                    if let crate::graph::Class::Derived { origin } = &f.class {
                        if origin.exchange == step.exchange {
                            match (&f.loc, &origin.at) {
                                (crate::slots::Loc::Cookie(name), crate::provenance::At::SetCookie { .. }) => serves.push(name.clone()),
                                _ => only_session = false,
                            }
                        }
                    }
                }
            }
            if only_session && !serves.is_empty() {
                session_steps.insert(step.exchange, serves);
            }
        }
        let mut ledger = Ledger::of(graph);
        let transport: Box<dyn Fetch> = match self.chrome {
            true => match crate::http::ChromeFetch::new() {
                Ok(t) => Box::new(t),
                Err(e) => return (Err(e), ledger),
            },
            false => match HttpFetch::new() {
                Ok(t) => Box::new(t),
                Err(e) => return (Err(e), ledger),
            },
        };
        let mut runner = Runner {
            transport,
            browser: self.browser.take(),
            jar: std::mem::take(&mut self.jar),
            session_steps,
            walled: HashSet::new(),
            cache: HashMap::new(),
            home: self.host(),
            not_cookies: graph
                .steps
                .iter()
                .flat_map(|s| &s.fields)
                .filter_map(|f| match &f.class {
                    crate::graph::Class::Minted { name } if !matches!(f.loc, Loc::Cookie(_)) => Some(name.clone()),
                    _ => None,
                })
                .collect(),
            secrets: self.secrets.clone(),
        };
        let run = replay_ledgered(graph, inputs, &mut runner, &mut ledger);
        self.jar = runner.jar;
        self.browser = runner.browser;
        self.save_jar();
        let run = match run {
            Ok(r) => r,
            Err(e) => return (Err(e), ledger),
        };
        let body = run.target.response_body.as_deref().unwrap_or_default();
        if let Some(v) = run.target.json_body() {
            return (Ok(v), ledger);
        }
        // The route's target is the site's page (its results are rendered into the HTML): answer with the page read.
        if crate::page::is_html(body) {
            return (Ok(crate::page::read(body, &run.target.url)), ledger);
        }
        let answer = serde_json::from_str(body).map_err(|_| {
            eprintln!("   [debug] target body not JSON: {} bytes, head: {}", body.len(), self.mask(&body.chars().take(100).collect::<String>()));
            ReplayError::ShapeMismatch {
                expected: Value::Null,
                got: Value::String(body.chars().take(120).collect()),
            }
        });
        (answer, ledger)
    }
}

/// The run policy: plain HTTP first; a step the site walls (403) is re-run in
/// the browser and its answer cached; minted values come from the jar, which the
/// browser refreshes.
/// The roots being re-walked right now, process-wide.
static HEALING: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);

struct HealGuard(String);

impl HealGuard {
    fn take(root: &str) -> Option<Self> {
        let mut set = HEALING.lock().unwrap();
        set.get_or_insert_with(HashSet::new).insert(root.to_string()).then(|| HealGuard(root.to_string()))
    }
}

impl Drop for HealGuard {
    fn drop(&mut self) {
        if let Some(set) = HEALING.lock().unwrap().as_mut() {
            set.remove(&self.0);
        }
    }
}

struct Runner {
    transport: Box<dyn Fetch>,
    browser: Option<BrowserMint>,
    jar: HashMap<String, String>,
    /// Steps that only carry session values, by exchange, with the names they
    /// serve: answered from the store, never the network.
    session_steps: HashMap<usize, Vec<String>>,
    /// Exchanges the site answered with a wall, now browser-served.
    walled: HashSet<usize>,
    /// Cached browser answers by exchange.
    cache: HashMap<usize, Exchange>,
    /// The session's own site, whose calls carry its cookies.
    home: Option<String>,
    /// Jar entries that are not cookies: the header and body tokens the route mints.
    not_cookies: HashSet<String>,
    /// Secrets to mask in any logged text.
    secrets: crate::auth::Secrets,
}

impl Runner {
    /// The session's cookies on a call to the session's own site, the way a browser sends what it holds. A walk
    /// records requests before Chrome attaches their cookies, so a route has no cookie fields for most of them, yet
    /// the site still checks them (an anti-forgery header is only good with its cookie). Never sent to another site;
    /// the jar's non-cookie values (header tokens, widget answers the route names) stay out of the cookie.
    fn with_session_cookies(&self, req: &Request) -> Request {
        let mut req = req.clone();
        let (Some(home), Some(to)) = (self.home.as_deref(), req.url.host_str()) else { return req };
        if !crate::identity::same_site(home, to) || self.jar.is_empty() {
            return req;
        }
        let at = req.headers.iter().position(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        let mut pairs: Vec<String> = at.map(|i| req.headers[i].1.split("; ").map(String::from).collect()).unwrap_or_default();
        let held: HashSet<String> = pairs.iter().filter_map(|p| p.split_once('=').map(|(k, _)| k.to_string())).collect();
        for (k, v) in &self.jar {
            // The route names its tokens; a cookie may share their words (`_csrf` is the cookie a `csrf-token`
            // header is checked against), so names, not words, decide.
            let token = self.not_cookies.contains(k) || k.ends_with("-response");
            if !token && !held.contains(k) {
                pairs.push(format!("{k}={v}"));
            }
        }
        if pairs.is_empty() {
            return req;
        }
        match at {
            Some(i) => req.headers[i].1 = pairs.join("; "),
            None => req.headers.push(("cookie".into(), pairs.join("; "))),
        }
        req
    }

}

impl Fetch for Runner {
    fn session_values(&mut self, exchange: usize) -> Option<Vec<(String, String)>> {
        let names = self.session_steps.get(&exchange)?;
        let headers: Vec<(String, String)> = names
            .iter()
            .filter_map(|n| self.jar.get(n).map(|v| ("set-cookie".to_string(), format!("{n}={v}; Path=/"))))
            .collect();
        if headers.is_empty() {
            return None;
        }
        Some(headers)
    }

    fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        if let Some(ex) = self.cache.get(&req.exchange) {
            return Ok(ex.clone());
        }
        if let Some(names) = self.session_steps.get(&req.exchange) {
            // A session step: the values it issues are the store's, fresh from
            // the last mint, so no request is made at all.
            let headers: Vec<(String, String)> = names
                .iter()
                .filter_map(|n| self.jar.get(n).map(|v| ("set-cookie".to_string(), format!("{n}={v}; Path=/"))))
                .collect();
            return Ok(Exchange {
                method: req.method.clone(),
                url: req.url.clone(),
                request_headers: vec![],
                request_body: None,
                status: 200,
                response_headers: headers,
                response_body: Some(String::new()),
                response_mime: "application/octet-stream".into(),
                resource_type: Some("XHR".into()),
                main_frame: None,
            });
        }
        let with_cookies = self.with_session_cookies(req);
        let req = &with_cookies;
        let plain = self.transport.fetch(req)?;
        if plain.status != 403 {
            if plain.status >= 400 {
                eprintln!("   [debug] step {} {} -> {} body: {}",
                    req.exchange, req.url.path(), plain.status,
                    self.secrets.mask(req.body.as_deref().unwrap_or("")));
            }
            return Ok(plain);
        }
        // The site walls this step: the browser runs it, in the site's own
        // origin, and its answer serves the rest of the run.
        let Some(mint) = self.browser.as_mut() else { return Ok(plain) };
        let ex = mint.execute(req).map_err(|e| ReplayError::BadUrl(format!("browser step: {e}")))?;
        self.walled.insert(req.exchange);
        self.cache.insert(req.exchange, ex.clone());
        Ok(ex)
    }

    fn minted(&self, name: &str) -> Option<String> {
        self.jar.get(name).cloned()
    }
}

/// A fresh sighting walks the page with its example values, so the rebuilt target sees the caller's inputs as
/// constants. The old route's inputs go back where they were in the target; without them a healed call would
/// answer the example's question (the default query) instead of the caller's. False when the new target has no
/// such place, so the heal is refused rather than answering something else.
fn carry_inputs(old: &Graph, new: &mut Graph) -> bool {
    let (Some(o), Some(n)) = (old.steps.last(), new.steps.last_mut()) else { return false };
    for f in o.fields.iter().filter(|f| matches!(f.class, crate::graph::Class::Input { .. })) {
        match n.fields.iter_mut().find(|nf| nf.loc == f.loc) {
            Some(nf) => nf.class = f.class.clone(),
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::build;
    use crate::trace::{Exchange, Trace};

    /// A heal walks the page with its example query; the caller's input goes back where the old route had it,
    /// so the healed call answers the caller's query, not the example's.
    #[test]
    fn a_heal_keeps_the_callers_inputs() {
        let search = |q: &str| Trace {
            exchanges: vec![Exchange {
                method: "GET".into(),
                url: format!("https://crates.example/api/v1/crates?q={q}").parse().unwrap(),
                request_headers: vec![],
                request_body: None,
                status: 200,
                response_headers: vec![],
                response_body: Some(r#"{"crates":[{"name":"x"}]}"#.into()),
                response_mime: "application/json".into(),
                resource_type: Some("XHR".into()),
                main_frame: None,
            }],
            inputs: vec![],
        };
        let mut old = build(&[search("alloy")], |ex| ex.url.path().contains("crates")).unwrap();
        let q = old.steps.last_mut().unwrap().fields.iter_mut().find(|f| f.loc == Loc::Query("q".into())).unwrap();
        q.class = crate::graph::Class::Input { name: "q".into(), secret: false, default: Some("alloy".into()) };
        let mut healed = build(&[search("tauri")], |ex| ex.url.path().contains("crates")).unwrap();
        assert!(carry_inputs(&old, &mut healed));
        let f = healed.steps.last().unwrap().fields.iter().find(|f| f.loc == Loc::Query("q".into())).unwrap();
        assert!(matches!(&f.class, crate::graph::Class::Input { name, .. } if name == "q"));
    }

    /// A chain: the page's Set-Cookie is the token the api derives, so the
    /// graph keeps both steps and the target's token field is Derived.
    fn chain_traces() -> Vec<Trace> {
        // An API exchange (not a page): pages belong to the mint, and a page's
        // exchanged values classify as minted rather than derived.
        let page = |tok: &str| Exchange {
            method: "POST".into(),
            url: "https://shop.example/api/session".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("set-cookie".into(), format!("x-token={tok}; Path=/"))],
            response_body: Some(r#"{"ok":true}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let api = |tok: &str| Exchange {
            method: "GET".into(),
            url: "https://shop.example/api/p/list".parse().unwrap(),
            request_headers: vec![("x-token".into(), tok.into())],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(r#"{"items":[{"id":7}]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        };
        vec![
            Trace { exchanges: vec![page("tok_aaa_111111"), api("tok_aaa_111111")], inputs: vec![] },
            Trace { exchanges: vec![page("tok_bbb_222222"), api("tok_bbb_222222")], inputs: vec![] },
        ]
    }

    fn traces() -> Vec<Trace> {
        let page = Exchange {
            method: "GET".into(),
            url: "https://shop.example/app".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some("<html>shop</html>".into()),
            response_mime: "text/html".into(),
            resource_type: Some("Document".into()),
            main_frame: None,
        };
        let api = |tok: &str| Exchange {
            method: "GET".into(),
            url: "https://shop.example/api/p/list".parse().unwrap(),
            request_headers: vec![("x-token".into(), tok.into())],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(r#"{"items":[{"id":7}]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        };
        vec![
            Trace { exchanges: vec![page.clone(), api("tok_aaa_111111")], inputs: vec![] },
            Trace { exchanges: vec![page, api("tok_bbb_222222")], inputs: vec![] },
        ]
    }

    /// A route's minted values persist across calls through the session store:
    /// the first call can't run (no minted token anywhere), the second carries a
    /// stored one through, browserless, against a live local site.
    #[test]
    fn minted_values_carry_across_calls_via_the_store() {
        use crate::trace::{Exchange, Trace};
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new()
                    .route("/app", axum::routing::get(|| async { axum::response::Html("<html>shop</html>") }))
                    .route("/api/p/list", axum::routing::get(|| async { axum::Json(serde_json::json!({ "items": [ { "id": 7 } ] })) }));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap()).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        let addr = rx.recv().unwrap();
        let base = format!("http://{addr}");

        let page = Exchange {
            method: "GET".into(),
            url: format!("{base}/app").parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some("<html>shop</html>".into()),
            response_mime: "text/html".into(),
            resource_type: Some("Document".into()),
            main_frame: None,
        };
        let api = |tok: &str| Exchange {
            method: "GET".into(),
            url: format!("{base}/api/p/list").parse().unwrap(),
            request_headers: vec![("x-token".into(), tok.into())],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(r#"{"items":[{"id":7}]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        };
        let g = build(
            &[Trace { exchanges: vec![page.clone(), api("tok_aaa_111111")], inputs: vec![] },
                Trace { exchanges: vec![page, api("tok_bbb_222222")], inputs: vec![] }],
            |e| e.url.path() == "/api/p/list",
        )
        .unwrap();

        let dir = std::env::temp_dir().join(format!("route-client-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        // No stored session: the minted token is simply not sent, as a browser
        // omits a cookie it does not hold — so the site answers 401 and the call
        // fails with that, not with a missing-session error.
        let mut client = RouteClient::new(g.clone()).with_session_store(&dir);
        // The absent token is not sent, so the request still goes out: the
        // store decides what the session carries, never the replay.
        let sent = client.call(&HashMap::new());
        assert!(            !matches!(sent, Err(ReplayError::MissingMinted(_))),
            "a missing session value must not block the call: {sent:?}"
        );

        // The node's session store gains the token (as a mint would have): the
        // same call then runs browserless.
        std::fs::create_dir_all(&dir).unwrap();
        let host = addr.to_string();
        std::fs::write(
            dir.join(format!("{host}.json")),
            serde_json::to_string(&serde_json::json!({ "x-token": "tok_ccc_333333" })).unwrap(),
        )
        .unwrap();
        let mut client = RouteClient::new(g).with_session_store(&dir);
        let answer = client.call(&HashMap::new()).expect("the stored session carries");
        assert_eq!(answer["items"][0]["id"], 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(dead_code)]
    fn loc_is_public(_: Loc) {}

    /// Target-first: a target whose fields are all minted answers without
    /// walking the chain; a target that derives from an earlier step falls
    /// back to the full chain (its minted-only attempt fails fast). A write
    /// target that may have been sent is never sent a second time by the chain.
    #[test]
    fn a_write_that_may_have_committed_is_not_retried() {
        // A write route: the session POST answers with a cookie, then the order POST is the commit.
        let session = Exchange {
            method: "POST".into(),
            url: "https://shop.example/api/session".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("set-cookie".into(), "sid=abc; Path=/".into())],
            response_body: Some(r#"{"ok":true}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let order = Exchange {
            method: "POST".into(),
            url: "https://shop.example/api/orders".parse().unwrap(),
            request_headers: vec![],
            request_body: Some(r#"{"item":"lamp"}"#.into()),
            status: 201,
            response_headers: vec![],
            response_body: Some(r#"{"id":"o1"}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let g = build(&[Trace { exchanges: vec![session, order], inputs: vec![] }], |e| e.url.path() == "/api/orders").unwrap();
        assert!(chain_client_writes(&g), "the fixture route writes");
        let mut ledger = Ledger::of(&g);
        let commit = ledger.marks.last().expect("the route marks its commit").step;
        ledger.sending(commit);
        ledger.answered(commit, 502);
        assert_eq!(ledger.retry(true), Retry::CheckFirst, "a committed write is not healed");
        assert_eq!(ledger.effect(true), crate::ledger::Effect::MaybeCommitted);
        // The target alone is the same commit: a target-first run that may have sent it ends the call.
        let mut target_only = g.clone();
        let target = target_only.steps.pop().unwrap();
        target_only.steps = vec![target];
        let mut client = RouteClient::new(g.clone());
        let (answer, ledger) = client.call_with_ledger(&HashMap::new());
        assert!(answer.is_err(), "shop.example does not resolve: {answer:?}");
        assert!(ledger.possible_commit(), "the target POST may have reached the site");
        assert_eq!(ledger.retry(true), Retry::CheckFirst);
    }

    /// Whether a graph writes, as the client reads it.
    fn chain_client_writes(g: &Graph) -> bool {
        route_writes(g)
    }

    /// Target-first: a target whose fields are all minted answers without
    /// walking the chain; a target that derives from an earlier step falls
    /// back to the full chain (its minted-only attempt fails fast).
    #[test]
    fn target_first_wins_when_minted_and_falls_back_when_derived() {
        // Win: the target's fields are minted, so a target-only graph answers
        // straight from the jar.
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let mut client = RouteClient::new(g.clone());
        client.jar.insert("x-token".into(), "tok_jar_999999".into());
        let mut target_only = g.clone();
        let target = target_only.steps.pop().unwrap();
        target_only.steps = vec![target];
        // The jar serves the minted token, so the request goes out — a
        // network error (shop.example does not resolve), not a missing-source
        // one: the fast path realized every field without the chain.
        match client.run_with(&target_only, &HashMap::new()).0 {
            Err(ReplayError::SourceMissing { .. }) => panic!("jar should have served the minted token"),
            Err(ReplayError::Unconfirmed { .. }) => panic!("no unconfirmed fields in this graph"),
            other => assert!(other.is_err(), "shop.example must not resolve: {other:?}"),
        }

        // Fallback: the token derives from the page's Set-Cookie, so the
        // target alone fails fast and the full chain answers.
        let cg = build(&chain_traces(), |e| e.url.path() == "/api/p/list").unwrap();
        assert!(cg.steps.len() >= 2, "chain fixture should be multi-step");
        let mut chain_client = RouteClient::new(cg.clone());
        let mut target_only_chain = cg.clone();
        let target = target_only_chain.steps.pop().unwrap();
        target_only_chain.steps = vec![target];
        assert!(
            chain_client.run_with(&target_only_chain, &HashMap::new()).0.is_err(),
            "target-only must fail when the token derives from an earlier step"
        );
        // The full chain also gets past field realization (network error,
        // not a source error).
        match chain_client.run_with(&cg, &HashMap::new()).0 {
            Err(ReplayError::SourceMissing { .. }) => panic!("full chain must realize every field"),
            other => assert!(other.is_err(), "shop.example must not resolve: {other:?}"),
        }
    }
}
