//! Learning from browsing: each flow of the agent's steps in the node's browser, read from the browse log, becomes
//! the route that sent what was typed, or the call that filled what was read.

use std::io::{Seek, SeekFrom};
use std::sync::Mutex;

use unbrowse_learn::trace::{Exchange, Trace};
use unbrowse_learn::identity::site_of;

use crate::rank;
use crate::store::{self, Activity, Route};

use super::*;

/// Learns as the agent browses, with nobody asking: run after every command in the node's browser. A call that
/// sent what was typed is learned as soon as it lands. When the agent leaves a page (`until`: the moment it opened
/// the next one, or closed the browser), the flow ends: a page that was only read is learned from the call that
/// answered with the page's own inputs, or that answers the goal the agent gave for it, and typing that left by no recorded call is noted. What the node already
/// knows isn't learned twice. One at a time; a learn already running leaves this one to the next command.
pub fn learn_auto(site: &str, until: Option<f64>, who: &str, eye: Sink) -> Option<Route> {
    learn_with(site, until, who, eye, false)
}

/// Learns what the command just done sent, for the command's own reply: it waits its turn behind a learn already
/// running (a few seconds at most) instead of leaving it to the next one.
pub fn learn_now(site: &str, who: &str, eye: Sink) -> Option<Route> {
    learn_with(site, None, who, eye, true)
}

fn learn_with(site: &str, until: Option<f64>, who: &str, eye: Sink, patient: bool) -> Option<Route> {
    static RUNNING: Mutex<()> = Mutex::new(());
    let since = std::time::Instant::now();
    let _one = loop {
        match RUNNING.try_lock() {
            Ok(one) => break one,
            // A learn that failed partway holds nothing the next one needs: the lock only keeps them one at a time.
            Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
            Err(_) if patient && since.elapsed() < std::time::Duration::from_secs(5) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => {
                eprintln!("   [learn] {site}: another learn is running; this one is skipped");
                return None;
            }
        }
    };
    let site = site_of(site);
    let marks = Marks::read(&site);
    let id = walk_id(&site);
    let goal = crate::web::browse::goal_of(&site);
    // The page the browsing is on, when the part of the log read starts after it was opened: kept beside the log.
    let known_page = std::fs::read_to_string(crate::web::browse::page_file(&site)).ok().filter(|p| !p.trim().is_empty());
    let outcome = from_log(&site, marks.at, |session| {
        learn_from_session(session, &site, goal.as_deref(), marks.flow, marks.sent, until.unwrap_or(f64::INFINITY), &id, &|_| {}, known_page.as_deref())
    });
    let ended = |m: &Marks| if let Some(end) = until { Marks::ended(&site, end).write(&site) } else { m.write(&site) };
    eprintln!("   [learn] {site} until={until:?}: {}", match &outcome { Ok(Outcome::Route { by, .. }) => format!("route by {by}"), Ok(Outcome::Unsent(w)) => format!("unsent: {w}"), Ok(Outcome::Nothing(w)) => format!("nothing: {w}"), Err(e) => format!("err: {e}") });
    let learned = match outcome {
        Ok(Outcome::Route { route, .. }) if goal.as_deref().is_some_and(read_goal) && route.write => {
            if until.is_some() {
                ended(&marks);
            }
            None
        }
        // A page only read is kept when what answered it is plain: the call that carries the page's own inputs, or
        // the one the agent's stated goal for the page picks.
        Ok(Outcome::Route { route, by, at, carries_page, notes, secrets }) if by == "what was typed" || (until.is_some() && (carries_page || goal.is_some())) => {
            // A value the walk shows the site only checks leaves the record, now that it is known to be one.
            for value in &secrets {
                if let Err(why) = crate::web::browse::forget(&site, value) {
                    eprintln!("   [learn] {site}: a value the site only checks may still be in its walk record: {why}");
                }
            }
            let kept = match known(&route) {
                Some(old) => {
                    refresh_jar(&old.site, &site);
                    store::log_activity(&Activity::new(who.to_string(), old.site.clone(), format!("Already knows {}", old.what), "learn", "skipped"));
                    Some(old)
                }
                None => {
                    eye(Eye::Started { walk: id.clone(), url: site.clone(), goal: route.what.clone(), agent: who.to_string() });
                    let kept = keep_browsed(route, &site, who, &id, eye).ok();
                    // What the browser saw leave by no call it could record is the owner's to know: the route
                    // may not carry all of it.
                    if let (Some(r), false) = (&kept, notes.is_empty()) {
                        store::log_activity(&Activity::new(who.to_string(), r.site.clone(), format!("Learned {}, with something it can't send", r.what), "learn", "done")
                            .note(notes.join(" ")));
                    }
                    kept
                }
            };
            if by == "what was typed" {
                Marks { sent: at, ..marks }.write(&site);
                if until.is_some() {
                    ended(&marks);
                }
            } else {
                ended(&marks);
            }
            kept
        }
        Ok(Outcome::Unsent(why)) if until.is_some() => {
            store::log_activity(&Activity::new(who.to_string(), site.clone(), "Nothing to learn from that page", "learn", "skipped").note(why));
            ended(&marks);
            None
        }
        _ if until.is_some() => {
            ended(&marks);
            None
        }
        _ => None,
    };
    learned
}

/// Where a site's browsing stands for the learner, kept beside its log: the flow starts after `flow`, and a call
/// that sent what was typed counts only after `sent` (the last one learned). `at` is how long the log was when the
/// flow mark was set: nothing much before it is read again.
pub(super) struct Marks {
    flow: f64,
    sent: f64,
    at: u64,
}

impl Marks {
    fn path(site: &str) -> std::path::PathBuf {
        crate::web::browse::capture_dir().join(format!("{}.flow", crate::web::browse::session_of(site)))
    }

    fn read(site: &str) -> Self {
        let text = std::fs::read_to_string(Self::path(site)).unwrap_or_default();
        let mut n = text.split_whitespace().filter_map(|w| w.parse::<f64>().ok());
        let flow = n.next().unwrap_or(0.0);
        let sent = n.next().unwrap_or(flow);
        Marks { flow, sent, at: n.next().map(|a| a as u64).unwrap_or(0) }
    }

    fn write(&self, site: &str) {
        let _ = std::fs::write(Self::path(site), format!("{} {} {}", self.flow, self.sent, self.at));
    }

    /// The flow ends at `end`: the next one starts there, and its reading starts where the log is now.
    fn ended(site: &str, end: f64) -> Self {
        Marks { flow: end, sent: end, at: std::fs::metadata(log_of(site)).map(|m| m.len()).unwrap_or(0) }
    }
}

/// Ends `site`'s flow now: the learner's next flow starts here, and nothing before it is read with what comes after.
/// For a stretch of browsing that is the owner's alone (`hands`), never a route's.
pub fn end_flow(site: &str) {
    let site = site_of(site);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Marks::ended(&site, now).write(&site);
}

pub(super) fn log_of(site: &str) -> std::path::PathBuf {
    crate::web::browse::capture_dir().join(format!("{}.jsonl", crate::web::browse::session_of(site)))
}

/// How far before a flow mark's place in the log reading starts again: lines land when their request settles, so a
/// request that started just before the mark may sit a little earlier in the file than the mark's place.
pub(super) const REREAD: u64 = 4 << 20;

/// Learns from the site's browsing read from the mark's place in the log, and from further back when what the flow
/// needs began earlier: a socket opened on a page long before the frame sent over it.
pub(super) fn from_log<T>(site: &str, at: u64, learn: impl Fn(&unbrowse_learn::session::Session) -> Result<T, String>) -> Result<T, String> {
    let mut tried = None;
    for back in [REREAD, 64 << 20, u64::MAX] {
        let start = at.saturating_sub(back);
        if tried == Some(start) {
            break;
        }
        tried = Some(start);
        match learn(&browsed_from(site, start)?) {
            Err(e) if e.starts_with(OPENED_EARLIER) => continue,
            r => return r,
        }
    }
    Err(format!("{OPENED_EARLIER}; open the page again"))
}

/// What `socket_route` says when the socket's opening is before the part of the log read.
pub(super) const OPENED_EARLIER: &str = "the socket opened before the browsing read";

/// The site's browsing from `start` bytes into its log, as a session. The flow is picked from it by time.
pub(super) fn browsed_from(site: &str, start: u64) -> Result<unbrowse_learn::session::Session, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(log_of(site)).map_err(|_| format!("the node hasn't browsed {site}; browse it with unbrowse_browse first"))?;
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let raw = String::from_utf8_lossy(&bytes);
    // A read that starts mid-line drops that piece: it isn't JSON, and `browsed_session` skips it.
    let mut session = browsed_session(&raw)?;
    // What the agent read off the pages, as actions of its own: the browser records what was done, the node what
    // was read.
    for (t, text) in crate::web::browse::reads(site) {
        session.actions.push(unbrowse_learn::Action { t, kind: "read".into(), selector: None, field: None, value: Some(text), secret: false });
    }
    session.actions.sort_by(|a, b| a.t.total_cmp(&b.t));
    Ok(session)
}

/// A route the node already has: the same call on the same site, by its method and path, taking the same inputs.
/// The same call asked with other values (a sort order, a filter) is another route.
pub(super) fn known(route: &Route) -> Option<Route> {
    let bare = |p: &str| p.split('?').next().unwrap_or_default().to_string();
    let names = |r: &Route| r.inputs.iter().map(|i| i.name.clone()).collect::<std::collections::BTreeSet<_>>();
    store::load_routes()
        .into_iter()
        .find(|r| r.site == route.site && r.method == route.method && bare(&r.path) == bare(&route.path) && names(r) == names(route))
}

/// The host's jar takes the cookies the node's browser would send it now: the session a route browsed again runs
/// with from then on.
pub(super) fn refresh_jar(host: &str, site: &str) {
    let excluded = store::load_settings().excluded;
    if excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)) {
        return;
    }
    let jar_path = store::home().join("jars").join(format!("{host}.json"));
    let tokens = store::load_routes()
        .into_iter()
        .filter(|r| r.site == host)
        .flat_map(|r| r.graph.steps.into_iter().flat_map(|s| s.fields))
        .filter_map(|f| match f.class {
            unbrowse_learn::graph::Class::Minted { name } if !matches!(f.loc, unbrowse_learn::slots::Loc::Cookie(_)) => Some(name),
            _ => None,
        })
        .collect();
    let jar = unbrowse_learn::mint::jar_with(store::read_json(&jar_path, &unbrowse_files::JAR), &crate::web::browse::cookies(site), host, &tokens);
    if !jar.is_empty() {
        store::keep_json(&jar_path, &unbrowse_files::JAR, &jar);
    }
}

/// Keeps a route learned from the owner's browsing: theirs alone, run with the session the browsing used (the
/// owner's cookies for its host, merged into the jar).
pub(super) fn keep_browsed(mut route: Route, site: &str, who: &str, id: &str, eye: Sink) -> Result<Route, String> {
    route.yours = true;
    refresh_jar(&route.site, site);
    let route = save_learned(route, who)?;
    eye(Eye::Saved {
        walk: id.to_string(),
        route: route.id.clone(),
        what: route.what.clone(),
        site: route.site.clone(),
        steps: route.steps,
        inputs: route.inputs.iter().map(|i| i.name.clone()).collect(),
    });
    Ok(route)
}

/// A browsing log as a session: its actions and finished requests. A line still being written, or of a kind the
/// learner doesn't read, is skipped rather than failing the whole log.
pub(super) fn browsed_session(raw: &str) -> Result<unbrowse_learn::session::Session, String> {
    let whole: String = raw
        .lines()
        .filter(|l| {
            serde_json::from_str::<serde_json::Value>(l)
                .ok()
                .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(|t| matches!(t, "action" | "exchange" | "socket")))
                .unwrap_or(false)
        })
        .collect::<Vec<_>>()
        .join("\n");
    unbrowse_learn::session::Session::from_log(&whole).map_err(|e| format!("the browsing log didn't read: {e}"))
}

/// What a flow of browsing comes to.
pub(super) enum Outcome {
    /// A route: the call that sent what was typed (`by` "what was typed", sent at `at`), or for a flow that only
    /// read, the call that answered (`carries_page`: it sent the page's own inputs).
    /// `secrets`: what was typed that the walk shows the site only checks, still written as typed in the record.
    Route { route: Route, by: &'static str, notes: Vec<String>, at: f64, carries_page: bool, secrets: Vec<String> },
    /// Something was typed, but it left by no call the browser records.
    Unsent(String),
    /// Nothing to learn.
    Nothing(String),
}

/// The pick, from the flow of a browsed session: after `since`, up to `until`. Each value typed in the flow is sent
/// by the first call after it that carries it (and after `sent`, the last send already learned); the route is the
/// latest such send. A flow that typed nothing was reading: its page's own inputs (the query, a searched path) are
/// the route's, and the call that answers is scored by the same rule as a walk (or the decision model). What was
/// typed and left by no recorded call (a socket, a form never submitted) is said in the notes, and a flow whose
/// typing all left that way has nothing to learn.
#[allow(clippy::too_many_arguments)]
pub(super) fn learn_from_session(
    session: &unbrowse_learn::session::Session,
    site: &str,
    goal: Option<&str>,
    since: f64,
    sent: f64,
    until: f64,
    id: &str,
    eye: Sink,
    known_page: Option<&str>,
) -> Result<Outcome, String> {
    let flow = Flow { session, site, goal, since, sent, until, id, page: Flow::page_of(session, site, since, until, known_page) };
    let typed = flow.typed();
    let sends: Vec<(&unbrowse_learn::Action, Option<Sent>)> = typed.iter().map(|a| (*a, flow.what_sent(a))).collect();
    let field = |a: &unbrowse_learn::Action| a.field.clone().or_else(|| a.selector.clone()).unwrap_or_else(|| "a field".into());
    let latest = sends.iter().filter_map(|(_, s)| *s).max_by(|x, y| flow.when(*x).total_cmp(&flow.when(*y)));
    let unsent: Vec<String> = sends.iter().filter(|(a, s)| s.is_none() && latest.is_none_or(|l| a.t > flow.when(l))).map(|(a, _)| field(a)).collect();
    let mut notes: Vec<String> =
        unsent.iter().map(|f| format!("what was typed into {f} left by nothing the browser recorded (never sent, or sent in a form it can't read), so it isn't part of the route")).collect();
    notes.dedup();
    let page_inputs = walk_inputs(&flow.page, &path_inputs(&flow.page, goal.unwrap_or_default(), &session.trace).0);
    // The latest thing typed went over the page's socket, or in a call (whose index is the pick), or nowhere: then a
    // flow that typed something has nothing to learn, and one that only read picks the call that filled the page.
    let (index, by, reasons) = match latest {
        Some(Sent::Frame(j)) => return flow.over_socket(j, notes, eye),
        Some(Sent::Call(i)) => (i, "what was typed", vec!["it sent the latest thing typed".to_string()]),
        None if !typed.is_empty() => {
            return Ok(Outcome::Unsent(format!(
                "nothing typed in this flow left the browser by anything it records: {} was never sent, or went in a form the browser can't read, so there's no route to keep",
                unsent.join(", ")
            )))
        }
        None => match flow.read_pick(&page_inputs, eye) {
            Ok(pick) => pick,
            Err(nothing) => return Ok(nothing),
        },
    };
    flow.route_up_to(index, by, reasons, &page_inputs, notes, eye)
}

/// One flow of a browsed session, as `learn_from_session` reads it: the agent's steps after `since` up to `until` (sent
/// is the last send already learned), on `page`, walk `id`.
struct Flow<'a> {
    session: &'a unbrowse_learn::session::Session,
    site: &'a str,
    goal: Option<&'a str>,
    since: f64,
    sent: f64,
    until: f64,
    id: &'a str,
    page: String,
}

impl Flow<'_> {
    /// The page the flow is on: the last one opened, in the part of the log read, else the one the node noted when it
    /// was opened (`known_page`); the site's front page only when neither is known.
    fn page_of(session: &unbrowse_learn::session::Session, site: &str, since: f64, until: f64, known_page: Option<&str>) -> String {
        let within = |t: f64| t > since && t <= until;
        session
            .actions
            .iter()
            .rev()
            .find(|a| a.kind == "navigate" && within(a.t))
            .or_else(|| session.actions.iter().rev().find(|a| a.kind == "navigate" && a.t <= until))
            .and_then(|a| a.value.clone())
            .or_else(|| known_page.map(String::from))
            .unwrap_or_else(|| format!("https://{site}/"))
    }

    fn within(&self, t: f64) -> bool {
        t > self.since && t <= self.until
    }

    fn in_flow(&self, i: usize) -> bool {
        self.within(self.session.time_of(i))
    }

    /// When what sent a value went.
    fn when(&self, s: Sent) -> f64 {
        match s {
            Sent::Call(i) => self.session.time_of(i),
            Sent::Frame(j) => self.session.sockets[j].t,
        }
    }

    /// What the agent typed in the flow that could be sent: two characters or more, and no secret.
    fn typed(&self) -> Vec<&unbrowse_learn::Action> {
        self.session
            .actions
            .iter()
            .filter(|a| self.within(a.t) && matches!(a.kind.as_str(), "fill" | "type" | "select") && !a.secret)
            .filter(|a| a.value.as_deref().is_some_and(|v| v.trim().len() >= 2))
            .collect()
    }

    /// What sent a typed value: the first request after it that carries it, or the first frame the page sent over a
    /// socket with it, whichever went first.
    fn what_sent(&self, a: &unbrowse_learn::Action) -> Option<Sent> {
        let (session, trace, site) = (self.session, &self.session.trace, self.site);
        let door = trace.door(site);
        // The pages the flow was on, as a beacon reports them: an ad bid or an analytics hit carries the page's
        // address, and with it whatever the page's address holds (the search typed into it), but it reports the page,
        // it didn't send what was typed.
        let pages: Vec<String> = (0..trace.exchanges.len())
            .filter(|&i| trace.exchanges[i].is_main_document() && session.time_of(i) <= self.until)
            .filter_map(|i| page_address(trace.exchanges[i].url.as_str()))
            .chain(page_address(&self.page))
            .collect();
        let reports_a_page = |e: &Exchange| pages.iter().any(|p| reports_the_page(&e.url, e.request_body.as_deref(), p));
        // A beacon that happens to carry what was typed is not the call that sent it: a named telemetry endpoint, or a
        // third-party POST to a root path that answers with nothing (the typed word rode along in an opaque body) is
        // reporting, not the page's data (#24). The automatic path filters these the way goal learning does.
        let reporting = |e: &Exchange| {
            let req: Option<serde_json::Value> = e.request_body.as_deref().and_then(|b| serde_json::from_str(b).ok());
            if unbrowse_learn::verify::telemetry_endpoint(&e.url, req.as_ref(), None) {
                return true;
            }
            let off_site = e.url.host_str().is_some_and(|h| !unbrowse_learn::identity::same_site(h, site));
            let root = matches!(e.url.path(), "" | "/");
            let no_answer = e.response_body.as_deref().map(|b| b.trim().is_empty()).unwrap_or(true);
            e.method.eq_ignore_ascii_case("POST") && off_site && root && no_answer
        };
        let value = a.value.clone().unwrap_or_default();
        let (sent, until) = (self.sent, self.until);
        let call = (0..trace.exchanges.len()).find(|&i| {
            let (e, t) = (&trace.exchanges[i], session.time_of(i));
            t >= a.t && t > sent && t <= until && !door.contains(&i) && !e.is_asset() && e.status < 400 && carries(e, std::slice::from_ref(&value)) && !reports_a_page(e) && !reports_an_event(e, site) && !reporting(e)
        });
        let frame = session.sockets.iter().position(|f| {
            f.kind == "sent" && f.opcode == 1 && f.t >= a.t && f.t > sent && f.t <= until && f.data.as_deref().is_some_and(|d| unbrowse_learn::trace::carries_text(d, &value))
        });
        match (call.map(Sent::Call), frame.map(Sent::Frame)) {
            (Some(c), Some(f)) => Some(if self.when(f) < self.when(c) { f } else { c }),
            (c, f) => c.or(f),
        }
    }

    /// The route for a flow whose latest typing went over the page's socket, in frame `j`.
    fn over_socket(&self, j: usize, notes: Vec<String>, eye: Sink) -> Result<Outcome, String> {
        let (session, page) = (self.session, &self.page);
        let route = socket_route(session, j, self.since, self.until, page, self.goal)?;
        eye(Eye::Picked { walk: self.id.to_string(), index: j, method: "WS".into(), host: route.site.clone(), path: route.path.clone(), by: "what was typed", reasons: vec!["it sent the latest thing typed, over the page's socket".into()] });
        let secrets = unnamed(frame_values(session, self.since, self.until, page).into_iter().filter(|(_, _, secret)| *secret).map(|(_, v, _)| v));
        Ok(Outcome::Route { route, by: "what was typed", notes, at: session.sockets[j].t, carries_page: false, secrets })
    }

    /// For a flow that only read: the call that filled the page it read, by the decision model or the rule, with why;
    /// else what there is to learn instead (nothing).
    fn read_pick(&self, page_inputs: &[unbrowse_learn::Input], eye: Sink) -> Result<(usize, &'static str, Vec<String>), Outcome> {
        let (session, trace, site, goal, page) = (self.session, &self.session.trace, self.site, self.goal, &self.page);
        let values: Vec<String> = page_inputs.iter().map(|i| i.value.clone()).collect();
        let mut view = view_of(self.id, page, site, trace, 0);
        // Of the pages, only the one the flow opened was read: a page the site went to by itself meanwhile (a chat it
        // opened, a frame) answers nothing the agent read.
        let opened = url::Url::parse(page).ok().map(|u| (u.host_str().map(String::from), u.path().trim_end_matches('/').to_string()));
        let is_opened = |e: &Exchange| opened.as_ref().is_some_and(|(h, p)| e.url.host_str().map(String::from) == *h && e.url.path().trim_end_matches('/') == p);
        view.candidates.retain(|c| self.in_flow(c.index) && (!c.page || is_opened(&trace.exchanges[c.index])));
        pass_over(&mut view, trace, &rejected_calls(page, goal));
        if view.candidates.is_empty() {
            return Err(Outcome::Nothing("the browsing made no call that answers with data".into()));
        }
        let read: Vec<String> = session.actions.iter().filter(|a| a.kind == "read" && self.within(a.t)).filter_map(|a| a.value.clone()).collect();
        let scores = rule_scores(trace, &view, goal.unwrap_or_default(), &values, &read);
        let at = |i: usize| view.candidates.iter().find(|c| c.index == i);
        eye(Eye::Scored {
            walk: self.id.to_string(),
            exchanges: view.exchanges,
            candidates: scores
                .iter()
                .take(12)
                .filter_map(|(score, i, noise, _)| {
                    let c = at(*i)?;
                    Some(Scored { index: *i, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), score: (score * 10.0).round() / 10.0, noise: *noise })
                })
                .collect(),
        });
        // A page read for a stated goal keeps only a call whose answer answers it (`fails_goal`); with no goal stated,
        // what was read off the page says which call filled it. Either way the call's answer says something the page
        // showed: the page the flow opened, as its document was served, and what the agent read off it
        // (`shows_nothing`).
        let shown = page_shown((0..trace.exchanges.len()).filter(|&i| self.in_flow(i) && is_opened(&trace.exchanges[i])).map(|i| &trace.exchanges[i]), page, &read);
        let passes = |i: usize| {
            goal.is_none_or(|g| fails_goal(&trace.exchanges[i], g, page, &values, &landed(trace)).is_none()) && shows_nothing(&trace.exchanges[i], &shown, site, &values).is_none()
        };
        match goal.and_then(|g| model_pick(trace, &view, g)).filter(|&i| passes(i)) {
            Some(i) => Ok((i, "the decision model", vec!["the decision model was confident it answers the goal".to_string()])),
            None => match scores.into_iter().find(|s| !s.2 && passes(s.1)) {
                Some((_, i, _, reasons)) => Ok((i, "the rule", reasons)),
                None => Err(Outcome::Nothing("the browsing made no call whose answer answers the goal".into())),
            },
        }
    }

    /// The route: this flow up to the call picked at `index`. What came before it (logging in, looking around) is the
    /// owner's session: its values come from the jar, never from replaying it. Its inputs are what was typed in the
    /// flow, or for a page that was only read, the page's own inputs; never every address visited.
    fn route_up_to(&self, index: usize, by: &'static str, reasons: Vec<String>, page_inputs: &[unbrowse_learn::Input], notes: Vec<String>, eye: Sink) -> Result<Outcome, String> {
        let (session, trace, goal, page) = (self.session, &self.session.trace, self.goal, &self.page);
        let Some(picked) = trace.exchanges.get(index) else { return Ok(Outcome::Nothing("the pick names no call the browsing made".into())) };
        let c = candidate(index, picked);
        eye(Eye::Picked { walk: self.id.to_string(), index, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), by, reasons });
        let flow: Vec<usize> = (0..=index).filter(|&i| self.in_flow(i)).collect();
        let Some(last) = flow.len().checked_sub(1) else { return Ok(Outcome::Nothing("the pick is outside this flow".into())) };
        let mut inputs = if by == "what was typed" {
            session
                .actions
                .iter()
                .filter(|a| self.within(a.t) && matches!(a.kind.as_str(), "fill" | "type" | "select"))
                .filter_map(|a| {
                    let name = a.field.clone().or_else(|| a.selector.clone())?;
                    let value = a.value.clone()?;
                    Some(unbrowse_learn::Input { secret: a.secret || kept_secret(session, &value, a.t, self.until), name, value })
                })
                .collect()
        } else {
            page_inputs.to_vec()
        };
        let target = &trace.exchanges[index];
        let carries_page = carries(target, &page_inputs.iter().map(|i| i.value.clone()).collect::<Vec<_>>()) && !page_inputs.is_empty();
        // The page the flow opened is the one it acted on, so the address it was opened at names the thing acted on:
        // its ids are the caller's to choose (which item to message, which order to change). The page the browser
        // landed on is fetched from that address again; a site that redirects a short address to a long one does so
        // for the route too.
        if by == "what was typed" {
            for (name, value) in address_ids(page) {
                if !inputs.iter().any(|i| i.name == name || i.value == value) {
                    inputs.push(unbrowse_learn::Input::new(&name, &value));
                }
            }
        }
        let opened = url::Url::parse(page).ok();
        let landed = flow.iter().position(|&i| trace.exchanges[i].is_main_document());
        let upto = Trace {
            exchanges: flow
                .iter()
                .enumerate()
                .map(|(n, &i)| {
                    let mut e = trace.exchanges[i].clone();
                    if let Some(u) = opened.as_ref().filter(|u| Some(n) == landed && u.host_str() == e.url.host_str()) {
                        e.url = u.clone();
                    }
                    e
                })
                .collect(),
            inputs,
        };
        let secrets = unnamed(upto.inputs.iter().filter(|i| i.secret).map(|i| i.value.clone()));
        // The page the browser landed on stands for the one opened only when the site didn't send it elsewhere to come
        // back (a sign-in, a wall).
        if let Some(opened) = &opened {
            if target.is_main_document() && unbrowse_learn::answer::detour(opened, &target.url) {
                return Ok(Outcome::Nothing(format!("the site sent the page to {} instead, naming it to come back to (a sign-in or a wall): nothing to learn", target.url.path())));
            }
        }
        let mut route = route_of(&upto, last, goal.unwrap_or_default(), page, false)?;
        if goal.is_none_or(|g| g.trim().is_empty()) {
            route.what = name_of(target, route.write);
        }
        Ok(Outcome::Route { route, by, notes, at: session.time_of(index), carries_page, secrets })
    }
}

/// The secrets among `values` the record still holds as typed: not already a name the engine or the vault gave it.
pub(super) fn unnamed(values: impl Iterator<Item = String>) -> Vec<String> {
    values.filter(|v| !v.starts_with("secret:") && !crate::vault::is_ref(v)).collect()
}

/// Whether a value typed at `after` is one the site only checks: a password, a code, a card's security number. Its
/// field's label says nothing the learner can rely on (sites word it every way, in every language), but the walk
/// does: a site says back what it was given to use (the search it ran, the message it posted, the price it set), in
/// the answer to the call that sent it or on the socket after, and never what it was given to check. A value nothing
/// says back whole is kept secret, so no default of it is kept; a field the page itself marks secret already is.
pub(super) fn kept_secret(session: &unbrowse_learn::session::Session, value: &str, after: f64, until: f64) -> bool {
    use unbrowse_learn::trace::carries_whole;
    let sent_and_answered = (0..session.trace.exchanges.len()).any(|i| {
        let (e, t) = (&session.trace.exchanges[i], session.time_of(i));
        t >= after && t <= until && carries(e, &[value.to_string()]) && e.response_body.as_deref().is_some_and(|b| carries_whole(b, value))
    });
    let framed = session.sockets.iter().any(|f| f.kind == "received" && f.t >= after && f.t <= until && f.data.as_deref().is_some_and(|d| carries_whole(d, value)));
    !sent_and_answered && !framed
}

/// Routes that match an agent's words, best first (`rank`): by what they do, their site, their path and the fields their
/// answer holds. No words lists them all.
pub fn search(query: &str) -> Vec<Route> {
    rank::ranked(query, store::load_routes(), doc_of)
}

/// What a route is found by: what it does, its site and its path, and the names of the fields its recorded answer holds.
pub fn doc_of(r: &Route) -> rank::Doc {
    fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => m.iter().for_each(|(k, v)| {
                out.push(k.clone());
                keys(v, out)
            }),
            serde_json::Value::Array(items) => items.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }
    let mut fields = Vec::new();
    if let Some(shape) = r.graph.steps.last().and_then(|s| s.response_shape.as_ref()) {
        keys(shape, &mut fields);
    }
    rank::Doc::new(&format!("{} {} {}", r.what, r.site, r.path), fields)
}
