//! What a page sends over its socket: the frames that carry what was typed, and the route that sends them again.

use sha3::{Digest, Keccak256};
use unbrowse_learn::trace::{carries_text, Exchange};
use unbrowse_learn::identity::site_of;

use crate::store::{self, Route};

use super::*;

/// What sent a typed value: a request of the trace, or a frame of the page's sockets.
#[derive(Clone, Copy)]
pub(super) enum Sent {
    Call(usize),
    Frame(usize),
}

/// Whether a frame's text carries a value, as typed or as it would sit inside a JSON string.
pub fn frame_carries(data: &str, value: &str) -> bool {
    carries_text(data, value)
}

pub(super) fn json_escaped(v: &str) -> String {
    let quoted = serde_json::to_string(v).unwrap_or_default();
    quoted[1..quoted.len().saturating_sub(1)].to_string()
}

/// The leading word of a frame, which many socket protocols name the frame's kind with (`MESG{…}`, `42["chat"…`
/// has none): how the answer to a frame is told from the rest of what the socket says.
pub fn frame_word(frame: &str) -> &str {
    let end = frame.find(|c: char| !(c.is_ascii_alphabetic() || c == '_')).unwrap_or(frame.len());
    &frame[..end]
}

/// The frame's kind from its pieces: the leading word of the text the route keeps, never of a caller's value.
pub fn frame_kind(pieces: &[crate::store::Piece]) -> String {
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
pub fn chosen_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !matches!(
        n.as_str(),
        "host" | "connection" | "upgrade" | "sec-websocket-key" | "sec-websocket-version" | "sec-websocket-extensions" | "accept-encoding" | "cache-control" | "pragma" | "cookie"
    )
}

/// The caller's values in a frame: what was typed in the flow, and the ids in the page's own address (the chat,
/// the item the page is about), each named for the path word before it.
pub(super) fn frame_values(session: &unbrowse_learn::session::Session, since: f64, until: f64, page: &str) -> Vec<(String, String, bool)> {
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
pub(super) fn address_ids(page: &str) -> Vec<(String, String)> {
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
pub(super) fn pieces_of(text: &str, values: &[(String, String, bool)]) -> Vec<crate::store::Piece> {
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
pub(super) fn socket_route(session: &unbrowse_learn::session::Session, j: usize, since: f64, until: f64, page: &str, goal: Option<&str>) -> Result<Route, String> {
    use crate::store::{Piece, RouteInput, SocketRoute};
    let frame = &session.sockets[j];
    let mine: Vec<&unbrowse_learn::SocketEvent> = session.sockets.iter().filter(|e| e.id == frame.id).collect();
    let open = mine.iter().rev().find(|e| e.kind == "open").ok_or(OPENED_EARLIER)?;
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
                inputs.push(RouteInput { name: name.clone(), secret: *secret, default: (!secret).then(|| v.clone()), file: false });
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
        graph: unbrowse_learn::Graph { steps: Vec::new(), provisional: true },
    })
}

/// A route's name when nobody gave one: what the call does, read from its own path, and where.
pub(super) fn name_of(e: &Exchange, write: bool) -> String {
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
