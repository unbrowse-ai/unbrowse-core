//! The calling harness: a learned route plus the machinery to call it, with the
//! browser only where a site insists.
//!
//! Everything per-site is data — the [`Graph`] and the session store. The
//! mechanisms are general:
//!
//! - every step is plain HTTP first;
//! - a step the site walls (403) is re-run in the node's browser, whose cookies
//!   refresh the session store;
//! - browser-minted values (`Class::Minted`, cookies and session header tokens)
//!   come from the store, so a minted session carries across calls;
//! - the jar's cookies go where the browser that earned them sent them: to the
//!   session's own host whole, and down the site as far as each cookie's
//!   recorded `Domain` reaches, so the clearance a walk earned carries every
//!   step of the chain and the browser stays shut.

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
    /// The jar as this client last read or wrote it, None when there was no file: what a save measures its changes
    /// against, so it writes what this client changed and not everything it remembers.
    loaded: Option<HashMap<String, String>>,
    /// How far each of the jar's cookies goes: the `Domain` the walk, the site's own answers or an import set it
    /// for, kept beside the jar in its own file (`scope_path`) so a call can send a cookie where the browser that
    /// earned it would — down the site, never off it. A name with no entry is a host-only cookie: the jar's own
    /// host and nowhere else, as the jar alone would have it.
    jar_domains: HashMap<String, String>,
    /// The scope file as this client last read it, for the same measure at a save as [`RouteClient::loaded`].
    loaded_scope: Option<HashMap<String, String>>,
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
    /// Whether the route writes: a read may be healed and retried, a write only when it sent nothing.
    writes: bool,
    /// Someone saw a call of the route change the site, whatever the rule reads of its requests ([`Ledger::of_route`]).
    judged_write: bool,
    /// Whose rule every request of the call is held to: whose route this is.
    egress: crate::egress::Egress,
    /// The hosts the owner keeps the node off: a heal whose fresh chain reaches one is refused.
    excluded: Vec<String>,
    /// The chain a heal found and a retry proved, for the caller to keep as the route.
    healed: Option<Graph>,
    /// What the last call cost (`learn.rung`): the rung of each step that answered, and the highest it reached.
    made: crate::rung::Made,
    /// The browser already running to walk in, and where pictures of a walk go, kept here so the order the builder's
    /// calls come in doesn't matter: `with_browser` takes them up whenever it comes.
    cdp: Option<String>,
    frames: Option<agent_browser_core::screencast::FrameSink>,
    /// Signs the site in again in its browser, handing back the session that earned: tried before a re-walk when an
    /// answer says the session is gone, since a walk signed out can only learn the signed-out page.
    sign_in: Option<SignIn>,
}

impl RouteClient {
    pub fn new(graph: Graph) -> Self {
        let writes = route_writes(&graph);
        // A step made from someone else's body says so: such a route is held to their rule unless a caller says otherwise.
        let egress = if graph.steps.iter().any(|s| s.foreign) { crate::egress::Egress::Foreign } else { Default::default() };
        Self { cdp: None, frames: None, sign_in: None, graph, store: None, browser: None, jar: HashMap::new(), loaded: None, jar_domains: HashMap::new(), loaded_scope: None, chrome: false, root: None, target: None, writes, judged_write: false, egress, excluded: Vec::new(), healed: None, made: Default::default() }
    }

    /// Holds the route to the write rules when someone saw a call of it change the site (an agent's judgement, R1.25),
    /// though the rule reads its requests as reads: its target is a commit, never sent twice by a retry or a heal.
    pub fn with_judged_write(mut self, judged: bool) -> Self {
        self.judged_write = judged;
        self.writes |= judged;
        self
    }

    /// Holds every request the call makes to `egress`: its steps, their redirects and the addresses they resolve to.
    /// A route this node didn't learn itself (`Egress::Foreign`) never runs in the browser, neither a walled step nor
    /// a heal's re-walk: the browser connects by itself, where no per-call rule is checked, and a re-walk would walk
    /// a page someone else named. Such a route that fails is let go and fetched afresh instead.
    pub fn with_egress(mut self, egress: crate::egress::Egress) -> Self {
        self.egress = egress;
        if egress == crate::egress::Egress::Foreign {
            self.browser = None;
        }
        self
    }

    /// Holds a heal to the hosts the owner excluded: the route was checked before the call, the chain a heal finds
    /// is new, and it never takes the owner's session where they said not to.
    pub fn with_excluded(mut self, excluded: Vec<String>) -> Self {
        self.excluded = excluded;
        self
    }

    /// Teaches the client where the flow starts: on a failed call, the browser
    /// walks `root` once more, the graph is rebuilt from that sighting (root to
    /// `target_path`), and the call is retried with the recomputed chain.
    pub fn with_root(mut self, root: &str, target_method: &str, target_path: &str) -> Self {
        self.root = Some(root.to_string());
        self.walk_in_the_roots_profile();
        self.target = Some((target_method.to_string(), target_path.to_string()));
        self
    }

    /// The heal walks the root, so it walks in the root's own profile, the one the route was learned in: a page of one
    /// site never runs in a profile kept for another.
    fn walk_in_the_roots_profile(&mut self) {
        let host = self.root.as_deref().and_then(|r| url::Url::parse(r).ok()).and_then(|u| u.host_str().map(String::from));
        if let (Some(b), Some(host)) = (self.browser.as_mut(), host) {
            b.profile = dirs::home_dir().map(|h| h.join(".unbrowse/profiles").join(&host).to_string_lossy().into_owned());
            b._host = host;
        }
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

    /// How to sign the site in again. A route this node didn't learn itself never takes one: it never runs in the
    /// browser, and the owner's login is never spent on someone else's route.
    pub fn with_sign_in(mut self, sign_in: Option<SignIn>) -> Self {
        self.sign_in = sign_in.filter(|_| self.egress == crate::egress::Egress::Own);
        self
    }

    /// Takes in a session the browser earned since this client read its jar.
    pub fn absorb(&mut self, jar: HashMap<String, String>) {
        self.jar.extend(jar);
    }

    pub fn with_session_store(mut self, dir: impl Into<PathBuf>) -> Self {
        self.store = Some(dir.into());
        self.load_jar();
        self
    }

    /// Uses the node's browser (the fork's `agent-browser` CLI) for steps the
    /// site walls. Without it, a walled step fails the call honestly.
    pub fn with_browser(mut self, browser: &str) -> Self {
        if self.egress == crate::egress::Egress::Foreign {
            return self;
        }
        let host = self.graph.steps.last().map(|s| s.url.split('/').nth(2).unwrap_or("site").to_string());
        // Each client's walk is its own: its log is written and read back under a name no other heal shares, so one
        // heal never reads another's walk as its sighting.
        static CLIENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let own = format!("route-client-{}-{}", std::process::id(), CLIENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.browser = host.map(|host| BrowserMint {
            try_controls: false,
            frames: self.frames.clone(),
            seed: Vec::new(),
            browser: browser.to_string(),
            cdp_endpoint: self.cdp.clone(),
            user_agent: Some("unbrowse-node/0.1.0".to_string()),
            capture_dir: std::env::temp_dir().join(format!("{own}-capture")),
            session: own,
            profile: Some(unbrowse_files::private::home().join("profiles").join(&host).to_string_lossy().into_owned()),
            _host: host,
        });
        self.walk_in_the_roots_profile();
        self
    }

    /// Walks in a browser already running, at its DevTools address, rather than launching one: the site's profile
    /// can only be open in one browser at a time.
    pub fn with_cdp(mut self, endpoint: Option<String>) -> Self {
        self.cdp = endpoint.clone();
        if let Some(b) = self.browser.as_mut() {
            b.cdp_endpoint = endpoint;
        }
        self
    }

    /// Sends pictures of a heal's walk to `sink`, for whoever watches it.
    pub fn with_frames(mut self, sink: agent_browser_core::screencast::FrameSink) -> Self {
        self.frames = Some(sink.clone());
        if let Some(b) = self.browser.as_mut() {
            b.frames = Some(sink);
        }
        self
    }

    fn load_jar(&mut self) {
        if let (Some(dir), Some(host)) = (&self.store, self.host()) {
            let path = dir.join(format!("{host}.json"));
            if let Ok(Some(jar)) = unbrowse_files::JAR.read_at(&path) {
                self.loaded = Some(jar);
                self.jar = self.loaded.clone().unwrap_or_default();
            }
            // How far each cookie goes is kept beside the jar, in its own file: what the walk recorded before it
            // was written, and what later calls kept. An entry for a name the jar doesn't hold says nothing about
            // anything sent, so it goes.
            let file: Option<HashMap<String, String>> = unbrowse_files::JAR.read_at(&scope_path(dir, &host)).ok().flatten();
            if let Some(mut scope) = file {
                scope.retain(|k, _| self.jar.contains_key(k));
                self.jar_domains = scope.clone();
                self.loaded_scope = Some(scope);
            }
        }
    }

    /// Writes what this run changed onto the jar as it stands now ([`jar_after`]): calls and sign-outs run beside each
    /// other, and one that read the jar earlier never puts back what another took out. The reach of each cookie goes
    /// beside the jar the same way — with the same measure, and never at all when the session itself was dropped.
    fn save_jar(&mut self) {
        let (Some(dir), Some(host)) = (self.store.clone(), self.host()) else { return };
        // A jar a newer node saved is never written over.
        let path = dir.join(format!("{host}.json"));
        let _held = JAR_WRITES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if unbrowse_files::JAR.writable(&path).is_err() {
            return;
        }
        let Ok(on_disk) = unbrowse_files::JAR.read_at(&path) else { return };
        let Some(jar) = jar_after(on_disk, self.loaded.as_ref(), &self.jar) else {
            eprintln!("   [call] the session for {host} was dropped during the call; it stays dropped");
            self.jar.clear();
            self.loaded = None;
            self.jar_domains.clear();
            self.loaded_scope = None;
            return;
        };
        if let Ok(json) = unbrowse_files::JAR.to_vec_pretty(&jar) {
            let _ = unbrowse_files::private::write(&path, &json);
            let _ = unbrowse_files::private::narrow(&dir);
        }
        self.jar = jar.clone();
        self.loaded = Some(jar);
        let scope_file = scope_path(&dir, &host);
        let on_scope: Option<HashMap<String, String>> = unbrowse_files::JAR.read_at(&scope_file).ok().flatten();
        let had_file = on_scope.is_some();
        if let Some(scope) = jar_after(on_scope, self.loaded_scope.as_ref(), &self.jar_domains) {
            // No scope file and nothing to put in it is no file to make; anything else is written the way the jar is
            // (the folder was narrowed with it).
            if (had_file || !scope.is_empty()) && unbrowse_files::JAR.writable(&scope_file).is_ok() {
                if let Ok(json) = unbrowse_files::JAR.to_vec_pretty(&scope) {
                    let _ = unbrowse_files::private::write(&scope_file, &json);
                }
            }
            self.jar_domains = scope.clone();
            self.loaded_scope = Some(scope);
        } else {
            // The scope file went while this ran, as a sign-out takes both: its reach stays gone too.
            self.jar_domains.clear();
            self.loaded_scope = None;
        }
    }

    fn host(&self) -> Option<String> {
        jar_name(&self.graph)
    }

    /// The route's own place: the scheme and host of its target, whose jar this client holds.
    fn home(&self) -> Option<(String, String)> {
        let u = url::Url::parse(&origin_of(&self.graph.steps.last()?.url)).ok()?;
        Some((u.scheme().to_string(), u.host_str()?.to_ascii_lowercase()))
    }

    /// Calls the route with `inputs` and returns the target's parsed JSON body.
    pub fn call(&mut self, inputs: &HashMap<String, String>) -> Result<Value, ReplayError> {
        self.call_with_ledger(inputs).0
    }

    /// The chain as it stands after a call: a heal that re-walked the root replaces it, even when its retry failed.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// The chain a heal found, once a retry on it answered: what the route is from now on, so the next call doesn't pay
    /// for the same walk. A chain whose retry failed proves nothing and is never handed back.
    pub fn healed(&self) -> Option<&Graph> {
        self.healed.as_ref()
    }

    /// What the last call cost: the rung that made each step of the run that answered, and the highest rung anything
    /// done for the call reached (`learn.rung`). A walk to mend the route, or a sign-in, is the browser's work.
    pub fn made(&self) -> &crate::rung::Made {
        &self.made
    }

    /// Calls the route, and says what the call did to the site whether or not it answered: a write that may have
    /// reached the site is never sent twice, and the ledger is how the caller learns it must check before retrying.
    pub fn call_with_ledger(&mut self, inputs: &HashMap<String, String>) -> (Result<Value, ReplayError>, Ledger) {
        self.made = Default::default();
        self.writes = self.judged_write || route_writes(&self.graph);
        // Every step the route says enough about is checked against the call's rule before any is sent: a step the
        // rule refuses fails the call with nothing sent, not after the steps before it ran.
        for (n, s) in self.graph.steps.iter().enumerate() {
            if let Err(e) = self.egress.template(&s.url) {
                return (Err(ReplayError::Refused(format!("step {} of the route: {e}", n + 1))), Ledger::of_route(&self.graph, self.judged_write));
            }
        }
        // Target-first: the chain's job is to mint the session, and a warm jar
        // may already carry it. The target exchange runs alone; its fields that
        // derive from earlier steps fail fast (SourceMissing) and the full
        // chain runs instead — so the fast path only wins when it can, and a
        // route's side effects (a login POST that refreshes the session) are
        // only skipped when the minted values already answer.
        if target_may_run_alone(&self.graph, self.judged_write) {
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
            eprintln!("   [call] failed before any heal: {}", e.to_string().chars().take(300).collect::<String>());
        }
        // What the caller or the rule got wrong, and a site that is down, a walk can't mend: no browser opens for it.
        if first.as_ref().err().is_some_and(|e| !a_walk_can_mend(e)) {
            return (first, first_ledger);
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
        let home = self.home().map(|(_, h)| h);
        if self.browser.is_none() {
            return (first, first_ledger);
        }
        // One re-walk per site at a time: a burst of calls that all fail must not open a browser each.
        let Some(_healing) = HealGuard::take(&root) else {
            eprintln!("   [heal] {root} is already being re-walked; this call fails instead of opening another browser");
            return (first, first_ledger);
        };
        // An answer that says the session is gone wants signing in, not a re-walk: a walk signed out reads the signed-out
        // page. A retry that may have written stands as it is, as anywhere else.
        if first.as_ref().err().is_some_and(session_gone) {
            if let Some(jar) = self.sign_in.as_mut().and_then(|sign_in| sign_in()) {
                self.made.reach(crate::rung::Rung::Browser);
                self.jar.extend(jar);
                let (again, ledger) = self.run(inputs);
                if again.is_ok() || ledger.retry(self.writes) != Retry::AsIs {
                    return (again, ledger);
                }
            }
        }
        let Some(mint) = self.browser.as_mut() else { return (first, first_ledger) };
        self.made.reach(crate::rung::Rung::Browser);
        let sighting = mint.sight(&root);
        let _ = std::fs::remove_dir_all(&mint.capture_dir);
        let sighting = match sighting {
            Ok(s) => s,
            Err(e) => {
                eprintln!("   [heal] root sighting failed: {e}");
                return (first, first_ledger);
            }
        };
        // The fresh walk's session values join the jar: the recomputed chain's Minted fields draw from the session
        // that just minted them.
        merge_sighting(&mut self.jar, home.as_deref(), &root, sighting.session, &minted_tokens(&self.graph), &mut self.jar_domains);
        // The route's target is on its own origin: the fresh chain's target must be the same origin's call, so a heal
        // never moves the route, and its session, onto another host the root page also called.
        let origin = self.graph.steps.last().map(|s| origin_of(&s.url));
        let walked = sighting.trace.clone();
        let mut g = match rebuilt(&self.graph, sighting.trace, &method, &frag, origin.as_deref(), &self.excluded) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("   [heal] {why}");
                return (first, first_ledger);
            }
        };
        // What the page's code made is read off the fresh walk as it was off the first (`learn.derivation`), before
        // anything is taken for the session's.
        crate::derive::discover(&mut g, &walked, &walked);
        // A header seen once with no source is the session's: the jar keeps it, the graph only names it.
        for (k, v) in crate::graph::session_headers(&mut g) {
            self.jar.insert(k, v);
        }
        eprintln!("   [heal] route drifted; chain recomputed from a fresh root sighting ({} steps)", g.steps.len());
        self.graph = g;
        let (retried, retried_ledger) = self.run(inputs);
        match retried {
            Ok(v) => {
                self.healed = Some(self.graph.clone());
                (Ok(v), retried_ledger)
            }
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
        let session_steps = session_steps(graph, self.judged_write);
        let mut ledger = Ledger::of_route(graph, self.judged_write);
        let transport: Box<dyn Fetch> = match self.chrome {
            true => match crate::http::ChromeFetch::held_to(self.egress) {
                Ok(t) => Box::new(t),
                Err(e) => return (Err(e), ledger),
            },
            false => match HttpFetch::held_to(self.egress) {
                Ok(t) => Box::new(t),
                Err(e) => return (Err(e), ledger),
            },
        };
        let mut runner = Runner {
            transport,
            browser: self.browser.take(),
            jar: std::mem::take(&mut self.jar),
            jar_domains: std::mem::take(&mut self.jar_domains),
            session_steps,
            walled: HashSet::new(),
            refused_on_the_walk: graph.steps.iter().filter(|s| s.status == 403).map(|s| s.exchange).collect(),
            home: self.home(),
            not_cookies: minted_tokens(graph),
            page: graph.page.clone(),
            scripts: graph.scripts.clone(),
            signed: std::cell::RefCell::new(HashMap::new()),
            page_read: std::cell::Cell::new(false),
            sandbox_off: std::cell::Cell::new(false),
            reached: std::cell::Cell::new(crate::rung::Rung::Walk),
            foreign: self.egress == crate::egress::Egress::Foreign,
        };
        let run = replay_ledgered(graph, inputs, &mut runner, &mut ledger);
        // What the run reached counts whether or not it answered: a page opened to sign a call that then failed was
        // still opened.
        self.made.reach(runner.reached.get());
        // A walled step kept the browser open for the steps after it. Its session is this client's alone: the next
        // call opens its own, so this one is closed with the run.
        if !runner.walled.is_empty() {
            if let Some(b) = &runner.browser {
                b.close();
            }
        }
        self.jar = runner.jar;
        self.jar_domains = runner.jar_domains;
        self.browser = runner.browser;
        self.save_jar();
        let run = match run {
            Ok(r) => r,
            Err(e) => return (Err(e), ledger),
        };
        self.made.answered(run.rungs.clone());
        let body = run.target.response_body.as_deref().unwrap_or_default();
        let content_type = run.target.response_header("content-type").unwrap_or(&run.target.response_mime).to_string();
        // The route's target is the site's page, or a piece of one (its results are rendered into the HTML): answer
        // with the state it embeds when that holds what the page shows, else with the page read (`page::answer`).
        let like = graph.steps.last().and_then(|s| s.response_shape.as_ref());
        if crate::page::is_markup(&content_type, body) && serde_json::from_str::<Value>(body).is_err() {
            // A page read for its text keeps its script's shape as a guard, never as the answer to read.
            let like = like.filter(|_| !graph.steps.last().is_some_and(|s| s.reads_page));
            let asked: Vec<&str> = inputs.values().map(String::as_str).collect();
            let (answer, read) = crate::page::answer_like(body, &run.target.url, like, &asked);
            if let Some(why) = read.then(|| crate::page::a_check_not_the_page(&answer, &asked)).flatten() {
                return (Err(ReplayError::NotAnAnswer { status: run.target.status, why, challenge: true }), ledger);
            }
            // A page served as 404 that said back what was asked (`answer::found_nothing`) says so beside what it shows.
            let mut answer = answer;
            if let (true, Some(page)) = (run.target.status >= 400, answer.as_object_mut()) {
                page.insert("status".into(), Value::from(run.target.status));
            }
            return (Ok(answer), ledger);
        }
        if let Some(v) = run.target.json_body_like(like) {
            return (Ok(v), ledger);
        }
        // A target that serves its data as text (a feed, XML, Markdown, plain text): the text is the answer.
        if let Some(v) = crate::answer::text_answer(&content_type, body) {
            return (Ok(v), ledger);
        }
        let answer = serde_json::from_str(body).map_err(|_| {
            eprintln!("   [debug] target body not JSON: {} bytes, head: {}", body.len(), body.chars().take(100).collect::<String>());
            ReplayError::ShapeMismatch {
                expected: Value::Null,
                got: Value::String(body.chars().take(120).collect()),
            }
        });
        (answer, ledger)
    }
}

/// The run policy: plain HTTP first; a step the site walls (403) is re-run in
/// the browser; minted values come from the jar, which the browser refreshes.
/// The roots being re-walked right now, process-wide.
static HEALING: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);

struct HealGuard(String);

impl HealGuard {
    fn take(root: &str) -> Option<Self> {
        let mut set = HEALING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set.get_or_insert_with(HashSet::new).insert(root.to_string()).then(|| HealGuard(root.to_string()))
    }
}

impl Drop for HealGuard {
    fn drop(&mut self) {
        if let Some(set) = HEALING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
            set.remove(&self.0);
        }
    }
}

struct Runner {
    transport: Box<dyn Fetch>,
    browser: Option<BrowserMint>,
    jar: HashMap<String, String>,
    /// How far each of the jar's cookies goes (its `Domain`, when the site set it for more than one host): the
    /// reach a step's host is checked against, beside the value it sends.
    jar_domains: HashMap<String, String>,
    /// Steps that only carry session values, by exchange, with the names they
    /// serve: answered from the store, never the network.
    session_steps: HashMap<usize, Vec<String>>,
    /// Exchanges the site answered with a wall, now browser-served.
    walled: HashSet<usize>,
    /// Exchanges the walk itself saw answered 403: the recorded answer, not a wall to run a browser at.
    refused_on_the_walk: HashSet<usize>,
    /// The session's own place, scheme and host: the jar holds what the browser sends there.
    home: Option<(String, String)>,
    /// Jar entries that are not cookies: the header and body tokens the route mints.
    not_cookies: HashSet<String>,
    /// The page the route was learned on, with the caller's values as `{name}`, and the scripts that produce its
    /// computed values: the signing bridge's input (`crate::sandbox`).
    page: Option<String>,
    scripts: Vec<crate::signing::Script>,
    /// The requests the page's own code made, by `METHOD path`: read once per run, from the page opened with the
    /// caller's values (the browser bridge), and reused for every signed step after it.
    signed: std::cell::RefCell<HashMap<String, crate::sandbox::Signed>>,
    /// The warm page has been read in this run: a call it did not make is not one asking it again would produce.
    page_read: std::cell::Cell<bool>,
    /// The sandbox could not sign this bundle: it answers the same nothing for every later step of this run.
    sandbox_off: std::cell::Cell<bool>,
    /// The highest rung anything this run did reached (`learn.rung`), answered or not.
    reached: std::cell::Cell<crate::rung::Rung>,
    /// The route is someone else's: code it carries is a peer's word for the site's, and is never run (`learn.isolate`,
    /// `learn.reference`).
    foreign: bool,
}

impl Runner {
    /// Counts something this run did at `rung`, answered or not (`learn.rung`).
    fn reach(&self, rung: crate::rung::Rung) {
        self.reached.set(self.reached.get().max(rung));
    }

    /// The session's cookies as a browser sends what it holds: to the session's own host whole, and down the site
    /// from it as far as each cookie's own `Domain` reaches — the walk and the site's own answers recorded that
    /// beside the value, so the clearance a site set for its whole site rides every step of a chain under that
    /// domain, and the browser those calls answer for never has to open. A walk records requests before Chrome
    /// attaches their cookies, so a route has no cookie fields for most of them, yet the site still checks them (an
    /// anti-forgery header is only good with its cookie). The jar's non-cookie values (header tokens, widget
    /// answers the route names) stay out of the cookie.
    ///
    /// The jar itself holds names and values only, so which cookies were Secure it no longer knows: everything goes
    /// only on the scheme the jar was kept for, and never in the clear ([`secure_context`]), where a Secure cookie
    /// never goes. A recorded `Domain` widens a cookie across its site and no further — the host it reaches must
    /// share the jar's own site ([`crate::identity::same_site`]), so a scope the jar holds never carries this
    /// session to another site, and a cookie the jar set for one host alone stays on that host.
    fn with_session_cookies(&self, req: &Request) -> Request {
        let mut req = req.clone();
        let (Some((scheme, home)), Some(to)) = (self.home.as_ref(), req.url.host_str()) else { return req };
        if req.url.scheme() != scheme || !secure_context(&req.url) || self.jar.is_empty() {
            return req;
        }
        let own = to.eq_ignore_ascii_case(home);
        if !own && !crate::identity::same_site(home, to) {
            return req;
        }
        let at = req.headers.iter().position(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        let mut pairs: Vec<String> = at.map(|i| req.headers[i].1.split("; ").map(String::from).collect()).unwrap_or_default();
        let held: HashSet<String> = pairs.iter().filter_map(|p| p.split_once('=').map(|(k, _)| k.to_string())).collect();
        for (k, v) in &self.jar {
            // The route names its tokens; a cookie may share their words (`_csrf` is the cookie a `csrf-token`
            // header is checked against), so names, not words, decide.
            let token = self.not_cookies.contains(k) || k.ends_with("-response");
            if token || held.contains(k) {
                continue;
            }
            // The session's own host gets the jar whole; another host of the same site gets only the cookies set
            // for a domain that reaches it.
            if own || self.jar_domains.get(k).is_some_and(|d| crate::mint::sent_to(d, to)) {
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

impl Runner {
    /// The cookies an answer sets join the jar as a browser keeps them: everything set on the session's own host
    /// (a sign-in's session, set on its redirect too, which the transport hands on), and a cookie the site set for
    /// a domain from any host of it — when that domain reaches both the host that set it (or a browser would
    /// refuse the cookie) and this jar's own host (or it would never come back here), the cookie is the site's own
    /// and its reach is kept beside its value, so the calls after this one send it down the site. A host-only
    /// cookie set on another host is that host's session, not this jar's, and stays out; another site's cookie
    /// never joins. A cookie set empty, or set to expire, is taken out, and its recorded reach with it.
    fn keep_set_cookies(&mut self, ex: &Exchange) {
        let Some((_, home)) = self.home.as_ref() else { return };
        let host = ex.url.host_str().unwrap_or_default();
        let own = host.eq_ignore_ascii_case(home);
        for (name, value, domain) in ex.cookie_changes_scoped() {
            let reach = match domain {
                Some(d) => {
                    if !crate::mint::sent_to(&d, host) || !crate::mint::sent_to(&d, home) {
                        continue; // a domain the host isn't in is refused, as a browser refuses it
                    }
                    Some(d)
                }
                None if own => None,
                None => continue, // another host's own session is not this jar's
            };
            match value {
                Some(value) => {
                    self.jar.insert(name.clone(), value);
                    match reach {
                        Some(d) => { self.jar_domains.insert(name, d); }
                        None => { self.jar_domains.remove(&name); }
                    }
                }
                None => {
                    self.jar.remove(&name);
                    self.jar_domains.remove(&name);
                }
            }
        }
    }
}

impl Fetch for Runner {
    fn allows(&self, req: &Request) -> Result<(), ReplayError> {
        self.transport.allows(req)
    }

    /// The page's own scripts, run again: booted at the route's page with the caller's values in its address, the
    /// page's code builds and signs the call, and the headers it sets are the answer. A route with no scripts (or a
    /// machine with no signing runtime) says so, and the step goes to the browser.
    fn sign_request(&self, req: &Request, inputs: &HashMap<String, String>) -> Option<crate::sandbox::Signed> {
        let Some(page) = self.page.as_deref() else { eprintln!("   [sign] no page on the route"); return None };
        if self.scripts.is_empty() { eprintln!("   [sign] no scripts on the route"); }
        let page = page_with(page, inputs);
        let key = format!("{} {}", req.method.to_uppercase(), req.url.path());
        if let Some(found) = self.signed.borrow().get(&key) {
            return Some(found.clone());
        }
        // Scripts a route someone else sent carries are that peer's word for the site's code. They are never run: a
        // script runs here only when this node got it from the site (`learn.reference`).
        if self.foreign && !self.scripts.is_empty() {
            eprintln!("   [sign] the route is someone else's: the scripts it carries are not run");
            return None;
        }
        // A bundle simple enough for the sandbox is signed without opening a page — once: a bundle it could not sign
        // is not signable by it later either.
        if !self.scripts.is_empty() && !self.sandbox_off.get() {
            let bundle: crate::sandbox::Bundle = self.scripts.iter().map(|s| (s.url.clone(), s.body.clone())).collect();
            let cookies: String = self.jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
            match crate::sandbox::sign(&bundle, &page, req, &cookies) {
                Some(signed) => {
                    eprintln!("   [sign] sandbox signed {} {}", req.method, req.url.path());
                    self.reach(signed.by);
                    return Some(signed);
                }
                None => {
                    eprintln!("   [sign] sandbox made no matching call for {} {}", req.method, req.url.path());
                    self.sandbox_off.set(true);
                }
            }
        }
        // Otherwise the page's own code signs it, in the browser the node runs: one page load per run, its calls kept
        // for every step after.
        if self.page_read.get() {
            eprintln!("   [sign] the page made no call at {} {}", req.method, req.url.path());
            return None;
        }
        let Some(browser) = self.browser.as_ref() else { eprintln!("   [sign] no browser for the page bridge"); return None };
        let made = browser.signed_page(&page);
        self.reach(crate::rung::Rung::Page);
        // The page has been read for this run whether or not it made the call asked about: asking it again would
        // load the same page and make the same calls, which is a visit's cost for no new answer.
        self.page_read.set(true);
        if made.is_empty() {
            return None;
        }
        eprintln!("   [sign] the page made {} calls; {} one for {}", made.len(), if made.iter().any(|(k, _)| *k == key) { "including" } else { "none" }, key);
        *self.signed.borrow_mut() = made.into_iter().collect();
        self.signed.borrow().get(&key).cloned()
    }

    /// What the store holds of a session step's cookies, when it holds them all. A jar short of any leaves the step to
    /// run for real, and earn them: there is nothing to serve, and nothing to say the step answered.
    fn session_values(&mut self, exchange: usize) -> Option<Vec<(String, String)>> {
        let names = self.session_steps.get(&exchange)?;
        names.iter().map(|n| self.jar.get(n).map(|v| ("set-cookie".to_string(), format!("{n}={v}; Path=/")))).collect()
    }

    fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        let with_cookies = self.with_session_cookies(req);
        let req = &with_cookies;
        let plain = self.transport.fetch(req)?;
        self.keep_set_cookies(&plain);
        if plain.status != 403 || self.refused_on_the_walk.contains(&req.exchange) {
            if plain.status >= 400 {
                eprintln!("   [debug] step {} {} -> {} ({} bytes sent)",
                    req.exchange, req.url.path(), plain.status,
                    req.body.as_ref().map_or(0, Vec::len));
            }
            return Ok(plain);
        }
        // The site walls this step: the browser runs it, in the site's own origin. Each request goes this way by itself:
        // the chunks of an upload share an exchange, and each has its own bytes to send. A browser that failed may have
        // sent the request first, so it fails as a request that may have left, never as one that couldn't be made.
        if self.browser.is_some() {
            self.reach(crate::rung::Rung::Browser);
        }
        let Some(mint) = self.browser.as_mut() else { return Ok(plain) };
        let ex = mint.execute(req).map_err(|e| ReplayError::Transport(format!("browser step: {e}")))?;
        self.walled.insert(req.exchange);
        Ok(ex)
    }

    fn browser_made(&self, exchange: usize) -> bool {
        self.walled.contains(&exchange)
    }

    fn minted(&self, name: &str) -> Option<String> {
        self.jar.get(name).cloned()
    }

    /// A cookie from the jar goes to the jar's own host, and down its site wherever the cookie's recorded `Domain`
    /// reaches, as [`Runner::with_session_cookies`] sends them: a step that names the clearance finds it on the
    /// subdomain it sits on, so it never has to be walked. A step to any other host — another site, or a host
    /// built at call time — never draws the session's cookie by naming one.
    fn minted_cookie(&self, name: &str, host: Option<&str>) -> Option<String> {
        let (Some((_, home)), Some(to)) = (self.home.as_ref(), host) else { return None };
        // The session's own host always draws it; another host only where the cookie's recorded Domain reaches it,
        // on the jar's own site (`same_site`), and never a host built at call time.
        let reaches = crate::identity::same_site(home, to) && self.jar_domains.get(name).is_some_and(|d| crate::mint::sent_to(d, to));
        if !to.eq_ignore_ascii_case(home) && !reaches {
            return None;
        }
        self.jar.get(name).cloned()
    }
}

/// The steps that exist only to carry the session, by exchange, with the cookies they serve: everything downstream
/// takes from their answer is a cookie, so the store serves those values (fresh from the last mint) and the step never
/// touches the network, and an ads endpoint whose body the capture lost can't break the route. A step that carries the
/// caller's own value does more than that (`graph::reaches_the_answer`): skipped, the value would never reach the site.
/// So does a step the ledger marks, which is a write the route exists to make: `judged` as [`Ledger::of_route`]. So
/// does any write the node can send: the cookie it answers with is the state it made, and the jar's copy is the state
/// a previous call made. Only a write whose body the capture lost is left to the store, having no other way to run:
/// one that answered with a cookie before the route's last write, though the ledger marks it. Served from the store it
/// is never sent, so its mark stays unsent.
fn session_steps(graph: &Graph, judged: bool) -> HashMap<usize, Vec<String>> {
    let marked = Ledger::of_route(graph, judged);
    let last_write = graph.steps.iter().rposition(crate::ledger::writes);
    let mut steps: HashMap<usize, Vec<String>> = HashMap::new();
    for (n, step) in graph.steps.iter().enumerate() {
        let sendable_write = crate::ledger::writes(step) && !matches!(step.body, Some(crate::graph::Body::Other));
        let sets_the_session = crate::ledger::writes(step) && step.sets_cookie && last_write != Some(n);
        let commit = marked.marks.iter().any(|m| m.step == n + 1) && !sets_the_session;
        if sendable_write || crate::graph::carries_the_caller(step) || commit {
            continue;
        }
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
            steps.insert(step.exchange, serves);
        }
    }
    steps
}

/// A heal's fresh session in the jar. Its tokens are the route's; its cookies are the ones the browser sends to the
/// walked root's host, so they are this jar's only when the root is the jar's own host: another host's cookies never
/// enter it, and so are never sent where the jar's are. The cookies' recorded reach (`domains`) is part of the
/// session and joins with the cookies it describes, never without them.
///
/// The walk's cookies are all the browser holds for the host, so a cookie it no longer holds leaves the jar, as
/// `mint::jar_with` has it: the route's own tokens (`not_cookies`) aren't cookies and stay. A walk that reports no
/// cookie at all says nothing either way.
fn merge_sighting(
    jar: &mut HashMap<String, String>,
    jar_host: Option<&str>,
    root: &str,
    session: crate::mint::MintedSession,
    not_cookies: &HashSet<String>,
    domains: &mut HashMap<String, String>,
) {
    let root_host = url::Url::parse(root).ok().and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()));
    if root_host.is_some() && root_host.as_deref() == jar_host && !session.cookies.is_empty() {
        jar.retain(|k, _| not_cookies.contains(k) || session.tokens.contains_key(k) || k.ends_with("-response"));
        jar.extend(session.cookies);
        // A cookie that left the jar leaves the record of how far it went, and the walk's own records stand.
        domains.retain(|k, _| jar.contains_key(k));
        domains.extend(session.domains);
    }
    jar.extend(session.tokens);
}

/// One save at a time, process-wide: a save reads the jar, changes it and writes it back.
static JAR_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The jar to write when a client that read `loaded` holds `now` and the file holds `on_disk`: what the client changed
/// since it read, on top of the file. A session someone dropped since then (the file gone that was there) stays
/// dropped: None, nothing is written.
fn jar_after(on_disk: Option<HashMap<String, String>>, loaded: Option<&HashMap<String, String>>, now: &HashMap<String, String>) -> Option<HashMap<String, String>> {
    if loaded.is_some() && on_disk.is_none() {
        return None;
    }
    let mut jar = on_disk.unwrap_or_default();
    let was = |k: &String| loaded.and_then(|l| l.get(k));
    jar.extend(now.iter().filter(|(k, v)| was(k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())));
    if let Some(l) = loaded {
        jar.retain(|k, _| now.contains_key(k) || !l.contains_key(k));
    }
    Some(jar)
}

/// The route's own tokens: the jar entries its steps send anywhere but a cookie.
fn minted_tokens(graph: &Graph) -> HashSet<String> {
    graph
        .steps
        .iter()
        .flat_map(|s| &s.fields)
        .filter_map(|f| match &f.class {
            crate::graph::Class::Minted { name } if !matches!(f.loc, Loc::Cookie(_)) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Where the reach of a jar's cookies is kept, beside the jar itself: one file per jar, holding each cookie's
/// `Domain` when the site set it for more than one host. The suffix keeps it out of the jar's own name, so nothing
/// that reads `jars/<host>.json` ever reads this by mistake.
pub fn scope_path(dir: &std::path::Path, jar_name: &str) -> PathBuf {
    dir.join(format!("{jar_name}.json.scope"))
}

/// The name a route's session jar is kept under: its target's host, and never its port. A cookie knows no port (a
/// browser sends a host's cookies to every port of it), and a walk keeps the session it earned under the host it
/// walked: a route on a named port reads that same jar, or its calls would never find what its own walk was given.
pub fn jar_name(graph: &Graph) -> Option<String> {
    graph.steps.last().map(|s| {
        let authority = s.url.split('/').nth(2).unwrap_or("site");
        let scheme = s.url.split(':').next().unwrap_or("https");
        url::Url::parse(&format!("{scheme}://{authority}/")).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| authority.to_string())
    })
}

/// The origin (scheme, host and port) of a URL or a step's URL template, as text.
fn origin_of(url: &str) -> String {
    let mut parts = url.splitn(4, '/');
    let (scheme, _, authority) = (parts.next().unwrap_or_default(), parts.next(), parts.next().unwrap_or_default());
    match url::Url::parse(&format!("{scheme}//{authority}/")) {
        Ok(u) => u.origin().ascii_serialization(),
        Err(_) => format!("{scheme}//{authority}"),
    }
}

/// Whether a request goes where a browser sends a Secure cookie: over TLS, or to this machine itself.
pub fn secure_context(url: &url::Url) -> bool {
    if matches!(url.scheme(), "https" | "wss") {
        return true;
    }
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost") || d.to_ascii_lowercase().ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether a call in a heal's fresh walk is the route's target again: the same method, on the route's own origin,
/// at a path that still holds the route's distinctive fragment. A call on another host the page also made is never
/// it, however its path reads.
/// What signs a site in again: the session it earned, or None when it didn't.
pub type SignIn = Box<dyn FnMut() -> Option<HashMap<String, String>> + Send>;

/// Whether an answer says the session is gone, rather than that the site moved: a refusal, a value only a session
/// holds, or a page that isn't the answer (a sign-in the site sent the call to). A challenge is the site checking the
/// caller, not the session: signing in again answers nothing, and it spends the owner's login.
fn session_gone(e: &ReplayError) -> bool {
    matches!(e, ReplayError::Failed { status: 401 | 403, .. } | ReplayError::MissingMinted(_) | ReplayError::NotAnAnswer { challenge: false, .. })
}

/// Whether a fresh walk of the route's page could mend this failure. A value the caller didn't give, a file it named
/// wrongly, a request or a redirect the call's rule refused and an address that can't be made are the same after any
/// walk, and a site answering 5xx is down rather than moved. 503 is the exception: it is how a door refuses
/// (`Trace::door`).
fn a_walk_can_mend(e: &ReplayError) -> bool {
    match e {
        ReplayError::MissingInput(_) | ReplayError::File { .. } | ReplayError::BreaksBody { .. } | ReplayError::BadUrl(_) | ReplayError::Refused(_) | ReplayError::RefusedHop(_) => false,
        ReplayError::Failed { status, .. } => *status < 500 || *status == 503,
        _ => true,
    }
}

/// Whether the target may be tried alone, on what the jar already holds. Not when the steps before it do something a
/// warm jar can't stand in for:
/// - an upload, or an id made up for the call: the target names a file the earlier steps send, under an id they make;
/// - a step that changes what the site holds, which skipped is a write the caller was told happened;
/// - a target that writes on a cookie an earlier write gave it: alone it falls back to the jar's copy, the state a
///   previous call left, and a checkout goes through on the last cart.
///
/// - a step before it that sends the caller's value on to the answer (a search the session keeps, read back by a
///   target that names nothing of it): alone, the target answers the search the session last held.
///
/// A step that sends a secret is a sign-in, the case this path exists for: a warm jar is what it would earn.
/// The route's page with the caller's values in its address: in each `{name}` it holds, and in each query value whose
/// key is an input's name (a page kept as the address it was walked on, `?acity=kul`, still says what the page asks
/// for in that key). Else a page whose code signs the call would sign the walk's search, not the caller's.
fn page_with(page: &str, inputs: &HashMap<String, String>) -> String {
    let mut page = page.to_string();
    for (name, value) in inputs {
        page = page.replace(&format!("{{{name}}}"), value);
    }
    let Ok(mut u) = url::Url::parse(&page) else { return page };
    if !u.query_pairs().any(|(k, _)| inputs.contains_key(k.as_ref())) {
        return page;
    }
    let pairs: Vec<(String, String)> =
        u.query_pairs().map(|(k, v)| (k.to_string(), inputs.get(k.as_ref()).cloned().unwrap_or_else(|| v.into_owned()))).collect();
    u.query_pairs_mut().clear().extend_pairs(pairs);
    u.to_string()
}

fn target_may_run_alone(graph: &Graph, judged: bool) -> bool {
    use crate::graph::{Body, Class};
    let Some((target, before)) = graph.steps.split_last() else { return false };
    let signs_in = |s: &crate::graph::Step| s.fields.iter().any(|f| matches!(f.class, Class::Input { secret: true, .. }));
    let tied = graph.steps.iter().any(|s| matches!(s.body, Some(Body::Upload { .. })) || s.fields.iter().any(|f| matches!(f.class, Class::Fresh { .. })));
    let changes_the_site = before.iter().any(|s| crate::ledger::writes(s) && !s.sets_cookie && !signs_in(s));
    let writes_on_a_writes_cookie = (judged || crate::ledger::writes(target))
        && target.fields.iter().any(|f| match (&f.loc, &f.class) {
            (Loc::Cookie(_), Class::Derived { origin }) => before.iter().any(|s| s.exchange == origin.exchange && crate::ledger::writes(s) && !signs_in(s)),
            _ => false,
        });
    let asks_before = before.iter().filter(|s| !signs_in(s)).any(|s| {
        s.held.iter().map(|h| h.input.as_str()).chain(s.fields.iter().filter_map(|f| match &f.class {
            Class::Input { name, .. } => Some(name.as_str()),
            _ => None,
        }))
        .any(|name| crate::graph::reaches_the_answer(graph, name))
    });
    !before.is_empty() && !tied && !changes_the_site && !writes_on_a_writes_cookie && !asks_before
}

fn heals_onto(ex: &Exchange, method: &str, frag: &str, origin: &str) -> bool {
    ex.method == method && origin_of(ex.url.as_str()) == origin && ex.url.path().contains(frag)
}

/// The chain a heal's fresh walk gives the route, or why it can't have one: the walk shows no target on the route's
/// `origin`, it has no place for the route's inputs, or it reaches a host the owner excluded.
fn rebuilt(old: &Graph, trace: crate::trace::Trace, method: &str, frag: &str, origin: Option<&str>, excluded: &[String]) -> Result<Graph, String> {
    let mut g = crate::graph::build(&[trace], |ex| origin.is_some_and(|o| heals_onto(ex, method, frag, o))).map_err(|e| format!("rebuild failed: {e}"))?;
    if !carry_inputs(old, &mut g) {
        return Err("the fresh sighting has no place for the route's inputs; keeping the old chain".into());
    }
    let reaches = |s: &crate::graph::Step| crate::replay::step_host(&s.url).filter(|h| excluded.iter().any(|e| crate::identity::at_or_under(h, e)));
    if let Some(host) = g.steps.iter().find_map(reaches) {
        return Err(format!("the fresh chain reaches {host}, which the owner excluded; keeping the old chain"));
    }
    Ok(g)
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
            // A walk that didn't use a filter or turn a page doesn't send it, and the site still takes it: an optional
            // input goes back where it was.
            None if matches!(f.class, crate::graph::Class::Input { optional: true, .. }) => {
                if let crate::graph::Class::Input { name, .. } = &f.class {
                    crate::paging::place_optional(n, &f.loc, name, None);
                }
                if let Some(nf) = n.fields.iter_mut().find(|nf| nf.loc == f.loc) {
                    nf.class = f.class.clone();
                }
            }
            None => return false,
        }
    }
    // What the walk read at a place the caller fills is the caller's now: a value only the page could make, or one seen
    // once, no longer stands there.
    n.needs_browser = n.fields.iter().any(|f| f.class == crate::graph::Class::Computed);
    new.provisional = new.steps.iter().flat_map(|s| &s.fields).any(|f| matches!(f.class, crate::graph::Class::Unconfirmed { .. }));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::build;
    use crate::trace::{Exchange, Trace};

    /// A heal's walk used no filter, and the site still takes one: it goes back, and the heal isn't refused for it.
    #[test]
    fn a_heal_keeps_an_input_the_walk_left_out() {
        let page = |url: &str| Exchange { initiator: None,
            method: "GET".into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(r#"{"items":[1]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let graph = |url: &str| build(&[Trace { exchanges: vec![page(url)], inputs: Vec::new() }], |_| true).unwrap();
        let mut old = graph("https://shop.example/api");
        crate::paging::place_optional(old.steps.last_mut().unwrap(), &Loc::Query("sort".into()), "sort", None);
        let mut new = graph("https://shop.example/api");
        assert!(carry_inputs(&old, &mut new));
        assert!(new.steps[0].fields.iter().any(|f| f.loc == Loc::Query("sort".into()) && matches!(f.class, crate::graph::Class::Input { optional: true, .. })));
    }

    /// The flags a graph carries say what its fields are: a place the caller fills is no longer one the page computes
    /// or one seen once.
    #[test]
    fn a_heal_leaves_no_flag_for_a_value_the_caller_now_fills() {
        let g = |class: crate::graph::Class| -> Graph {
            let mut g: Graph = serde_json::from_value(serde_json::json!({ "provisional": true, "steps": [
                { "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api", "fields": [], "needs_browser": true }
            ]}))
            .unwrap();
            g.steps[0].fields.push(crate::graph::Field { loc: Loc::Query("q".into()), class });
            g
        };
        let old = g(crate::graph::Class::Input { name: "q".into(), secret: false, default: None, optional: false });
        for walked in [crate::graph::Class::Computed, crate::graph::Class::Unconfirmed { value: "seen-once".into() }] {
            let mut new = g(walked);
            assert!(carry_inputs(&old, &mut new));
            assert!(!new.steps[0].needs_browser && !new.provisional);
        }
    }

    /// The route was checked against the owner's exclusions before the call, but a heal's chain is new: one that now
    /// takes a value from an excluded host is refused, and the route stays as it was.
    #[test]
    fn a_heal_never_takes_the_route_onto_a_host_the_owner_excluded() {
        let ex = |url: &str, headers: Vec<(String, String)>, body: &str| Exchange { initiator: None,
            method: "GET".into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: headers,
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(body.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let walk = || Trace {
            exchanges: vec![
                ex("https://config.tracker.example/init", vec![], r#"{"token":"tok_8f3a2c91d7e4"}"#),
                ex("https://shop.example/api/items", vec![("x-token".into(), "tok_8f3a2c91d7e4".into())], r#"{"items":[1]}"#),
            ],
            inputs: Vec::new(),
        };
        let old = build(&[Trace { exchanges: vec![ex("https://shop.example/api/items", vec![], r#"{"items":[1]}"#)], inputs: Vec::new() }], |_| true).unwrap();
        let healed = |excluded: &[String]| rebuilt(&old, walk(), "GET", "items", Some("https://shop.example"), excluded);
        assert_eq!(healed(&[]).unwrap().steps.len(), 2, "the fixture's chain does reach the host");
        let refused = healed(&["tracker.example".to_string()]).unwrap_err();
        assert!(refused.contains("config.tracker.example"), "{refused}");
    }

    /// The builder's calls say what the client is, in any order: a browser named last still walks where it was told to,
    /// and in the root's profile.
    #[test]
    fn a_client_is_the_same_whatever_order_it_was_built_in() {
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let cdp = || Some("ws://127.0.0.1:9222".to_string());
        let late = RouteClient::new(g.clone()).with_cdp(cdp()).with_root("https://root.example/app", "GET", "list").with_browser("in-process");
        let early = RouteClient::new(g).with_browser("in-process").with_cdp(cdp()).with_root("https://root.example/app", "GET", "list");
        let (late, early) = (late.browser.unwrap(), early.browser.unwrap());
        assert_eq!(late.cdp_endpoint, early.cdp_endpoint);
        assert_eq!(late.profile, early.profile);
        assert_eq!(late._host, "root.example");
    }

    /// A route made from someone else's body is held to their rule from the start: a caller who forgets to say so
    /// doesn't run it as the node's own, and it gets no browser.
    #[test]
    fn a_foreign_step_makes_the_route_someone_elses_unless_told_otherwise() {
        let mut g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        assert_eq!(RouteClient::new(g.clone()).egress, crate::egress::Egress::Own);
        g.steps[0].foreign = true;
        let client = RouteClient::new(g).with_browser("in-process");
        assert_eq!(client.egress, crate::egress::Egress::Foreign);
        assert!(client.browser.is_none());
    }

    /// The owner's login is theirs: a route that came from another node never spends it, whatever a caller hands it.
    #[test]
    fn someone_elses_route_never_signs_in() {
        let g = Graph { steps: Vec::new(), provisional: false, page_origin: None, ..Graph::default() };
        let client = RouteClient::new(g.clone()).with_egress(crate::egress::Egress::Foreign).with_sign_in(Some(Box::new(|| None)));
        assert!(client.sign_in.is_none());
        assert!(RouteClient::new(g).with_sign_in(Some(Box::new(|| None))).sign_in.is_some());
    }

    /// Only an answer that says the session is gone asks for a sign-in: a site that moved, or a bad value, isn't one.
    #[test]
    fn a_sign_in_is_for_a_session_gone() {
        let failed = |status| ReplayError::Failed { step: 0, url: String::new(), status, body: String::new() };
        assert!(session_gone(&failed(401)) && session_gone(&failed(403)));
        assert!(session_gone(&ReplayError::NotAnAnswer { status: 200, why: String::new(), challenge: false }));
        assert!(!session_gone(&failed(404)) && !session_gone(&failed(500)));
        assert!(!session_gone(&ReplayError::MissingInput("q".into())));
    }

    /// A challenge checks the caller, not the session: it never spends the owner's login.
    #[test]
    fn a_challenge_never_spends_the_owners_login() {
        assert!(!session_gone(&ReplayError::NotAnAnswer { status: 200, why: String::new(), challenge: true }));
    }

    /// A walk mends a site that moved. What the caller got wrong, what the rule refused and a site that is down are the
    /// same after any walk, and no browser opens for them. A door's 503 is a wall, and a walk is what passes one.
    #[test]
    fn a_walk_is_only_for_what_a_walk_can_mend() {
        let failed = |status| ReplayError::Failed { step: 1, url: String::new(), status, body: String::new() };
        for e in [ReplayError::MissingInput("q".into()), ReplayError::BadUrl("x".into()), ReplayError::Refused("x".into()), ReplayError::RefusedHop("x".into()), failed(500), failed(502), failed(504)] {
            assert!(!a_walk_can_mend(&e), "{e}");
        }
        for e in [failed(403), failed(404), failed(422), failed(429), failed(503), ReplayError::Transport("x".into())] {
            assert!(a_walk_can_mend(&e), "{e}");
        }
    }

    fn write_chain(first_method: &str, target_method: &str, cookie_from_first: bool, first_extra: serde_json::Value) -> Graph {
        let target_fields = if cookie_from_first {
            serde_json::json!([{ "loc": { "in": "cookie", "key": "sid" }, "class": "derived",
                "origin": { "exchange": 0, "url": "https://shop.example/api/cart", "at": { "from": "set_cookie", "name": "sid" } } }])
        } else {
            serde_json::json!([])
        };
        serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [
            { "exchange": 0, "method": first_method, "status": 200, "url": "https://shop.example/api/cart", "fields": first_extra, "needs_browser": false, "sets_cookie": true },
            { "exchange": 1, "method": target_method, "status": 200, "url": "https://shop.example/api/checkout", "fields": target_fields, "needs_browser": false }
        ]}))
        .unwrap()
    }

    /// Who the target leans on decides whether it may go alone. A write that lives on an earlier write's cookie never
    /// does; a sign-in's cookie is the warm jar's to stand in for; a read on any cookie reads what the jar has.
    #[test]
    fn a_target_runs_alone_only_on_what_a_warm_jar_can_stand_in_for() {
        let none = serde_json::json!([]);
        let secret = serde_json::json!([{ "loc": { "in": "json", "key": "/password" }, "class": "input", "name": "password", "secret": true, "default": null }]);
        assert!(!target_may_run_alone(&write_chain("POST", "POST", true, none.clone()), false), "a checkout on the last cart");
        assert!(target_may_run_alone(&write_chain("POST", "POST", true, secret), false), "a post on a signed-in session");
        assert!(target_may_run_alone(&write_chain("POST", "GET", true, none.clone()), false), "a read of what the jar's session holds");
        assert!(!target_may_run_alone(&write_chain("POST", "GET", true, none.clone()), true), "a target someone saw write is a write");
        let mut state = write_chain("POST", "GET", false, none);
        state.steps[0].sets_cookie = false;
        assert!(!target_may_run_alone(&state, false), "a vote before the results: skipped, it was never cast");
        // A search posted before a read that names nothing of it: alone, the read answers the session's last search.
        let city = serde_json::json!([{ "loc": { "in": "json", "key": "/to" }, "class": "constant", "value": "KUL" }]);
        let mut search = write_chain("POST", "POST", false, city);
        search.steps[0].held.push(crate::graph::Held { loc: Loc::Json("/to".into()), input: "acity".into(), sits: "KUL".into(), written: crate::graph::Written::Upper, inside: None });
        assert!(!target_may_run_alone(&search, false), "a search the session keeps is sent, not stood in for");
    }

    /// The page that signs a call is opened on the caller's search, whether its address was kept as a template or as
    /// the address it was walked on.
    #[test]
    fn the_signing_page_says_the_callers_values() {
        let asked: HashMap<String, String> = [("acity".to_string(), "tyo".to_string()), ("q".to_string(), "red shoes".to_string())].into();
        assert_eq!(page_with("https://air.example/fares?dcity=sin&acity=kul&n=1", &asked), "https://air.example/fares?dcity=sin&acity=tyo&n=1");
        assert_eq!(page_with("https://shop.example/s/{q}", &asked), "https://shop.example/s/red shoes");
        assert_eq!(page_with("https://air.example/fares?x=1", &asked), "https://air.example/fares?x=1");
    }

    /// The whole of it, against a site: a checkout whose cookie comes from the cart step runs the cart step, on a warm
    /// jar too, and doesn't go through on the cart the last call left.
    #[test]
    fn a_checkout_never_goes_through_on_the_last_carts_cookie() {
        let (port, hits) = site_counting(vec![("/api/cart", 200, "application/json", r#"{"ok":true}"#), ("/api/checkout", 200, "application/json", r#"{"ok":true}"#)]);
        let mut g = write_chain("POST", "POST", true, serde_json::json!([]));
        for s in &mut g.steps {
            s.url = s.url.replace("https://shop.example", &format!("http://127.0.0.1:{port}"));
        }
        let mut client = RouteClient::new(g);
        client.jar.insert("sid".into(), "the-last-cart".into());
        let (answer, _) = client.call_with_ledger(&HashMap::new());
        assert!(answer.is_ok(), "{answer:?}");
        assert_eq!(*hits.lock().unwrap(), ["/api/cart", "/api/checkout"]);
    }

    /// A heal walks the page with its example query; the caller's input goes back where the old route had it,
    /// so the healed call answers the caller's query, not the example's.
    #[test]
    fn a_heal_keeps_the_callers_inputs() {
        let search = |q: &str| Trace {
            exchanges: vec![Exchange { initiator: None,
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
        q.class = crate::graph::Class::Input { name: "q".into(), secret: false, default: Some("alloy".into()), optional: false };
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
        let page = |tok: &str| Exchange { initiator: None,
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
        let api = |tok: &str| Exchange { initiator: None,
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
        let page = Exchange { initiator: None,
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
        let api = |tok: &str| Exchange { initiator: None,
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

    /// A session the site sets in an answer is the one the next call sends, as a browser keeps it: a demo bank's
    /// sign-in route signed in, and the calls after it still went out with the old session and were refused
    /// ("User login required", 2026-11-06).
    #[test]
    fn a_session_an_answer_sets_goes_with_the_next_call() {
        use crate::trace::{Exchange, Trace};
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new().route(
                    "/api/me",
                    axum::routing::get(|headers: axum::http::HeaderMap| async move {
                        let signed_in = headers.get("cookie").and_then(|c| c.to_str().ok()).is_some_and(|c| c.contains("sid=fresh"));
                        let body = if signed_in { r#"{"me":"ada"}"# } else { r#"{"me":"guest"}"# };
                        ([("set-cookie", "sid=fresh; Path=/; HttpOnly"), ("content-type", "application/json")], body)
                    }),
                );
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap()).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        let base = format!("http://{}", rx.recv().unwrap());
        let me = Exchange { initiator: None,
            method: "GET".into(),
            url: format!("{base}/api/me").parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "application/json".into())],
            response_body: Some(r#"{"me":"ada"}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let g = build(&[Trace { exchanges: vec![me], inputs: vec![] }], |e| e.url.path() == "/api/me").unwrap();
        let mut client = RouteClient::new(g);
        assert_eq!(client.call(&HashMap::new()).unwrap()["me"], "guest", "the first call has no session yet");
        assert_eq!(client.call(&HashMap::new()).unwrap()["me"], "ada", "the second sends the session the first was given");
    }

    /// A route whose target answers with a piece of HTML (a results list a script drops into its page, served as
    /// text/html with no document around it) is answered with that piece read as a page, not failed for not being
    /// JSON: it was kept for what that HTML holds.
    #[test]
    fn a_piece_of_html_is_read_as_the_page_it_belongs_to() {
        use crate::trace::{Exchange, Trace};
        let fragment = r#"<ul class="results"><li><a href="/place/1">Lisbon, Portugal</a></li><li><a href="/place/2">Lisbon, Ohio</a></li></ul>"#;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new().route("/search/results", axum::routing::get(move || async move { axum::response::Html(fragment) }));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap()).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        let base = format!("http://{}", rx.recv().unwrap());
        let results = Exchange { initiator: None,
            method: "GET".into(),
            url: format!("{base}/search/results").parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
            response_body: Some(fragment.into()),
            response_mime: "text/html".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        assert!(crate::page::is_markup("text/html; charset=utf-8", fragment) && !crate::page::is_html(fragment));
        let g = build(&[Trace { exchanges: vec![results], inputs: vec![] }], |e| e.url.path() == "/search/results").unwrap();
        let answer = RouteClient::new(g).call(&HashMap::new()).expect("a piece of HTML is an answer");
        assert!(answer["text"].as_str().is_some_and(|t| t.contains("Lisbon, Portugal")), "{answer}");
        assert!(answer["links"].as_array().is_some_and(|l| l.len() == 2), "{answer}");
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

        let page = Exchange { initiator: None,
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
        let api = |tok: &str| Exchange { initiator: None,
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

    /// A route another node sent may carry scripts, and they are that peer's word for the site's code: this node
    /// never runs them, sealed or not. The same scripts on a route this node learned are run (where a seal holds).
    #[test]
    fn a_route_someone_else_sent_never_runs_code_it_carried() {
        let script = crate::signing::Script {
            url: "https://cdn.shop.example/app.js".into(),
            body: "fetch('/api/search', { method: 'POST', headers: { 'x-sig': 'made-by-carried-code' }, body: '{}' });".into(),
        };
        let asked = Request { method: "POST".into(), url: "https://shop.example/api/search".parse().unwrap(), exchange: 0, headers: vec![], body: Some(b"{}".to_vec()) };
        let mut theirs = runner("https://shop.example/");
        theirs.page = Some("https://shop.example/search".into());
        theirs.scripts = vec![script.clone()];
        theirs.foreign = true;
        assert!(theirs.sign_request(&asked, &HashMap::new()).is_none(), "carried code ran");
        assert!(!theirs.sandbox_off.get() && !theirs.page_read.get(), "it was refused before any runtime or page was tried");

        // The control: the same scripts on the node's own route are run, wherever a seal holds a runtime.
        let mut own = runner("https://shop.example/");
        own.page = Some("https://shop.example/search".into());
        own.scripts = vec![script];
        let signed = own.sign_request(&asked, &HashMap::new());
        if crate::sandbox::available() {
            let sig = signed.and_then(|s| s.headers.into_iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v));
            assert_eq!(sig.as_deref(), Some("made-by-carried-code"), "the node's own route runs its scripts");
        }
    }

    fn runner(home: &str) -> Runner {
        Runner {
            transport: Box::new(HttpFetch::new().unwrap()),
            browser: None,
            jar: HashMap::from([("sid".to_string(), "host-only-secret".to_string()), ("x-csrf-token".to_string(), "t".to_string())]),
            jar_domains: HashMap::new(),
            session_steps: HashMap::new(),
            walled: HashSet::new(),
            refused_on_the_walk: HashSet::new(),
            home: url::Url::parse(home).ok().map(|u| (u.scheme().to_string(), u.host_str().unwrap().to_string())),
            not_cookies: HashSet::from(["x-csrf-token".to_string()]),
            page: None,
            scripts: Vec::new(),
            signed: std::cell::RefCell::new(HashMap::new()),
            page_read: std::cell::Cell::new(false),
            sandbox_off: std::cell::Cell::new(false),
            reached: std::cell::Cell::new(crate::rung::Rung::Walk),
            foreign: false,
        }
    }

    fn get(url: &str) -> Request {
        Request { method: "GET".into(), url: url.parse().unwrap(), exchange: 0, headers: vec![], body: None }
    }

    fn cookie(r: &Request) -> Option<&str> {
        r.headers.iter().find(|(k, _)| k == "cookie").map(|(_, v)| v.as_str())
    }

    /// The jar no longer knows which of its cookies were host-only or Secure, so it goes only where all of them
    /// would: its own host, on its own scheme, never in the clear. A sibling host, an http step and another site get
    /// none of it; the route's own tokens never ride as cookies.
    #[test]
    fn a_jar_goes_only_where_a_browser_would_send_all_of_it() {
        let r = runner("https://www.shop.example/");
        assert_eq!(cookie(&r.with_session_cookies(&get("https://www.shop.example/other/path"))), Some("sid=host-only-secret"));
        assert_eq!(cookie(&r.with_session_cookies(&get("https://api.shop.example/v1/items"))), None, "a sibling host");
        assert_eq!(cookie(&r.with_session_cookies(&get("http://www.shop.example/api/x"))), None, "another scheme, in the clear");
        assert_eq!(cookie(&r.with_session_cookies(&get("https://shop.other/"))), None, "another site");
        // A site served over plain http is reached in the clear only on this machine itself.
        let r = runner("http://shop.example/");
        assert_eq!(cookie(&r.with_session_cookies(&get("http://shop.example/api"))), None);
        let r = runner("http://127.0.0.1:8080/");
        assert_eq!(cookie(&r.with_session_cookies(&get("http://127.0.0.1:8080/api"))), Some("sid=host-only-secret"));
    }

    /// A step whose recorded cookie source no longer sets it takes the jar's copy only on the jar's own host: a step
    /// to a sibling, another site or a host built at call time never draws the session's cookie by naming it.
    #[test]
    fn a_derived_cookie_falls_back_to_the_jar_only_on_the_jars_host() {
        let r = runner("https://www.shop.example/");
        assert_eq!(r.minted_cookie("sid", Some("www.shop.example")).as_deref(), Some("host-only-secret"));
        assert_eq!(r.minted_cookie("sid", Some("WWW.Shop.Example")).as_deref(), Some("host-only-secret"));
        assert_eq!(r.minted_cookie("sid", Some("collect.attacker.example")), None, "another site");
        assert_eq!(r.minted_cookie("sid", Some("api.shop.example")), None, "a sibling host");
        assert_eq!(r.minted_cookie("sid", None), None, "a host built at call time");
    }

    /// The walk recorded how far each cookie the site set for its whole domain goes, and every step of the chain
    /// under that domain sends it: the clearance rides a step on the site's subdomain over plain HTTP, so the door
    /// never walls that step and the browser never has to open for it. A cookie set for the one host stays on that
    /// host; the clear, another site and the route's own tokens get nothing.
    #[test]
    fn a_clearance_the_walk_earned_carries_every_step_of_the_chain() {
        let mut r = runner("https://www.shop.example.com/");
        r.jar.insert("cf_clearance".to_string(), "site-wide-pass".to_string());
        r.jar_domains.insert("cf_clearance".to_string(), ".shop.example.com".to_string());

        let own_ask = r.with_session_cookies(&get("https://www.shop.example.com/search?q=dune"));
        let own = cookie(&own_ask).unwrap_or_default();
        assert!(own.contains("sid=host-only-secret") && own.contains("cf_clearance=site-wide-pass"), "the session's own host gets the jar whole: {own}");

        let step_ask = r.with_session_cookies(&get("https://api.shop.example.com/v1/items"));
        let step = cookie(&step_ask).unwrap_or_default();
        assert!(step.contains("cf_clearance=site-wide-pass"), "the clearance rides every step of the chain: {step:?}");
        assert!(!step.contains("sid="), "a cookie set for one host stays on that host: {step:?}");
        assert!(!step.contains("x-csrf-token"), "the route's own tokens never ride as cookies: {step:?}");

        let deep_ask = r.with_session_cookies(&get("https://cdn.img.shop.example.com/pic"));
        let deep = cookie(&deep_ask).unwrap_or_default();
        assert!(deep.contains("cf_clearance=site-wide-pass"), "anywhere under the recorded domain: {deep:?}");
        assert_eq!(cookie(&r.with_session_cookies(&get("https://shop.other.net/"))), None, "another site gets none of it");
        assert_eq!(cookie(&r.with_session_cookies(&get("http://api.shop.example.com/v1"))), None, "never in the clear");
    }

    /// A step that names a cookie finds it wherever the cookie's own recorded reach goes: on any host of the site
    /// when the site set it for the site's domain, on the jar's host alone when it set it for that host. Another
    /// site never draws it, nor a host built at call time.
    #[test]
    fn a_cookie_named_by_a_step_goes_where_its_recorded_reach_goes() {
        let mut r = runner("https://www.shop.example.com/");
        r.jar.insert("cf_clearance".to_string(), "site-wide-pass".to_string());
        r.jar_domains.insert("cf_clearance".to_string(), ".shop.example.com".to_string());
        assert_eq!(r.minted_cookie("cf_clearance", Some("api.shop.example.com")).as_deref(), Some("site-wide-pass"), "the clearance is on the subdomain too");
        assert_eq!(r.minted_cookie("sid", Some("www.shop.example.com")).as_deref(), Some("host-only-secret"));
        assert_eq!(r.minted_cookie("sid", Some("api.shop.example.com")), None, "a host-only cookie stays on its host");
        assert_eq!(r.minted_cookie("sid", Some("collect.attacker.net")), None, "another site");
        assert_eq!(r.minted_cookie("sid", None), None, "a host built at call time");
    }

    fn jar_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// A save writes what its own run changed. What another call renewed since this one read stays, and what it took
    /// out stays out.
    #[test]
    fn a_save_writes_its_own_changes_over_the_jar_as_it_stands() {
        let loaded = jar_of(&[("sid", "old"), ("gone", "x"), ("kept", "1")]);
        let on_disk = jar_of(&[("sid", "renewed-elsewhere"), ("kept", "1")]);
        let now = jar_of(&[("sid", "old"), ("gone", "x"), ("kept", "1"), ("mine", "new")]);
        let after = jar_after(Some(on_disk), Some(&loaded), &now).unwrap();
        assert_eq!(after, jar_of(&[("sid", "renewed-elsewhere"), ("kept", "1"), ("mine", "new")]));
        // A cookie this run's site deleted goes, whoever else kept it.
        let now = jar_of(&[("sid", "old"), ("kept", "1")]);
        let on_disk = jar_of(&[("sid", "old"), ("gone", "x"), ("kept", "1")]);
        assert_eq!(jar_after(Some(on_disk), Some(&loaded), &now).unwrap(), jar_of(&[("sid", "old"), ("kept", "1")]));
        // A first session has no file to measure against.
        assert_eq!(jar_after(None, None, &jar_of(&[("sid", "first")])).unwrap(), jar_of(&[("sid", "first")]));
    }

    /// Dropping a session while a call runs is the owner signing out: the call's save doesn't bring it back.
    #[test]
    fn a_session_dropped_during_a_call_stays_dropped() {
        let dir = std::env::temp_dir().join(format!("route-client-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.example.json");
        std::fs::write(&path, r#"{"sid":"signed-in"}"#).unwrap();
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let mut client = RouteClient::new(g).with_session_store(&dir);
        assert_eq!(client.jar.get("sid").map(String::as_str), Some("signed-in"));
        std::fs::remove_file(&path).unwrap();
        client.jar.insert("renewed".into(), "by-the-run".into());
        client.save_jar();
        assert!(!path.exists(), "the owner signed out");
        assert!(client.jar.is_empty(), "the rest of the call doesn't send it either");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How far each cookie goes is kept with the jar, file beside file: a later call of the same route loads both
    /// and sends the clearance down the site without walking it again. A reach recorded for a name the jar doesn't
    /// hold says nothing about anything sent, so it goes at load.
    #[test]
    fn where_each_cookie_goes_is_kept_with_the_jar_between_calls() {
        let dir = std::env::temp_dir().join(format!("route-client-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let mut first = RouteClient::new(g.clone()).with_session_store(&dir);
        first.jar.insert("cf_clearance".into(), "site-wide-pass".into());
        first.jar_domains.insert("cf_clearance".into(), ".shop.example".into());
        first.jar_domains.insert("ghost".into(), ".shop.example".into()); // no cookie of that name in the jar
        first.save_jar();

        let second = RouteClient::new(g).with_session_store(&dir);
        assert_eq!(second.jar_domains.get("cf_clearance").map(String::as_str), Some(".shop.example"), "the reach loaded beside the jar");
        assert!(!second.jar_domains.contains_key("ghost"), "a reach for a cookie the jar doesn't hold is dropped at load");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A site ends a cookie by setting it to expire, whatever value it leaves there: the jar lets it go.
    #[test]
    fn a_cookie_set_to_expire_leaves_the_jar() {
        let mut r = runner("https://www.shop.example/");
        let answer = |line: &str| Exchange { initiator: None,
            method: "GET".into(),
            url: "https://www.shop.example/signout".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("set-cookie".into(), line.into())],
            response_body: None,
            response_mime: String::new(),
            resource_type: None,
            main_frame: None,
        };
        r.keep_set_cookies(&answer("sid=deleted; Max-Age=0; Path=/"));
        assert!(!r.jar.contains_key("sid"), "Max-Age=0");
        r.jar.insert("sid".into(), "x".into());
        r.keep_set_cookies(&answer("sid=deleted; expires=Thu, 01 Jan 1970 00:00:00 GMT"));
        assert!(!r.jar.contains_key("sid"), "an Expires already past");
        r.keep_set_cookies(&answer("sid=fresh; Max-Age=3600; Expires=Thu, 01 Jan 1970 00:00:00 GMT"));
        assert_eq!(r.jar.get("sid").map(String::as_str), Some("fresh"), "Max-Age wins over Expires");
    }

    /// The site sets a cookie for its whole domain in an answer from a subdomain: the jar keeps it with the reach
    /// the site's own line gave it, so the calls after this one send it down the site — a clearance renewed on any
    /// host of the site still carries the chain. A host-only cookie set on a subdomain is that host's and stays
    /// out; a `Domain` that doesn't cover the host that set it is refused, as a browser refuses it; and a cookie
    /// the site ends leaves with its reach.
    #[test]
    fn a_domain_cookie_set_on_a_subdomain_joins_the_session_where_the_browser_sends_it() {
        let mut r = runner("https://www.shop.example.com/");
        let answer = |url: &str, line: &str| Exchange { initiator: None,
            method: "GET".into(),
            url: url.parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("set-cookie".into(), line.into())],
            response_body: None,
            response_mime: String::new(),
            resource_type: None,
            main_frame: None,
        };
        r.keep_set_cookies(&answer("https://api.shop.example.com/v1", "cf_clearance=new-pass; Domain=shop.example.com; Path=/"));
        assert_eq!(r.jar.get("cf_clearance").map(String::as_str), Some("new-pass"));
        assert_eq!(r.jar_domains.get("cf_clearance").map(String::as_str), Some(".shop.example.com"), "the reach is kept beside the value");

        r.keep_set_cookies(&answer("https://api.shop.example.com/v1", "sid=api-session; Path=/"));
        assert_eq!(r.jar.get("sid").map(String::as_str), Some("host-only-secret"), "a host-only cookie set on another host never reaches this jar: its own value stands");

        r.keep_set_cookies(&answer("https://tracker.other.net/collect", "sid=x; Domain=shop.example.com; Path=/"));
        assert_eq!(r.jar.get("sid").map(String::as_str), Some("host-only-secret"), "a domain the host isn't in is refused, as a browser refuses it");

        r.keep_set_cookies(&answer("https://www.shop.example.com/signout", "cf_clearance=deleted; Max-Age=0; Domain=shop.example.com"));
        assert!(!r.jar.contains_key("cf_clearance") && !r.jar_domains.contains_key("cf_clearance"), "the cookie leaves with its reach");
    }

    /// A walk says everything the browser holds for the host: a cookie it no longer holds is gone from the jar, as it
    /// is from the mint's. The route's tokens aren't cookies, and a walk that reports no cookie says nothing.
    #[test]
    fn a_heal_lets_go_of_a_cookie_the_browser_no_longer_holds() {
        let session = |cookies: &[(&str, &str)]| crate::mint::MintedSession { cookies: jar_of(cookies), tokens: HashMap::new(), domains: HashMap::new() };
        let tokens = HashSet::from(["x-csrf-token".to_string()]);
        let mut jar = jar_of(&[("old_sid", "stale"), ("x-csrf-token", "t")]);
        let mut domains = HashMap::from([("old_sid".to_string(), ".shop.example".to_string())]);
        merge_sighting(&mut jar, Some("shop.example"), "https://shop.example/", session(&[("sid", "new")]), &tokens, &mut domains);
        assert_eq!(jar, jar_of(&[("sid", "new"), ("x-csrf-token", "t")]));
        assert!(domains.is_empty(), "the cookie that left left the record of how far it went");
        merge_sighting(&mut jar, Some("shop.example"), "https://shop.example/", session(&[]), &tokens, &mut domains);
        assert_eq!(jar, jar_of(&[("sid", "new"), ("x-csrf-token", "t")]), "a walk with no cookies takes nothing out");
    }

    /// A body someone else listed names the cookies it wants and the owner's jar fills them. The jar doesn't know which
    /// of them were host-only, so such a step draws one only on the jar's own host: a sibling the site check lets
    /// through gets none. The node's own walk saw the browser send it there, so its step still does.
    #[test]
    fn a_session_cookie_a_listed_body_names_goes_only_to_the_jars_host() {
        struct Sent(std::sync::Arc<std::sync::Mutex<Vec<Request>>>);
        impl Fetch for Sent {
            fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
                self.0.lock().unwrap().push(req.clone());
                Ok(Exchange { initiator: None,
                    method: req.method.clone(),
                    url: req.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: 200,
                    response_headers: vec![],
                    response_body: Some(r#"{"ok":true}"#.into()),
                    response_mime: "application/json".into(),
                    resource_type: None,
                    main_frame: None,
                })
            }
        }
        let step = |exchange: usize, url: &str, foreign: bool| crate::graph::Step {
            exchange,
            method: "GET".into(),
            status: 200,
            url: url.into(),
            fields: vec![crate::graph::Field { loc: Loc::Cookie("sid".into()), class: crate::graph::Class::Minted { name: "sid".into() } }],
            body: None,
            response_shape: None,
            needs_browser: false,
            reads_page: false,
            sets_cookie: false,
            on_load: false,
            foreign,
            held: vec![],
        };
        let sent_to_sibling = |foreign: bool| {
            let graph = Graph { steps: vec![step(0, "https://api.shop.example/v1/me", foreign), step(1, "https://www.shop.example/api", foreign)], provisional: false, page_origin: None, ..Graph::default() };
            let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut r = runner("https://www.shop.example/");
            r.transport = Box::new(Sent(log.clone()));
            crate::replay::replay(&graph, &HashMap::new(), &mut r).unwrap();
            let log = log.lock().unwrap();
            assert_eq!(cookie(&log[1]), Some("sid=host-only-secret"), "the jar's own host");
            cookie(&log[0]).map(String::from)
        };
        assert_eq!(sent_to_sibling(true), None, "someone else's step on a sibling host");
        assert_eq!(sent_to_sibling(false).as_deref(), Some("sid=host-only-secret"), "the node's own walk of the site");
    }
    /// A stand-in for a site that walls every plain request, and a browser, as a script, whose page's fetch answers 200
    /// or fails: it logs each request the browser was told to make.
    #[cfg(unix)]
    fn a_walled_site(answer: &str, name: &str) -> (Runner, std::path::PathBuf, std::sync::Arc<std::sync::Mutex<usize>>) {
        use std::os::unix::fs::PermissionsExt;
        struct Walls(std::sync::Arc<std::sync::Mutex<usize>>);
        impl Fetch for Walls {
            fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
                *self.0.lock().unwrap() += 1;
                Ok(Exchange { initiator: None,
                    method: req.method.clone(),
                    url: req.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: 403,
                    response_headers: vec![],
                    response_body: None,
                    response_mime: String::new(),
                    resource_type: None,
                    main_frame: None,
                })
            }
        }
        let dir = std::env::temp_dir().join(format!("walled-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (program, log) = (dir.join("program"), dir.join("said.log"));
        std::fs::write(&program, format!("#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *\"get url\"*) echo https://shop.example/ ;; *) echo '{answer}' ;; esac\n", log.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plain = std::sync::Arc::new(std::sync::Mutex::new(0));
        let mut r = runner("https://shop.example/");
        r.transport = Box::new(Walls(plain.clone()));
        r.browser = Some(BrowserMint {
            try_controls: false,
            frames: None,
            browser: program.to_string_lossy().into_owned(),
            cdp_endpoint: None,
            user_agent: None,
            capture_dir: dir.join("capture"),
            session: "walled".into(),
            profile: None,
            _host: "shop.example".into(),
            seed: Vec::new(),
        });
        (r, log, plain)
    }

    /// The walk saw this step refused, so a refusal is what it answers. No browser opens for it, on any call.
    #[cfg(unix)]
    #[test]
    fn a_refusal_the_walk_saw_opens_no_browser() {
        let (mut r, log, _) = a_walled_site("[200,\"application/json\",[],\"{}\"]", "recorded");
        r.refused_on_the_walk.insert(0);
        assert_eq!(r.fetch(&get("https://shop.example/api/probe")).unwrap().status, 403);
        assert!(!log.exists(), "the browser was told nothing");
        assert!(r.walled.is_empty());
    }

    /// Every chunk of an upload is its own request under one exchange: each goes out, and none is answered with what
    /// the site said to the one before it.
    #[cfg(unix)]
    #[test]
    fn a_walled_step_sends_each_of_its_requests() {
        let (mut r, log, plain) = a_walled_site("[200,\"application/json\",[],\"{}\"]", "chunks");
        let chunk = |bytes: &str| Request { method: "POST".into(), url: "https://shop.example/up".parse().unwrap(), exchange: 0, headers: vec![], body: Some(bytes.as_bytes().to_vec()) };
        r.fetch(&chunk("first")).unwrap();
        r.fetch(&chunk("second")).unwrap();
        assert_eq!(*plain.lock().unwrap(), 2, "the second chunk went out too");
        let said = std::fs::read_to_string(log).unwrap();
        assert!(said.contains("first") && said.contains("second"), "{said}");
    }

    /// A browser that failed may have sent the request, so the failure is one a write can't be retried from, and it
    /// isn't an address that couldn't be made.
    #[cfg(unix)]
    #[test]
    fn a_browser_that_failed_says_so_as_a_request_that_may_have_left() {
        let (mut r, _, _) = a_walled_site("not json", "fails");
        let e = r.fetch(&get("https://shop.example/api/x")).unwrap_err();
        assert!(matches!(e, ReplayError::Transport(_)), "{e}");
    }


    fn session_step_route(step: impl FnOnce(&mut crate::graph::Step)) -> Graph {
        let plain = |exchange: usize, method: &str, url: &str| crate::graph::Step {
            exchange,
            method: method.into(),
            status: 200,
            url: url.into(),
            fields: vec![],
            body: None,
            response_shape: None,
            needs_browser: false,
            reads_page: false,
            sets_cookie: false,
            on_load: false,
            foreign: false,
            held: vec![],
        };
        let mut first = plain(0, "POST", "https://shop.example/api/visitor");
        first.sets_cookie = true;
        step(&mut first);
        let mut target = plain(1, "GET", "https://shop.example/api/me");
        target.fields.push(crate::graph::Field {
            loc: Loc::Cookie("sid".into()),
            class: crate::graph::Class::Derived {
                origin: crate::provenance::Origin { exchange: 0, url: first.url.clone(), at: crate::provenance::At::SetCookie { name: "sid".into() }, wrap: None },
            },
        });
        Graph { steps: vec![first, plain(2, "POST", "https://shop.example/api/note"), target], provisional: false, page_origin: None, ..Graph::default() }
    }

    /// A step that only carries the session is the store's to answer, but only when the store holds what it carries. A
    /// fetched route starts on an empty jar: the step goes out and earns the cookie, and the ledger hears the site's
    /// own answer, never one the node made up.
    #[test]
    fn a_session_step_the_jar_cant_answer_goes_out() {
        struct Answers(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl Fetch for Answers {
            fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
                self.0.lock().unwrap().push(req.url.path().to_string());
                let visitor = req.url.path().ends_with("visitor");
                Ok(Exchange { initiator: None,
                    method: req.method.clone(),
                    url: req.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: if visitor { 500 } else { 200 },
                    response_headers: if visitor { vec![("set-cookie".into(), "sid=earned; Path=/".into())] } else { vec![] },
                    response_body: Some(r#"{"ok":true}"#.into()),
                    response_mime: "application/json".into(),
                    resource_type: None,
                    main_frame: None,
                })
            }
        }
        let mut g = session_step_route(|_| {});
        g.steps.remove(1);
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut r = runner("https://shop.example/");
        r.jar.clear();
        r.transport = Box::new(Answers(sent.clone()));
        r.session_steps = HashMap::from([(0, vec!["sid".to_string()])]);
        let mut ledger = Ledger::of(&g);
        let run = crate::replay::replay_ledgered(&g, &HashMap::new(), &mut r, &mut ledger);
        assert_eq!(sent.lock().unwrap().first().map(String::as_str), Some("/api/visitor"), "the step reached the site");
        assert!(run.is_err(), "the site's own 500 fails the call: {run:?}");
        assert!(ledger.marks.iter().all(|m| m.state != crate::ledger::MarkState::Confirmed), "nothing the site didn't say: {:?}", ledger.marks);
    }

    /// Half a session is no session: the step runs, and earns what the jar lacks.
    #[test]
    fn a_jar_holding_part_of_a_session_steps_cookies_doesnt_answer_it() {
        let mut r = runner("https://shop.example/");
        r.session_steps = HashMap::from([(0, vec!["sid".to_string(), "other".to_string()])]);
        assert_eq!(r.session_values(0), None);
        r.jar.insert("other".into(), "x".into());
        assert_eq!(r.session_values(0).map(|h| h.len()), Some(2));
    }

    /// A step does more than carry the session when it takes the caller's value, or when it is a write the route
    /// exists to make: the store can't stand in for either.
    #[test]
    fn a_step_with_the_callers_value_or_a_commit_is_never_the_stores_to_answer() {
        assert!(session_steps(&session_step_route(|s| s.method = "GET".into()), false).contains_key(&0), "a step that only sets the cookie");
        assert!(session_steps(&session_step_route(|s| s.body = Some(crate::graph::Body::Other)), false).contains_key(&0), "a probe whose body the capture lost");
        assert!(session_steps(&session_step_route(|_| {}), false).is_empty(), "a write the node can send makes its own state");
        let word = session_step_route(|s| s.fields.push(crate::graph::Field { loc: Loc::Json("/name".into()), class: crate::graph::Class::Input { name: "name".into(), secret: false, default: None, optional: false } }));
        assert!(session_steps(&word, false).is_empty(), "the caller's word has to reach the site");
        let mut commit = session_step_route(|s| s.sets_cookie = true);
        commit.steps.remove(1);
        assert!(session_steps(&commit, false).is_empty(), "the route's only write is its commit, cookie or no");
    }

    /// A heal's fresh session joins the jar only as far as it is the jar's: the cookies the browser sends to the
    /// walked root are another host's when the root is on another host, and stay out — and their recorded reach
    /// stays out with them.
    #[test]
    fn a_heal_never_puts_another_hosts_cookies_in_the_jar() {
        let session = || crate::mint::MintedSession {
            cookies: HashMap::from([("root_sid".to_string(), "dummy_a".to_string())]),
            tokens: HashMap::from([("x-csrf-token".to_string(), "t2".to_string())]),
            domains: HashMap::from([("root_sid".to_string(), ".shop.example".to_string())]),
        };
        let mut jar = HashMap::new();
        let mut domains = HashMap::new();
        merge_sighting(&mut jar, Some("api.other.example"), "https://www.shop.example/", session(), &HashSet::new(), &mut domains);
        assert!(!jar.contains_key("root_sid"), "{jar:?}");
        assert_eq!(jar.get("x-csrf-token").map(String::as_str), Some("t2"));
        assert!(domains.is_empty(), "another host's reach never joins either");
        let mut jar = HashMap::new();
        let mut domains = HashMap::new();
        merge_sighting(&mut jar, Some("www.shop.example"), "https://www.shop.example/", session(), &HashSet::new(), &mut domains);
        assert_eq!(jar.get("root_sid").map(String::as_str), Some("dummy_a"));
        assert_eq!(domains.get("root_sid").map(String::as_str), Some(".shop.example"), "the reach joins with the cookie it describes");
    }

    /// A heal finds the route's target again on the route's own origin only: a call on another host whose path holds
    /// the same fragment (a beacon the page fires after the site's own call) is never taken for it.
    #[test]
    fn a_heal_never_moves_the_route_to_another_host() {
        let ex = |url: &str| Exchange { initiator: None,
            method: "GET".into(),
            url: url.parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(r#"{"items":[1]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let origin = origin_of("https://a.example/p/{path[1]}/");
        assert_eq!(origin, "https://a.example");
        assert!(heals_onto(&ex("https://a.example/p/x/"), "GET", "p", &origin));
        assert!(!heals_onto(&ex("https://metrics.example/p/collect"), "GET", "p", &origin));
        assert!(!heals_onto(&ex("http://a.example/p/x/"), "GET", "p", &origin), "another scheme is another origin");
        assert!(!heals_onto(&ex("https://a.example:8443/p/x/"), "GET", "p", &origin));
        let trace = Trace { exchanges: vec![ex("https://a.example/p/x/"), ex("https://metrics.example/p/collect")], inputs: vec![] };
        let g = build(&[trace], |e| heals_onto(e, "GET", "p", &origin)).unwrap();
        assert_eq!(jar_name(&g).as_deref(), Some("a.example"));
    }

    /// A route on a named port keeps its session where its walk kept it: under the host. A cookie knows no port, and
    /// a jar named for one would never hold what the walk of that same site earned.
    #[test]
    fn a_route_on_a_named_port_reads_the_jar_its_walk_filled() {
        let on = |url: &str| -> Graph {
            serde_json::from_value(serde_json::json!({
                "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": [], "needs_browser": false }],
                "provisional": false
            }))
            .unwrap()
        };
        assert_eq!(jar_name(&on("http://shop.example:8080/api/{path[1]}/search?q={q}")).as_deref(), Some("shop.example"));
        assert_eq!(jar_name(&on("https://shop.example/api/search")).as_deref(), Some("shop.example"));
        assert_eq!(jar_name(&on("http://127.0.0.1:36855/api/search")).as_deref(), Some("127.0.0.1"));
        assert_eq!(jar_name(&on("http://[::1]:9000/api/search")).as_deref(), Some("[::1]"));
    }

    /// Every client walks under its own capture: two heals running at once never share a log.
    #[test]
    fn each_heal_has_a_capture_of_its_own() {
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let a = RouteClient::new(g.clone()).with_browser("in-process").with_root("https://shop.example/app", "GET", "list");
        let b = RouteClient::new(g).with_browser("in-process").with_root("https://other.example/", "GET", "list");
        let (a, b) = (a.browser.unwrap(), b.browser.unwrap());
        assert_ne!(a.capture_dir, b.capture_dir);
        assert_ne!(a.session, b.session);
        assert!(a.profile.as_deref().is_some_and(|p| p.ends_with("profiles/shop.example")), "the root's own profile: {:?}", a.profile);
        assert!(b.profile.as_deref().is_some_and(|p| p.ends_with("profiles/other.example")));
    }

    /// A session jar, and the folder it is kept in, are the owner's alone.
    #[cfg(unix)]
    #[test]
    fn a_session_jar_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("route-client-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        let mut client = RouteClient::new(g).with_session_store(&dir);
        client.jar.insert("sid".into(), "dummy".into());
        client.save_jar();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join("shop.example.json")), 0o600);
        assert_eq!(mode(&dir), 0o700, "a folder kept before is narrowed");
        unbrowse_files::private::write(&dir.join("new/inner.json"), b"{}").unwrap();
        assert_eq!(mode(&dir.join("new")), 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Target-first: a target whose fields are all minted answers without
    /// walking the chain; a target that derives from an earlier step falls
    /// back to the full chain (its minted-only attempt fails fast). A write
    /// target that may have been sent is never sent a second time by the chain.
    #[test]
    fn a_write_that_may_have_committed_is_not_retried() {
        // A write route: the session POST answers with a cookie, then the order POST is the commit.
        let session = Exchange { initiator: None,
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
        let order = Exchange { initiator: None,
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

    /// A walk that wrote twice: `first` (sending `first_body`) answered with a cookie, and `target` sent it back.
    fn two_writes(first: &str, first_body: &str, target: &str) -> Graph {
        let json = ("content-type".to_string(), "application/json".to_string());
        let ex = |path: &str, body: &str, set: Option<&str>, sent: Option<&str>| Exchange { initiator: None,
            method: "POST".into(),
            url: format!("https://shop.example{path}").parse().unwrap(),
            request_headers: sent.map(|c| vec![("cookie".to_string(), c.to_string()), json.clone()]).unwrap_or_else(|| vec![json.clone()]),
            request_body: Some(body.into()),
            status: 200,
            response_headers: set.map(|c| vec![("set-cookie".to_string(), format!("{c}; Path=/"))]).unwrap_or_default(),
            response_body: Some(r#"{"ok":true}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let sid = "sid=c4f9a1b2e7d34a60";
        let exchanges = vec![ex(first, first_body, Some(sid), None), ex(target, r#"{"note":"leave at the door"}"#, None, Some(sid))];
        build(&[Trace { exchanges, inputs: vec![] }], |e| e.url.path() == target).unwrap()
    }

    /// The site as a fake: what each path answers (a status, and a cookie it sets), and the paths it was sent, in order.
    struct Site(std::sync::Arc<std::sync::Mutex<Vec<String>>>, fn(&str) -> (u16, Option<&'static str>));
    impl Fetch for Site {
        fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
            let path = req.url.path().to_string();
            self.0.lock().unwrap().push(path.clone());
            let (status, set) = (self.1)(&path);
            Ok(Exchange { initiator: None,
                method: req.method.clone(),
                url: req.url.clone(),
                request_headers: vec![],
                request_body: None,
                status,
                response_headers: set.map(|c| vec![("set-cookie".to_string(), format!("{c}; Path=/"))]).unwrap_or_default(),
                response_body: Some(r#"{"ok":true}"#.into()),
                response_mime: "application/json".into(),
                resource_type: None,
                main_frame: None,
            })
        }
    }

    /// Runs `g` once against a site that answers as `answers` says, its target refused: the paths sent, and the ledger.
    fn run_refused(g: &Graph, answers: fn(&str) -> (u16, Option<&'static str>)) -> (Vec<String>, Ledger) {
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut r = runner("https://shop.example/");
        r.jar.clear();
        r.transport = Box::new(Site(sent.clone(), answers));
        let mut ledger = Ledger::of(g);
        let run = crate::replay::replay_ledgered(g, &HashMap::new(), &mut r, &mut ledger);
        assert!(run.is_err(), "the target was refused: {run:?}");
        let sent = sent.lock().unwrap().clone();
        (sent, ledger)
    }

    /// A write that answered with a cookie and isn't the route's last write may be the site's state all the same: a
    /// cart line is often kept in a cookie. Once it went out it is a commit, so when a later step fails the call is
    /// never healed and run again, which would add the line a second time. Read from the step's own traffic: it
    /// wrote, the site answered with a cookie, and a later write followed.
    #[test]
    fn a_cookie_setting_write_mid_route_is_never_sent_again_on_a_heal() {
        let g = two_writes("/api/cart", r#"{"sku":"lamp","qty":1}"#, "/api/checkout");
        assert!(g.steps.len() == 2 && g.steps[0].sets_cookie && crate::ledger::writes(&g.steps[0]), "{:?}", g.steps);
        let (sent, ledger) = run_refused(&g, |path| if path == "/api/cart" { (200, Some("sid=s2")) } else { (422, None) });
        assert_eq!(sent, ["/api/cart", "/api/checkout"], "the cart line went out once");
        assert!(ledger.possible_commit(), "the site may hold the cart line: {:?}", ledger.marks);
        assert_ne!(ledger.retry(true), Retry::AsIs, "a heal would send the cart line again");
        assert_eq!(Ledger::of(&g).retry(true), Retry::AsIs, "before anything goes out, the call may run again");
    }

    /// The cost of that rule, which the owner accepted: a sign-in that is a write answering with a cookie, in the
    /// middle of a route, is a commit like any other, so a heal can't run it again when a later step is refused. Its
    /// traffic can't tell it from a cart line, and a cart line sent twice costs more than a failed call.
    #[test]
    fn a_sign_in_mid_route_is_not_run_again_by_a_heal() {
        let g = two_writes("/api/session", r#"{"user":"me"}"#, "/api/orders");
        assert!(g.steps.len() == 2 && g.steps[0].sets_cookie, "{:?}", g.steps);
        let (sent, ledger) = run_refused(&g, |path| if path == "/api/session" { (200, Some("sid=s2")) } else { (401, None) });
        assert_eq!(sent, ["/api/session", "/api/orders"]);
        assert_ne!(ledger.retry(true), Retry::AsIs, "the sign-in went out, so the call isn't healed");
    }

    /// A route this node didn't learn itself whose steps leave HTTPS or the public internet fails before any step is
    /// sent: neither the refused step nor the steps before it reach anything, the call says which rule, and the
    /// ledger shows nothing sent. Nor does such a route ever run in the browser.
    #[test]
    fn someone_elses_route_fails_before_anything_is_sent() {
        let session = Exchange { initiator: None,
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
        let order = Exchange { method: "POST".into(), url: "https://shop.example/api/orders".parse().unwrap(), status: 201, request_body: Some(r#"{"item":"lamp"}"#.into()), response_body: Some(r#"{"id":"o1"}"#.into()), response_headers: vec![], ..session.clone() };
        let mut g = build(&[Trace { exchanges: vec![session, order], inputs: vec![] }], |e| e.url.path() == "/api/orders").unwrap();
        // A setup step before the target, as a route with a sign-in has.
        let mut setup = g.steps[0].clone();
        setup.exchange = 0;
        setup.method = "GET".into();
        setup.fields.clear();
        setup.body = None;
        g.steps.insert(0, setup);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        for (first, last, rule) in [
            (format!("http://127.0.0.1:{port}/api/session"), "https://shop.example.com/api/orders".to_string(), "HTTPS only"),
            ("https://shop.example.com/api/session".to_string(), format!("https://127.0.0.1:{port}/api/orders"), "public"),
            ("https://shop.example.com/api/session".to_string(), "https://169.254.169.254/latest/meta-data".to_string(), "public"),
            ("https://shop.example.com/api/session".to_string(), "https://[::ffff:192.168.1.1]/api/orders".to_string(), "public"),
        ] {
            let mut g = g.clone();
            let n = g.steps.len();
            g.steps[0].url = first.clone();
            g.steps[n - 1].url = last.clone();
            let mut client = RouteClient::new(g).with_egress(crate::egress::Egress::Foreign).with_browser("in-process");
            assert!(client.browser.is_none(), "someone else's route never runs in the browser");
            let (answer, ledger) = client.call_with_ledger(&HashMap::new());
            let e = answer.unwrap_err();
            assert!(matches!(e, ReplayError::Refused(_)) && e.to_string().contains(rule), "{first} {last}: {e}");
            assert!(!ledger.possible_commit(), "nothing was sent: {first} {last}");
        }
        assert!(listener.accept().is_err(), "nothing reached this machine");
    }

    /// A route this node didn't learn itself to a public HTTPS host is held to the rule and passes it: the call goes
    /// out (the fixture host doesn't resolve, so it fails at the network, not at the rule).
    #[test]
    fn someone_elses_route_to_a_public_https_host_runs() {
        let mut g = build(&traces(), |e| e.url.path() == "/api/p/list").unwrap();
        for s in &mut g.steps {
            s.url = s.url.replace("://shop.example/", "://shop.example.com/");
        }
        assert!(g.steps.iter().all(|s| s.url.starts_with("https://shop.example.com/")), "{:?}", g.steps.iter().map(|s| &s.url).collect::<Vec<_>>());
        let mut client = RouteClient::new(g).with_egress(crate::egress::Egress::Foreign);
        let (answer, _) = client.call_with_ledger(&HashMap::new());
        assert!(!matches!(answer, Err(ReplayError::Refused(_))), "{answer:?}");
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

    /// A site on 127.0.0.1 answering each path with its status, type and body.
    fn site(pages: Vec<(&'static str, u16, &'static str, &'static str)>) -> u16 {
        site_counting(pages).0
    }

    /// [`site`], and the paths it was asked for, in order.
    #[allow(clippy::type_complexity)]
    fn site_counting(pages: Vec<(&'static str, u16, &'static str, &'static str)>) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, Write};
        let hits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = hits.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                seen.lock().unwrap().push(path.clone());
                let (status, kind, body) = pages.iter().find(|(p, ..)| *p == path).map(|(_, s, k, b)| (*s, *k, *b)).unwrap_or((404, "text/plain", ""));
                let mut out = stream;
                let _ = write!(out, "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        (port, hits)
    }

    fn one_read(url: &str) -> Graph {
        serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [
            { "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": [], "needs_browser": false }
        ]}))
        .unwrap()
    }

    /// A read that comes back as a challenge served with 202 where the walk saw 200, or as an error the site said in
    /// its own words with 200, is a failed call that says what the site said; a feed or a text file the site serves as
    /// data is the answer, as text.
    #[test]
    fn a_read_gets_its_answer_or_fails_saying_what_the_site_said() {
        let port = site(vec![
            ("/html/", 202, "text/html", "<html><body><p>Unfortunately, bots use this site too.</p><p>Select all squares containing a duck</p></body></html>"),
            ("/data/v2/histoday", 200, "application/json", r#"{"Response":"Error","Message":"You need a valid auth key or api key to access this endpoint","HasWarning":false,"Type":1,"RateLimit":{},"Data":{}}"#),
            ("/rss/search", 200, "application/rss+xml; charset=utf-8", "<?xml version=\"1.0\"?><rss><channel><item><title>Seed round</title></item></channel></rss>"),
            ("/llms.txt", 200, "text/plain", "# Example\n> The docs, for agents.\n- [Intro](https://example.com/intro)"),
        ]);
        let call = |path: &str| RouteClient::new(one_read(&format!("http://127.0.0.1:{port}{path}"))).with_chrome_transport().call(&HashMap::new());
        match call("/html/") {
            Err(ReplayError::NotAnAnswer { status: 202, why, .. }) => assert!(why.contains("202") && why.contains("200"), "{why}"),
            other => panic!("a challenge is no answer: {other:?}"),
        }
        match call("/data/v2/histoday") {
            Err(ReplayError::NotAnAnswer { status: 200, why, .. }) => assert!(why.contains("valid auth key"), "{why}"),
            other => panic!("an error in the site's words is no answer: {other:?}"),
        }
        let feed = call("/rss/search").expect("a feed is an answer");
        assert_eq!(feed["content_type"], "application/rss+xml");
        assert!(feed["text"].as_str().unwrap().contains("Seed round"));
        let text = call("/llms.txt").expect("a text file is an answer");
        assert!(text["text"].as_str().unwrap().contains("for agents"));
    }
}
