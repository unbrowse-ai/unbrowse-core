//! Learning from what an agent browsed by hand: the session read back from the log, the call it chose, and a socket's
//! frames, made into a route.

use std::io::{Seek, SeekFrom};

use sha3::{Digest, Keccak256};
use unbrowse_learn::identity::site_of;
use unbrowse_learn::trace::{carries_text, Exchange, Input, Trace};

use crate::store::{self, Route};
use super::flow::{Unread, log_of};
use super::{Eye, Scored, Sink, asked_values, bare, candidate, carries, fails_goal, kept_secret, landed, model_pick, not_the_page, page_address, page_shown, pass_over, path_inputs, rejected_calls, reports_an_event, reports_the_page, route_of, rule_pick, rule_scores, save_learned, shows_nothing, try_the_page_later, view_of, walk_inputs};

/// The site's browsing from `start` bytes into its log, as a session. The flow is picked from it by time.
pub(crate) fn browsed_from(site: &str, start: u64) -> Result<unbrowse_learn::session::Session, String> {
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
    for (t, text) in crate::browse::reads(site) {
        session.actions.push(unbrowse_learn::Action { t, kind: "read".into(), selector: None, field: None, locator: None, value: Some(text), secret: false });
    }
    session.actions.sort_by(|a, b| a.t.total_cmp(&b.t));
    Ok(session)
}

/// A route the node already has: the same call on the same site, by its method and path, taking the same inputs.
/// The same call asked with other values (a sort order, a filter) is another route.
pub(crate) fn known(route: &Route) -> Option<Route> {
    let bare = |p: &str| p.split('?').next().unwrap_or_default().to_string();
    let names = |r: &Route| r.inputs.iter().map(|i| i.name.clone()).collect::<std::collections::BTreeSet<_>>();
    store::load_routes()
        .into_iter()
        .find(|r| r.site == route.site && r.method == route.method && bare(&r.path) == bare(&route.path) && names(r) == names(route))
}

/// The host's jar takes the cookies the node's browser would send it now: the session a route browsed again runs
/// with from then on.
pub(crate) fn refresh_jar(host: &str, site: &str) {
    let excluded = store::load_settings().excluded;
    if excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)) {
        return;
    }
    let jar_path = store::jar_path(host);
    let tokens = header_tokens(host);
    let held = crate::browse::cookies(site);
    let jar = unbrowse_learn::mint::jar_with(store::read_json(&jar_path, &unbrowse_files::JAR), &held, host, &tokens);
    if !jar.is_empty() {
        let _ = store::write_json(&jar_path, &unbrowse_files::JAR, &jar);
        // The browser is the truth for cookies, and for how far each goes: the reach of a cookie it holds set for
        // the site's domain is rewritten beside the jar with it, so a call sends each cookie where this browser
        // would — down the site, while a cookie set for the one host stays the jar's word alone. A browser holding
        // nothing changes neither, as `jar_with` has it.
        if !held.is_empty() {
            let scope = unbrowse_learn::mint::scopes_of(&held, host);
            let _ = store::write_json(&store::jar_scope_path(host), &unbrowse_files::JAR, &scope);
        }
    }
}

/// The names in `host`'s jar that are values its routes send in a header (a bearer token, an API key), not cookies.
fn header_tokens(host: &str) -> std::collections::HashSet<String> {
    store::load_routes()
        .into_iter()
        .filter(|r| r.site == host)
        .flat_map(|r| r.graph.steps.into_iter().flat_map(|s| s.fields))
        .filter_map(|f| match f.class {
            unbrowse_learn::graph::Class::Minted { name } if !matches!(f.loc, unbrowse_learn::slots::Loc::Cookie(_)) => Some(name),
            _ => None,
        })
        .collect()
}

/// The session the node keeps for `host`, for a walk's browser to start with: the cookies of its jar, each set where
/// the site set it (`jar_scope_path`), and none of its header tokens, which ride in headers. An agent that signed in by
/// browsing left it there (`refresh_jar`), so the page it then asks `unbrowse_do` about is walked signed in (spec §104).
/// Nothing when the owner keeps signed-in calls off.
pub(crate) fn kept_session(host: &str) -> Vec<unbrowse_learn::mint::SeedCookie> {
    if !store::load_settings().signed_in_calls {
        return Vec::new();
    }
    let jar: std::collections::BTreeMap<String, String> = store::read_json(&store::jar_path(host), &unbrowse_files::JAR);
    let scope: std::collections::BTreeMap<String, String> = store::read_json(&store::jar_scope_path(host), &unbrowse_files::JAR);
    let tokens = header_tokens(host);
    jar.into_iter()
        .filter(|(name, _)| !tokens.contains(name))
        .map(|(name, value)| unbrowse_learn::mint::SeedCookie { domain: scope.get(&name).cloned(), name, value })
        .collect()
}

/// Keeps a route learned from the owner's browsing: theirs alone, run with the session the browsing used (the
/// owner's cookies for its host, merged into the jar).
pub(crate) fn keep_browsed(mut route: Route, site: &str, who: &str, id: &str, eye: Sink) -> Result<Route, String> {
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
    try_the_page_later(&route);
    Ok(route)
}

/// A browsing log as a session: its actions and finished requests. A line still being written, or of a kind the
/// learner doesn't read, is skipped rather than failing the whole log.
pub(crate) fn browsed_session(raw: &str) -> Result<unbrowse_learn::session::Session, String> {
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
    let mut session = unbrowse_learn::session::Session::from_log(&whole).map_err(|e| format!("the browsing log didn't read: {e}"))?;
    chosen_as_sent(&mut session);
    Ok(session)
}

/// A choice in a select as the site gets it: the browser logs the option's label (`SAVINGS`) and the form sends its value
/// (`1`), so a call that carries it would never be matched. The option is read from the page the choice was made on.
fn chosen_as_sent(session: &mut unbrowse_learn::session::Session) {
    for i in 0..session.actions.len() {
        let a = &session.actions[i];
        let (Some(label), "select") = (a.value.as_deref(), a.kind.as_str()) else { continue };
        let at = a.t;
        let pages = session.trace.exchanges.iter().enumerate().rev().filter(|(n, e)| session.time_of(*n) <= at && e.response_mime.contains("html"));
        let sent = pages.filter_map(|(_, e)| e.response_body.as_deref()).find_map(|body| unbrowse_learn::page::option_value(body, label));
        if let Some(sent) = sent {
            session.actions[i].value = Some(sent);
        }
    }
}

/// What the call at `index` sent from a select nobody moved. A form sends every select it holds, so the account a transfer
/// comes from reaches the site though the agent only chose where it goes, and a route that held it fixed could never send
/// from another. A key the page offers as a select is the caller's to choose, with what the page had set as its default.
/// Hidden fields and a page's own tokens are no selects, so they stay as the walk found them.
fn left_as_set(trace: &Trace, index: usize, inputs: &[Input]) -> Vec<Input> {
    let pages: Vec<&str> = trace.exchanges[..index].iter().rev().filter(|e| e.response_mime.contains("html")).filter_map(|e| e.response_body.as_deref()).collect();
    unbrowse_learn::slots::slots(&trace.exchanges[index])
        .into_iter()
        .filter(|s| !matches!(s.loc, unbrowse_learn::Loc::Header(_) | unbrowse_learn::Loc::Cookie(_)))
        .filter_map(|s| Some((unbrowse_learn::graph::key_of(&s.loc)?, s.value)))
        .filter(|(key, value)| !inputs.iter().any(|i| i.name == *key || i.value == *value))
        .filter(|(key, _)| pages.iter().any(|p| unbrowse_learn::page::offers_a_choice(p, key)))
        .map(|(key, value)| Input::new(&key, &value))
        .collect()
}

/// What a flow of browsing comes to.
pub(crate) enum Outcome {
    /// A route: the call that sent what was typed (`by` "what was typed", sent at `at`), or for a flow that only
    /// read, the call that answered (`carries_page`: it sent the page's own inputs).
    /// `secrets`: what was typed that the walk shows the site only checks, still written as typed in the record.
    Route { route: Route, by: &'static str, notes: Vec<String>, at: f64, carries_page: bool, secrets: Vec<String> },
    /// Something was typed, but it left by no call the browser records.
    Unsent(String),
    /// Nothing to learn.
    Nothing(String),
}

/// What sent a typed value: a request of the trace, or a frame of the page's sockets.
#[derive(Clone, Copy)]
pub(crate) enum Sent {
    Call(usize),
    Frame(usize),
}

/// Whether a frame's text carries a value, as typed or as it would sit inside a JSON string.
pub(crate) fn frame_carries(data: &str, value: &str) -> bool {
    carries_text(data, value)
}

fn json_escaped(v: &str) -> String {
    let quoted = serde_json::to_string(v).unwrap_or_default();
    quoted[1..quoted.len().saturating_sub(1)].to_string()
}

/// The leading word of a frame, which many socket protocols name the frame's kind with (`MESG{…}`, `42["chat"…`
/// has none): how the answer to a frame is told from the rest of what the socket says.
pub(crate) fn frame_word(frame: &str) -> &str {
    let end = frame.find(|c: char| !(c.is_ascii_alphabetic() || c == '_')).unwrap_or(frame.len());
    &frame[..end]
}

/// The frame's kind from its pieces: the leading word of the text the route keeps, never of a caller's value.
pub(crate) fn frame_kind(pieces: &[crate::store::Piece]) -> String {
    match pieces.first() {
        Some(crate::store::Piece::Text { text }) if pieces.len() > 1 || !text.is_empty() => {
            let word = frame_word(text);
            // A word running into a caller's value is that value's start, not a kind.
            if word.len() == text.len() && pieces.len() > 1 { String::new() } else { word.to_string() }
        }
        _ => String::new(),
    }
}

/// Headers a page chose to open its socket with, which the route sends again: not the browser's own (its key, the
/// upgrade, compression it negotiates) and not its cookies, which come from the jar when the route runs.
pub(crate) fn chosen_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !matches!(
        n.as_str(),
        "host" | "connection" | "upgrade" | "sec-websocket-key" | "sec-websocket-version" | "sec-websocket-extensions" | "accept-encoding" | "cache-control" | "pragma" | "cookie"
    )
}

/// The caller's values in a frame: what was typed in the flow, and the ids in the page's own address (the chat,
/// the item the page is about), each named for the path word before it.
fn frame_values(session: &unbrowse_learn::session::Session, since: f64, until: f64, page: &str) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = session
        .actions
        .iter()
        .filter(|a| a.t > since && a.t <= until && matches!(a.kind.as_str(), "fill" | "type" | "select"))
        .filter_map(|a| {
            let name = a.field.clone().or_else(|| a.selector.clone())?;
            let value = a.value.clone().filter(|v| v.trim().len() >= 2)?;
            let secret = a.secret || kept_secret(session, &value, a.t, until);
            Some((name, value, secret))
        })
        .collect();
    out.extend(address_ids(page).into_iter().map(|(n, v)| (n, v, false)));
    let mut seen = std::collections::HashSet::new();
    out.retain(|(n, _, _)| seen.insert(n.clone()));
    out
}

/// The ids in a page's address (`/inbox/2193857599/`, `/p/1321463987/`), each named for the segment before it when
/// that is a word, else `id`.
pub(crate) fn address_ids(page: &str) -> Vec<(String, String)> {
    let Ok(u) = url::Url::parse(page) else { return Vec::new() };
    let segs: Vec<&str> = u.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
    segs.iter()
        .enumerate()
        .filter(|(_, seg)| seg.len() >= 4 && seg.chars().any(|c| c.is_ascii_digit()) && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .map(|(i, seg)| {
            let word = i.checked_sub(1).map(|j| segs[j]).filter(|p| p.len() >= 3 && p.chars().all(|c| c.is_ascii_alphabetic() || c == '-'));
            (word.unwrap_or("id").replace('-', "_"), seg.to_string())
        })
        .collect()
}

/// A frame's text as pieces: the caller's values where they sit, as typed or JSON-escaped, and the rest as it was.
fn pieces_of(text: &str, values: &[(String, String, bool)]) -> Vec<crate::store::Piece> {
    use crate::store::Piece;
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let found = values
            .iter()
            .flat_map(|(name, v, _)| [v.clone(), json_escaped(v)].into_iter().filter(|f| !f.is_empty()).map(move |f| (name, f)))
            .filter_map(|(name, f)| rest.find(&f).map(|at| (at, std::cmp::Reverse(f.len()), name.clone(), f)))
            .min();
        let Some((at, _, name, f)) = found else { break };
        if at > 0 {
            out.push(Piece::Text { text: rest[..at].to_string() });
        }
        out.push(Piece::Input { name });
        rest = &rest[at + f.len()..];
    }
    if !rest.is_empty() {
        out.push(Piece::Text { text: rest.to_string() });
    }
    out
}

/// A route from frame `j`, sent over a page's socket: the socket's address and chosen headers, the frames its
/// protocol opened with, and the frame with the caller's values in it.
fn socket_route(session: &unbrowse_learn::session::Session, j: usize, since: f64, until: f64, page: &str, goal: Option<&str>) -> Result<Route, Unread> {
    use crate::store::{Piece, RouteInput, SocketRoute};
    let frame = &session.sockets[j];
    let mine: Vec<&unbrowse_learn::SocketEvent> = session.sockets.iter().filter(|e| e.id == frame.id).collect();
    let open = mine.iter().rev().find(|e| e.kind == "open").ok_or(Unread::Earlier)?;
    let url = open.url.clone().ok_or("the socket's address wasn't recorded")?;
    let headers = mine.iter().rev().find(|e| e.kind == "handshake").map(|h| h.headers.iter().filter(|(k, _)| chosen_header(k)).cloned().collect()).unwrap_or_default();
    let first = |kind: &str| mine.iter().find(|e| e.kind == kind).map(|e| e.t);
    let server_first = match (first("received"), first("sent")) {
        (Some(r), Some(s)) => r < s,
        (r, _) => r.is_some(),
    };
    let values = frame_values(session, since, until, page);
    let carries_a_value = |d: &str| values.iter().any(|(_, v, _)| frame_carries(d, v));
    let opening = mine
        .iter()
        .filter(|e| e.kind == "sent" && e.opcode == 1 && e.t <= open.t + 3.0 && e.t < frame.t)
        .filter_map(|e| e.data.clone())
        .filter(|d| !carries_a_value(d))
        .collect();
    let text = frame.data.clone().unwrap_or_default();
    let pieces = pieces_of(&text, &values);
    let mut inputs: Vec<RouteInput> = Vec::new();
    for p in &pieces {
        if let Piece::Input { name } = p {
            if let (Some((_, v, secret)), false) = (values.iter().find(|(n, _, _)| n == name), inputs.iter().any(|i| &i.name == name)) {
                inputs.push(RouteInput { name: name.clone(), secret: *secret, default: (!secret).then(|| v.clone()), file: false, optional: false, options: Vec::new() });
            }
        }
    }
    let word = frame_kind(&pieces);
    let ws: url::Url = url.parse().map_err(|e| format!("the socket's address didn't read: {e}"))?;
    let site = url::Url::parse(page).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| ws.host_str().unwrap_or_default().to_string());
    let names: Vec<&str> = inputs.iter().map(|i| i.name.as_str()).collect();
    let id = hex::encode(&Keccak256::digest(format!("WS {}{} {word} {}", ws.host_str().unwrap_or_default(), ws.path(), names.join(",")).as_bytes())[..8]);
    let what = match goal.filter(|g| !g.trim().is_empty()) {
        Some(g) => g.trim().to_string(),
        None => format!("Send {} over the socket on {}", if word.is_empty() { "a message".to_string() } else { word.clone() }, site_of(&site)),
    };
    Ok(Route {
        paging: None,
        tried_page: false,
        page_tries: store::PageTries::default(),
        asked: Vec::new(),
        id,
        site,
        what,
        method: "WS".into(),
        path: format!("{}{} {word}", ws.host_str().unwrap_or_default(), ws.path()),
        root: page.to_string(),
        inputs,
        steps: 1,
        browser_assisted: false,
        write: true,
        provisional: true,
        learned_at: store::now(),
        stats: Default::default(),
        listing: None,
        yours: true,
        local: None,
        socket: Some(SocketRoute { url, headers, opening, server_first, frame: pieces }),
        fetched: None,
        share: None,
        fields: Vec::new(),
        judged: Default::default(),
        graph: unbrowse_learn::Graph { steps: Vec::new(), provisional: true, page_origin: None, ..unbrowse_learn::Graph::default() },
    })
}

/// A route's name when nobody gave one: what the call does, read from its own path, and where.
pub(crate) fn name_of(e: &Exchange, write: bool) -> String {
    let words: Vec<String> = e
        .url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphabetic() || c == '-' || c == '_'))
        .map(|s| s.replace(['-', '_'], " "))
        .collect();
    let tail = words[words.len().saturating_sub(3)..].join(" ");
    let site = site_of(e.url.host_str().unwrap_or_default());
    format!("{} {} on {site}", if write { "Send" } else { "Read" }, if tail.is_empty() { "the page".to_string() } else { tail })
}

/// The pick, from the flow of a browsed session: after `since`, up to `until`. Each value typed in the flow is sent
/// by the first call after it that carries it (and after `sent`, the last send already learned); the route is the
/// latest such send. A flow that typed nothing was reading: its page's own inputs (the query, a searched path) are
/// the route's, and the call that answers is scored by the same rule as a walk (or the decision model). What was
/// typed and left by no recorded call (a socket, a form never submitted) is said in the notes, and a flow whose
/// typing all left that way has nothing to learn.
#[allow(clippy::too_many_arguments)]
pub(crate) fn learn_from_session(
    session: &unbrowse_learn::session::Session,
    site: &str,
    goal: Option<&str>,
    since: f64,
    sent: f64,
    until: f64,
    id: &str,
    eye: Sink,
    known_page: Option<&str>,
) -> Result<Outcome, Unread> {
    let trace = &session.trace;
    let within = |t: f64| t > since && t <= until;
    // The page the flow is on: the last one opened, in the part of the log read, else the one the node noted when it
    // was opened (`known_page`); the site's front page only when neither is known.
    let page = session
        .actions
        .iter()
        .rev()
        .find(|a| a.kind == "navigate" && within(a.t))
        .or_else(|| session.actions.iter().rev().find(|a| a.kind == "navigate" && a.t <= until))
        .and_then(|a| a.value.clone())
        .or_else(|| known_page.map(String::from))
        .unwrap_or_else(|| format!("https://{site}/"));
    let door = trace.door(site);
    let in_flow = |i: usize| within(session.time_of(i));
    let typed: Vec<&unbrowse_learn::Action> = session
        .actions
        .iter()
        .filter(|a| within(a.t) && matches!(a.kind.as_str(), "fill" | "type" | "select") && !a.secret)
        .filter(|a| a.value.as_deref().is_some_and(|v| v.trim().len() >= 2))
        .collect();
    // A page only opened, that the site doesn't have or sent elsewhere, teaches nothing: the same as a walk of it.
    if typed.is_empty() {
        let flow = Trace { exchanges: trace.exchanges.iter().enumerate().filter(|(i, _)| in_flow(*i)).map(|(_, e)| e.clone()).collect(), inputs: Vec::new() };
        if let Some(why) = not_the_page(&flow, &page) {
            return Ok(Outcome::Nothing(why));
        }
    }
    // What sent each typed value: the first request after it that carries it, or the first frame the page sent
    // over a socket with it, whichever went first.
    let when = |s: Sent| match s {
        Sent::Call(i) => session.time_of(i),
        Sent::Frame(j) => session.sockets[j].t,
    };
    // The pages the flow was on, as a beacon reports them: an ad bid or an analytics hit carries the page's address,
    // and with it whatever the page's address holds (the search typed into it), but it reports the page, it didn't
    // send what was typed.
    let pages: Vec<String> = (0..trace.exchanges.len())
        .filter(|&i| trace.exchanges[i].is_main_document() && session.time_of(i) <= until)
        .filter_map(|i| page_address(trace.exchanges[i].url.as_str()))
        .chain(page_address(&page))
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
        let off_site = e.url.host_str().is_some_and(|h| !unbrowse_learn::identity::on_site(h, site));
        let root = matches!(e.url.path(), "" | "/");
        let no_answer = e.response_body.as_deref().map(|b| b.trim().is_empty()).unwrap_or(true);
        e.method.eq_ignore_ascii_case("POST") && off_site && root && no_answer
    };
    let send_of = |a: &unbrowse_learn::Action| -> Option<Sent> {
        let value = a.value.clone().unwrap_or_default();
        let call = (0..trace.exchanges.len()).find(|&i| {
            let (e, t) = (&trace.exchanges[i], session.time_of(i));
            t >= a.t && t > sent && t <= until && !door.contains(&i) && !e.is_asset() && e.status < 400 && carries(e, std::slice::from_ref(&value)) && !reports_a_page(e) && !reports_an_event(e, site) && !reporting(e)
        });
        let frame = session.sockets.iter().position(|f| {
            f.kind == "sent" && f.opcode == 1 && f.t >= a.t && f.t > sent && f.t <= until && f.data.as_deref().is_some_and(|d| frame_carries(d, &value))
        });
        match (call.map(Sent::Call), frame.map(Sent::Frame)) {
            (Some(c), Some(f)) => Some(if when(f) < when(c) { f } else { c }),
            (c, f) => c.or(f),
        }
    };
    let sends: Vec<(&unbrowse_learn::Action, Option<Sent>)> = typed.iter().map(|a| (*a, send_of(a))).collect();
    let field = |a: &unbrowse_learn::Action| a.field.clone().or_else(|| a.selector.clone()).unwrap_or_else(|| "a field".into());
    let latest = sends.iter().filter_map(|(_, s)| *s).max_by(|x, y| when(*x).total_cmp(&when(*y)));
    let unsent: Vec<String> = sends.iter().filter(|(a, s)| s.is_none() && latest.is_none_or(|l| a.t > when(l))).map(|(a, _)| field(a)).collect();
    let mut notes: Vec<String> =
        unsent.iter().map(|f| format!("what was typed into {f} left by nothing the browser recorded (never sent, or sent in a form it can't read), so it isn't part of the route")).collect();
    notes.dedup();
    if let Some(Sent::Frame(j)) = latest {
        let route = socket_route(session, j, since, until, &page, goal)?;
        eye(Eye::Picked { walk: id.to_string(), index: j, method: "WS".into(), host: route.site.clone(), path: route.path.clone(), by: "what was typed", reasons: vec!["it sent the latest thing typed, over the page's socket".into()] });
        let secrets = unnamed(frame_values(session, since, until, &page).into_iter().filter(|(_, _, secret)| *secret).map(|(_, v, _)| v));
        return Ok(Outcome::Route { route, by: "what was typed", notes, at: session.sockets[j].t, carries_page: false, secrets });
    }
    let latest = latest.map(|s| match s {
        Sent::Call(i) => i,
        Sent::Frame(_) => unreachable!("a frame returned above"),
    });
    let page_inputs = walk_inputs(&page, &path_inputs(&page, goal.unwrap_or_default(), trace).0);
    let (index, by, reasons) = match latest {
        Some(i) => (i, "what was typed", vec!["it sent the latest thing typed".to_string()]),
        None if !typed.is_empty() => {
            return Ok(Outcome::Unsent(format!(
                "nothing typed in this flow left the browser by anything it records: {} was never sent, or went in a form the browser can't read, so there's no route to keep",
                unsent.join(", ")
            )))
        }
        None => {
            let values: Vec<String> = page_inputs.iter().map(|i| i.value.clone()).filter(|v| !unbrowse_learn::slots::bound_by_key(v)).collect();
            let mut view = view_of(id, &page, site, trace, 0);
            // Of the pages, only the one the flow opened was read: a page the site went to by itself meanwhile (a
            // chat it opened, a frame) answers nothing the agent read.
            let opened = url::Url::parse(&page).ok().map(|u| (u.host_str().map(String::from), u.path().trim_end_matches('/').to_string()));
            let is_opened = |e: &Exchange| opened.as_ref().is_some_and(|(h, p)| e.url.host_str().map(String::from) == *h && e.url.path().trim_end_matches('/') == p);
            view.candidates.retain(|c| in_flow(c.index) && (!c.page || is_opened(&trace.exchanges[c.index])));
            pass_over(&mut view, trace, &rejected_calls(&page, goal));
            if view.candidates.is_empty() {
                return Ok(Outcome::Nothing("the browsing made no call that answers with data".into()));
            }
            let read: Vec<String> = session.actions.iter().filter(|a| a.kind == "read" && within(a.t)).filter_map(|a| a.value.clone()).collect();
            let scores = rule_scores(trace, &view, goal.unwrap_or_default(), &values, &read);
            let at = |i: usize| view.candidates.iter().find(|c| c.index == i);
            eye(Eye::Scored {
                walk: id.to_string(),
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
            // A page read for a stated goal keeps only a call whose answer answers it (`fails_goal`); with no goal
            // stated, what was read off the page says which call filled it. Either way the call's answer says something
            // the page showed: the page the flow opened, as its document was served, and what the agent read off it
            // (`shows_nothing`).
            let shown = page_shown((0..trace.exchanges.len()).filter(|&i| in_flow(i) && is_opened(&trace.exchanges[i])).map(|i| &trace.exchanges[i]), &page, &read);
            // A call the page's own script spells, answering with data, is what the page shows: its document scores higher
            // for being the page, and replayed alone is the empty table the script fills. The script asked for it, so the
            // pieces of the page's address say nothing of it (a file name is no subject, and nothing to send): it is held
            // to what the goal asks, and to what the page's query asked.
            let fills = |i: usize| !trace.exchanges[i].is_main_document() && trace.exchanges[i].json_body().is_some() && shown.asks_for(&trace.exchanges[i]);
            let queried = asked_values(&page, &[]);
            let passes = |i: usize| {
                goal.is_none_or(|g| {
                    let (about, asked) = if fills(i) { ("", &queried) } else { (page.as_str(), &values) };
                    fails_goal(&trace.exchanges[i], g, about, asked, &landed(trace), trace).is_none()
                }) && shows_nothing(&trace.exchanges[i], &shown, site, &values).is_none()
            };
            // With a goal, the rule picks as a walk's does (`rule_pick`): by what each answer holds of the goal (records
            // that say back what was asked over a call that only scores higher), not by score alone.
            let ruled = goal.and_then(|g| rule_pick(trace, &view, g, &values, scores.clone()).ok()).filter(|(i, _)| passes(*i));
            // Over the page, the call that fills it, when one holds what the goal asks.
            let filler = scores.iter().find(|c| !c.2 && fills(c.1) && passes(c.1)).map(|c| (c.1, c.3.clone()));
            let ruled = match (ruled, filler) {
                (Some((i, _)), Some(call)) if trace.exchanges[i].is_main_document() => Some(call),
                (ruled, _) => ruled,
            };
            match goal.and_then(|g| model_pick(trace, &view, g, &values)).filter(|&i| passes(i)) {
                Some(i) => (i, "the decision model", vec!["the decision model was confident it answers the goal".to_string()]),
                None => match ruled {
                    Some((i, reasons)) => (i, "the rule", reasons),
                    None => {
                        let passing: Vec<_> = scores.into_iter().filter(|s| !s.2 && passes(s.1)).collect();
                        let best = passing.iter().position(|s| fills(s.1)).unwrap_or(0);
                        match passing.into_iter().nth(best) {
                            Some((_, i, _, reasons)) => (i, "the rule", reasons),
                            None => return Ok(Outcome::Nothing("the browsing made no call whose answer answers the goal".into())),
                        }
                    }
                },
            }
        }
    };
    let Some(picked) = trace.exchanges.get(index) else { return Ok(Outcome::Nothing("the pick names no call the browsing made".into())) };
    let c = candidate(index, picked);
    eye(Eye::Picked { walk: id.to_string(), index, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), by, reasons });
    // The route is this flow, up to the target. What came before it (logging in, looking around) is the owner's
    // session: its values come from the jar, never from replaying it. Its inputs are what was typed in the flow, or
    // for a page that was only read, the page's own inputs; never every address visited.
    let flow: Vec<usize> = (0..=index).filter(|&i| in_flow(i)).collect();
    let Some(last) = flow.len().checked_sub(1) else { return Ok(Outcome::Nothing("the pick is outside this flow".into())) };
    let inputs = if by == "what was typed" {
        session
            .actions
            .iter()
            .filter(|a| within(a.t) && matches!(a.kind.as_str(), "fill" | "type" | "select"))
            .filter_map(|a| {
                let name = a.field.clone().or_else(|| a.selector.clone())?;
                let value = a.value.clone()?;
                Some(unbrowse_learn::Input { secret: a.secret || kept_secret(session, &value, a.t, until), name, value })
            })
            .collect()
    } else {
        page_inputs.clone()
    };
    let target = &trace.exchanges[index];
    let carries_page = carries(target, &page_inputs.iter().map(|i| i.value.clone()).collect::<Vec<_>>()) && !page_inputs.is_empty();
    // The page the flow opened is the one it acted on, so the address it was opened at names the thing acted on:
    // its ids are the caller's to choose (which item to message, which order to change). The page the browser
    // landed on is fetched from that address again; a site that redirects a short address to a long one does so
    // for the route too.
    let mut inputs = inputs;
    if by == "what was typed" {
        for (name, value) in address_ids(&page) {
            if !inputs.iter().any(|i| i.name == name || i.value == value) {
                inputs.push(unbrowse_learn::Input::new(&name, &value));
            }
        }
        let left = left_as_set(trace, index, &inputs);
        inputs.extend(left);
    }
    let opened = url::Url::parse(&page).ok();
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
    if let Ok(opened) = url::Url::parse(&page) {
        if target.is_main_document() && unbrowse_learn::answer::detour(&opened, &target.url) {
            return Ok(Outcome::Nothing(format!("the site sent the page to {} instead, naming it to come back to (a sign-in or a wall): nothing to learn", target.url.path())));
        }
    }
    let mut route = route_of(&upto, last, goal.unwrap_or_default(), &page, false)?;
    if goal.is_none_or(|g| g.trim().is_empty()) {
        route.what = name_of(target, route.write);
    }
    Ok(Outcome::Route { route, by, notes, at: session.time_of(index), carries_page, secrets })
}

/// The secrets among `values` the record still holds as typed: not already a name the engine or the vault gave it.
pub(crate) fn unnamed(values: impl Iterator<Item = String>) -> Vec<String> {
    values.filter(|v| !v.starts_with("secret:") && !crate::vault::is_ref(v)).collect()
}
