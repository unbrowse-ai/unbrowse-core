//! A flow's place in the site's browsing log: where each session's flow starts, the step that ends it, and the log read
//! back from a mark.

use std::sync::Mutex;

use unbrowse_learn::identity::site_of;

use crate::sync::Locked;
use super::session::browsed_from;

/// Where each browsing session's flow on a site starts, when that is later than the site's: (site, session, time).
/// Memory only: a restart falls back on the site's mark, and what is read twice is known already (`known`).
static FLOWS: Mutex<Vec<(String, String, f64)>> = Mutex::new(Vec::new());

const FLOWS_KEPT: usize = 512;

/// Where `session`'s own flow on `site` starts; 0 when nothing but the site's mark says.
pub(crate) fn flow_of(site: &str, session: &str) -> f64 {
    FLOWS.locked().iter().find(|(s, w, _)| s == site && w == session).map_or(0.0, |(.., t)| *t)
}

/// A step that would end a flow, as it was when the step started: the flow ends only once the step has left the page.
pub(crate) struct Leaving {
    pub(crate) site: String,
    pub(crate) session: String,
    pub(crate) end: Marks,
    /// The page the session's tab was on.
    pub(crate) page: Option<String>,
}

/// Notes that `session` is about to leave what it browsed on `site`, at `end`. The place in the log is taken here, before
/// the step can add to it: a request of the old page may land after the step, and is read again from a little before.
pub(crate) fn leaving(site: &str, session: &str, end: f64) -> Leaving {
    let site = site_of(site);
    let page = crate::browse::page_url(&site, Some(&crate::browse::tab_of(session)));
    Leaving { end: Marks::ended(&site, end), site, session: session.to_string(), page }
}

impl Leaving {
    /// The step is over. It left the page when it says so, or when its tab is elsewhere whatever it said: a command that
    /// timed out may have done its work. One that was refused, or never reached the browser, left nothing, and what comes
    /// next is still this flow.
    pub fn over(self, done: bool) {
        let now = crate::browse::page_url(&self.site, Some(&crate::browse::tab_of(&self.session)));
        if left_the_page(done, self.page.as_deref(), now.as_deref()) {
            self.ended();
        }
    }

    /// Ends the session's flow. Another session's goes on: the site's mark moves only when nobody else acted since it
    /// was set, or their flow would lose its start.
    pub(crate) fn ended(self) {
        let mut flows = FLOWS.locked();
        flows.retain(|(s, w, _)| !(*s == self.site && *w == self.session));
        flows.push((self.site.clone(), self.session.clone(), self.end.flow));
        let n = flows.len();
        if n > FLOWS_KEPT {
            flows.drain(..n - FLOWS_KEPT);
        }
        drop(flows);
        if !crate::browse::others_acted(&self.site, &self.session, Marks::read(&self.site).flow) {
            self.end.write(&self.site);
        }
    }
}

/// Whether a step left the page: it says it did, or the tab isn't on the page it was.
pub(crate) fn left_the_page(done: bool, before: Option<&str>, after: Option<&str>) -> bool {
    done || before != after
}

/// Where a site's browsing stands for the learner, kept beside its log: the flow starts after `flow`, and a call
/// that sent what was typed counts only after `sent` (the last one learned). `at` is how long the log was when the
/// flow mark was set: nothing much before it is read again.
pub(crate) struct Marks {
    pub(crate) flow: f64,
    pub(crate) sent: f64,
    pub(crate) at: u64,
}

impl Marks {
    pub(crate) fn path(site: &str) -> std::path::PathBuf {
        crate::browse::capture_dir().join(format!("{}.flow", crate::browse::session_of(site)))
    }

    pub(crate) fn read(site: &str) -> Self {
        let text = std::fs::read_to_string(Self::path(site)).unwrap_or_default();
        let mut n = text.split_whitespace().filter_map(|w| w.parse::<f64>().ok());
        let flow = n.next().unwrap_or(0.0);
        let sent = n.next().unwrap_or(flow);
        Marks { flow, sent, at: n.next().map(|a| a as u64).unwrap_or(0) }
    }

    /// Keeps these marks, moved on from what is on disk and never back: a learn reads the marks, works for a while, and
    /// writes them, and in between the owner may have taken the page (`end_flow`). Written back as read, that cut would be
    /// undone and the owner's typing read into the next route. Written whole, since a learn reading half of it starts over.
    pub(crate) fn write(&self, site: &str) {
        let was = Self::read(site);
        let path = Self::path(site);
        let part = path.with_extension("flow.part");
        // `at` is a place in the log, which a secret taken out of it can shorten: it goes with the flow it marks.
        let at = if self.flow < was.flow { was.at } else { self.at };
        let text = format!("{} {} {at}", self.flow.max(was.flow), self.sent.max(was.sent));
        if std::fs::write(&part, text).is_ok() {
            let _ = std::fs::rename(&part, &path);
        }
    }

    /// The flow ends at `end`: the next one starts there, and its reading starts where the log is now.
    pub(crate) fn ended(site: &str, end: f64) -> Self {
        Marks { flow: end, sent: end, at: std::fs::metadata(log_of(site)).map(|m| m.len()).unwrap_or(0) }
    }
}

/// Ends `site`'s flow now: the learner's next flow starts here, and nothing before it is read with what comes after.
/// For a stretch of browsing that is the owner's alone (`hands`), never a route's.
pub(crate) fn end_flow(site: &str) {
    let site = site_of(site);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Marks::ended(&site, now).write(&site);
}

pub(crate) fn log_of(site: &str) -> std::path::PathBuf {
    crate::browse::capture_dir().join(format!("{}.jsonl", crate::browse::session_of(site)))
}

/// How far before a flow mark's place in the log reading starts again: lines land when their request settles, so a
/// request that started just before the mark may sit a little earlier in the file than the mark's place.
const REREAD: u64 = 4 << 20;

/// Learns from the site's browsing read from the mark's place in the log, and from further back when what the flow
/// needs began earlier: a socket opened on a page long before the frame sent over it.
pub(crate) fn from_log<T>(site: &str, at: u64, learn: impl Fn(&unbrowse_learn::session::Session) -> Result<T, Unread>) -> Result<T, String> {
    read_back(at, |start| learn(&browsed_from(site, start)?))
}

/// `read` from `at` less each of the distances back, until it stops needing more of the log.
pub(crate) fn read_back<T>(at: u64, read: impl Fn(u64) -> Result<T, Unread>) -> Result<T, String> {
    let mut tried = None;
    for back in [REREAD, 64 << 20, u64::MAX] {
        let start = at.saturating_sub(back);
        if tried == Some(start) {
            break;
        }
        tried = Some(start);
        match read(start) {
            Err(Unread::Earlier) => continue,
            Err(Unread::Failed(e)) => return Err(e),
            Ok(r) => return Ok(r),
        }
    }
    Err("the socket opened before the browsing read; open the page again".into())
}

/// Why browsing read from the log taught nothing.
#[derive(Debug)]
pub(crate) enum Unread {
    /// What the flow needs began before the part of the log read: the socket's opening, for a frame sent over it.
    Earlier,
    Failed(String),
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Unread::Earlier => "the socket opened before the browsing read",
            Unread::Failed(why) => why,
        })
    }
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        Unread::Failed(why)
    }
}

impl From<&str> for Unread {
    fn from(why: &str) -> Self {
        Unread::Failed(why.to_string())
    }
}
