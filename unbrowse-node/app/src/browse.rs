//! The node's browser, driven by hand: an agent that has to act on a page (log in, fill a form, send a message)
//! opens, reads, clicks and types through the node, never a browser of its own. Every action runs in the node's
//! browser, in the site's own profile, with capture on, so the flow is the node's to learn from
//! (`learn::learn_auto`): the call the agent's typing set off becomes a route, and the logins it used stay here.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use unbrowse_learn::identity::{at_or_under, on_site, same_site, site_of};

use crate::store::{self, Activity};
use crate::sync::Locked;

/// What an agent may ask the browser to do: the page-driving commands, never the ones that pick another browser,
/// profile or session.
const COMMANDS: &[&str] = &[
    "open", "goto", "navigate", "snapshot", "click", "dblclick", "fill", "type", "press", "select", "check", "uncheck",
    "hover", "focus", "scroll", "scrollintoview", "upload", "get", "is", "find", "wait", "back", "forward", "reload",
    "eval", "screenshot", "close",
];

/// The flags each command reads, as the browser reads them for that command. A flag means what its command makes of
/// it (`-d` is a snapshot's depth, and a download's path to a wait), and the browser takes any other flag, anywhere in
/// the command, as one that launches the browser some other way.
const FLAGS: &[(&str, &[&str])] = &[
    ("snapshot", &["-i", "--interactive", "-c", "--compact", "-d", "--depth", "-s", "--selector", "--full"]),
    ("scroll", &["-s", "--selector"]),
    ("screenshot", &["--full", "--annotate"]),
    ("wait", &["--text", "--url", "--load", "--fn", "--timeout"]),
    ("find", &["--name", "--exact"]),
    ("eval", &["--timeout"]),
];

/// What the commands that ask the page something may ask: the page's own facts, never the browser's (its DevTools
/// address is the whole browser, every command the node holds back included).
const ASKS: &[(&str, &[&str])] = &[
    ("get", &["text", "html", "value", "attr", "url", "title", "count", "box", "styles"]),
    ("is", &["visible", "enabled", "checked"]),
    ("find", &["role", "text", "label", "placeholder", "alt", "title", "testid", "first", "last", "nth"]),
];

/// Whether a command runs a script of the agent's in the page: `eval`, and a wait on a script's answer.
pub fn runs_script(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("eval") => true,
        Some("wait") => args.iter().any(|a| a == "--fn" || a == "-f"),
        _ => false,
    }
}

/// The site each browsing session last browsed, for a command that names none: (session, site), newest last.
static LAST: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// How many sessions' last sites are kept: a client that makes a session per run never grows it past this.
const LAST_KEPT: usize = 512;

/// A session's tab in a site's browser, as the node notes it: which tab, whose, and when it last acted.
struct Held {
    site: String,
    tab: String,
    /// The browsing session the tab is; empty for a tab the browser had open when the node first looked (it restarted
    /// since).
    session: String,
    at: std::time::Instant,
}

/// The tabs sessions hold in each site's browser, the one that acted last at the end: the owner's window shows a
/// site's last one. Kept in memory only: a node that restarts finds the browsers' tabs by name again ([`sweep`]).
static TABS: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// How long a session's tab may sit unused before the node closes it: a client that went away without closing its
/// tab (an MCP session, an SDK client) leaves no page open for good.
const TAB_IDLE: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// The most sessions' tabs one site's browser holds. A new session past it takes the place of the one that has gone
/// longest without acting.
const TABS_PER_SITE: usize = 8;

/// How often the node looks over a site's tabs for ones gone idle, at most.
pub(crate) const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The tab a browsing session has in each site's browser. A session is one agent's own run of commands
/// (`api::browse_session`: the agent's key, and the MCP session or the session it names); it gets its own tab in the
/// site's browser the first time it acts there, and every command it gives acts on that tab. Tabs share the site's
/// profile, so a login holds across sessions; the page is each session's own. A tab's name is drawn from the session
/// and says nothing of it.
pub fn tab_of(session: &str) -> String {
    use sha3::{Digest, Keccak256};
    format!("u{}", hex::encode(&Keccak256::digest(session.as_bytes())[..8]))
}

/// Brings `session`'s tab on `site` to the front, the one the owner's window shows, as for an agent asking them: it
/// is noted as the tab that acted on `site`'s browser last.
pub fn to_front(site: &str, session: &str) {
    let tab = tab_of(session);
    let mut tabs = TABS.locked();
    tabs.retain(|h| !(h.site == site && h.tab == tab));
    tabs.push(Held { site: site.to_string(), tab, session: session.to_string(), at: std::time::Instant::now() });
}

/// The tab of `site`'s browser the owner sees: the one whose session acted there last.
pub fn front_tab(site: &str) -> Option<String> {
    TABS.locked().iter().rev().find(|h| h.site == site).map(|h| h.tab.clone())
}

/// Which of a site's sessions' tabs close before the tab `tab` acts: each that has gone [`TAB_IDLE`] without acting,
/// and, when `tab` is new and the browser holds [`TABS_PER_SITE`] already, the ones that have gone longest without
/// acting until there is room. `open` is each open tab with how long it has gone without acting. Never `tab`
/// itself, nor `asked` (the tab an ask waiting on the owner is about). With no `tab`, nothing is about to act, so only
/// the idle ones close.
fn to_close(open: &[(String, std::time::Duration)], tab: Option<&str>, asked: Option<&str>) -> Vec<String> {
    let mut stay: Vec<&(String, std::time::Duration)> = open.iter().filter(|(t, _)| Some(t.as_str()) != tab).collect();
    let mut close: Vec<String> = Vec::new();
    stay.retain(|(t, idle)| {
        let idle_out = *idle >= TAB_IDLE && Some(t.as_str()) != asked;
        if idle_out {
            close.push(t.clone());
        }
        !idle_out
    });
    if tab.is_some_and(|tab| !open.iter().any(|(t, _)| t == tab)) {
        stay.sort_by_key(|(_, idle)| std::cmp::Reverse(*idle));
        for (t, _) in stay.iter() {
            // The tabs left open, which the new one joins.
            if open.len() - close.len() < TABS_PER_SITE {
                break;
            }
            if Some(t.as_str()) != asked {
                close.push(t.clone());
            }
        }
    }
    close
}

/// Whether closing `going`, the idle tabs, closes the site's browser: nothing is about to act there (`tab`), and they
/// are every tab it has (`every`, the node's heal tab among them). A browser refuses to close its last tab, so the
/// browser itself is closed instead.
fn closes_the_browser(every: &[String], going: &[String], tab: Option<&str>) -> bool {
    tab.is_none() && !going.is_empty() && every.iter().all(|l| going.contains(l))
}

/// Looks over `site`'s browser before the tab `tab` acts there: closes the sessions' tabs that went idle, and makes
/// room under the cap for a new one ([`to_close`]). At most once a [`SWEEP_EVERY`], and always before a new tab is
/// made.
fn sweep(site: &str, tab: Option<&str>) {
    static SWEPT: Mutex<Vec<(String, std::time::Instant)>> = Mutex::new(Vec::new());
    let new = tab.is_some_and(|tab| !TABS.locked().iter().any(|h| h.site == site && h.tab == tab));
    {
        let mut swept = SWEPT.locked();
        let due = swept.iter().find(|(s, _)| s == site).is_none_or(|(_, at)| at.elapsed() >= SWEEP_EVERY);
        if !(new || due) || !running(site) {
            return;
        }
        swept.retain(|(s, _)| s != site);
        swept.push((site.to_string(), std::time::Instant::now()));
    }
    let Some(labels) = tab_labels(site) else { return };
    let every = labels.clone();
    let heal = heal_tab();
    let now = std::time::Instant::now();
    let open: Vec<(String, std::time::Duration)> = {
        let mut tabs = TABS.locked();
        labels
            .into_iter()
            .filter(|l| *l != heal)
            .map(|l| {
                // A tab the node has no note of (it restarted since) counts from now.
                if !tabs.iter().any(|h| h.site == site && h.tab == l) {
                    tabs.insert(0, Held { site: site.to_string(), tab: l.clone(), session: String::new(), at: now });
                }
                let idle = tabs.iter().find(|h| h.site == site && h.tab == l).map_or(std::time::Duration::ZERO, |h| now.duration_since(h.at));
                (l, idle)
            })
            .collect()
    };
    let asked = crate::hands::asking_tab(site);
    let going = to_close(&open, tab, asked.as_deref());
    // A browser never closes its last tab, so a page handed to an agent that never came back would keep the site's
    // browser running for good: with nothing about to act, the browser whose every tab went idle closes whole.
    if closes_the_browser(&every, &going, tab) {
        let last = going[0].clone();
        if run(site, Some(last.as_str()), &["close"]).is_ok_and(|o| o.status.success()) {
            closed(&sockets(), site);
            OPENED.locked().retain(|s| s != site);
            let sessions: Vec<String> = TABS.locked().iter().filter(|h| h.site == site && !h.session.is_empty()).map(|h| h.session.clone()).collect();
            TABS.locked().retain(|h| h.site != site);
            scripts_closed(site, None);
            for session in sessions {
                forget_session(site, &session);
            }
        }
        return;
    }
    for t in going {
        if run(site, None, &["tab", "close", t.as_str()]).is_ok_and(|o| o.status.success()) {
            let idled = open.iter().any(|(l, idle)| *l == t && *idle >= TAB_IDLE);
            tab_taken(site, &t, idled);
        }
    }
}

/// The node closed `tab` of `site` itself: nobody asked, so its session is told at its next command (`tab_taken_from`),
/// and everything noted of it goes.
fn tab_taken(site: &str, tab: &str, idled: bool) {
    let mut tabs = TABS.locked();
    let session = tabs.iter().find(|h| h.site == site && h.tab == tab).map(|h| h.session.clone()).unwrap_or_default();
    tabs.retain(|h| !(h.site == site && h.tab == tab));
    drop(tabs);
    scripts_closed(site, Some(tab));
    if !session.is_empty() {
        forget_session(site, &session);
        forget_learned(site, &session);
    }
    let why = if idled { format!("went {} minutes without a command", TAB_IDLE.as_secs() / 60) } else { format!("was the one unused longest when {site}'s browser, which holds {TABS_PER_SITE}, needed room for another session") };
    let mut taken = TAKEN.locked();
    taken.retain(|(t, _)| t != tab);
    taken.push((tab.to_string(), format!("this session's tab in {site}'s browser was closed: it {why}. Its page is gone: open the page again")));
    let n = taken.len();
    if n > TAKEN_KEPT {
        taken.drain(..n - TAKEN_KEPT);
    }
    drop(taken);
    store::log_activity(&Activity {
        at: store::now(),
        who: "Node".into(),
        site: site.to_string(),
        what: format!("Closed a tab that {why}"),
        kind: "browse".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
}

/// The tabs the node closed itself, and why: what their sessions hear. Without it a session's next command would make
/// a new, empty tab under the same name and answer from that as if nothing had happened.
static TAKEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
const TAKEN_KEPT: usize = 512;

/// Why command `args` from the session whose tab is `tab` can't go ahead: the node closed that tab since the session
/// last acted. Opening a page, or closing what's left, is the session moving on, and ends it.
fn tab_taken_from(tab: &str, args: &[String]) -> Option<String> {
    let mut taken = TAKEN.locked();
    let why = taken.iter().find(|(t, _)| t == tab).map(|(_, why)| why.clone())?;
    if matches!(args.first().map(String::as_str), Some("open" | "goto" | "navigate" | "close")) {
        taken.retain(|(t, _)| t != tab);
        return None;
    }
    Some(why)
}

/// Whether what the node holds of a site's browser goes after `close`: the browser said it closed, or isn't there
/// whatever it said. A close that failed on a browser still running leaves its pages open, secrets and scripts included,
/// and every hold on them stands.
fn browser_went(closed: bool, running: bool) -> bool {
    closed || !running
}

/// `site`'s browser has gone, by a close or by itself: what the node noted of it goes the same way each time.
fn browser_gone(site: &str) {
    closed(&sockets(), site);
    OPENED.locked().retain(|s| s != site);
    TABS.locked().retain(|h| h.site != site);
    GOALS.locked().retain(|(s, ..)| s != site);
    LAST.locked().retain(|(_, s)| s != site);
    scripts_closed(site, None);
}

/// Looks over every site's tabs for ones gone idle, with no command needed to ask: a page handed to an agent that never
/// came back to that site would otherwise stay open, since `sweep` runs when a tab acts there. From the node's
/// background pass.
pub fn sweep_idle() {
    let mut sites: Vec<String> = TABS.locked().iter().map(|h| h.site.clone()).collect();
    // A browser found after a restart has no tab noted until this looks at it.
    sites.extend(OPENED.locked().iter().cloned());
    sites.sort();
    sites.dedup();
    for site in sites {
        if running(&site) {
            sweep(&site, None);
            continue;
        }
        // Gone by itself (a crash, its own idle limit): a command launching it again has the turn, and goes first.
        let gate = gate(&format!("site:{site}"));
        let turn = hold(&gate, std::time::Duration::ZERO);
        if turn.is_some() && !running(&site) {
            browser_gone(&site);
            forget_learned(&site, "");
        }
    }
}

/// Forgets what the node noted of `session` on `site`: its tab there has closed.
fn forget_session(site: &str, session: &str) {
    LEARNED.locked().retain(|(s, w, _)| !(s == site && w == session));
    GOALS.locked().retain(|(s, w, _)| !(s == site && w == session));
    LAST.locked().retain(|(w, s)| !(w == session && s == site));
    TABS.locked().retain(|h| !(h.site == site && h.session == session));
}

/// The tab of `site`'s browser the owner's window shows: while an agent's ask waits on them, the asking session's,
/// whichever session's command acted there since; else the one whose session acted there last.
pub fn shown_tab(site: &str) -> Option<String> {
    crate::hands::asking_tab(site).or_else(|| front_tab(site))
}

/// The other sessions' tabs open in `site`'s browser. The node's own tab for healing a route is nobody's session.
fn others(site: &str, tab: &str) -> usize {
    let heal = heal_tab();
    TABS.locked().iter().filter(|h| h.site == site && h.tab != tab && h.tab != heal).count()
}

/// The browsing session the node opens a page in to heal a route (`socket::call`): its own tab of the site's browser,
/// never the page an agent is driving there, closed once the heal is done ([`heal_done`]).
pub const HEAL: &str = "node:heal";

/// The tab [`HEAL`] browses in.
fn heal_tab() -> String {
    tab_of(HEAL)
}

/// The node is done healing a route on `site`: its tab closes, and the browser with it when no session has a tab
/// there.
pub fn heal_done(site: &str) {
    let site = site_of(site);
    if running(&site) {
        let _ = close(&site, &heal_tab());
    }
    forget_session(&site, HEAL);
}

/// The sites whose browser agents have opened since the node started, oldest first: the ones the owner can take
/// over from the window.
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What each session said it is doing on each site, (site, session, goal), the newest last: what the node names the
/// routes it learns there.
static GOALS: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
const GOALS_KEPT: usize = 512;

/// What the agent read off each site's pages (a snapshot, a value, a script's answer), newest last, with when: the
/// call whose answer holds it is the one that answered the page. Kept in memory only, never logged.
static READS: Mutex<Vec<(String, f64, String)>> = Mutex::new(Vec::new());

/// How much of one read is kept, and how many reads.
const READ_LIMIT: usize = 32 << 10;
const READS_KEPT: usize = 40;

/// The passwords the node filled from the vault on each site, with the login's name and the page they went into:
/// what the browser says back (a field's value, a snapshot) never shows one to the agent, and no script runs on
/// that page while it may hold one. Kept in memory only.
static FILLED: Mutex<Vec<(String, String, String, String)>> = Mutex::new(Vec::new());
/// How many values one name on one site keeps (a code is a new value every half minute; a card's number is said two
/// ways). The count is per name, never across them: filling other logins, here or on other sites, never pushes a
/// secret out while its page may still show it.
const FILLED_PER_NAME: usize = 8;

/// Keeps the newest [`FILLED_PER_NAME`] values of each (site, name), whatever else was filled since.
fn keep_filled(filled: &mut Vec<(String, String, String, String)>) {
    let mut seen: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let mut keep = vec![false; filled.len()];
    for (i, (site, _, name, _)) in filled.iter().enumerate().rev() {
        let n = seen.entry((site.clone(), name.clone())).or_default();
        *n += 1;
        keep[i] = *n <= FILLED_PER_NAME;
    }
    let mut i = 0;
    filled.retain(|_| {
        i += 1;
        keep[i - 1]
    });
}

/// The ways a page may say back a value the node typed: as itself; as an address carries it (percent-encoded, or
/// form-encoded with `+` for a space), which is how a form sent by GET or a fragment shows it in `get url`; as markup
/// or a JSON string escapes it (`innerHTML`, an attribute, a script's answer); and as base64, whole or inside a longer
/// encoding at any of the three places it can start. These cover the ways a page or a script says a value back as
/// text: they are a second line, behind the rule that no script runs where a secret may sit
/// ([`no_script_near_a_login`]), since a script can always say it some other way.
pub(crate) fn said_forms(value: &str) -> Vec<String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    use base64::Engine;
    let mut forms = vec![value.to_string()];
    let mut add = |f: String| {
        if !f.is_empty() && !forms.contains(&f) {
            forms.push(f);
        }
    };
    add(percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string());
    add(url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>());
    if let Ok(json) = serde_json::to_string(value) {
        add(json[1..json.len() - 1].to_string());
    }
    // Markup: what a text node's serialisation escapes, what an attribute's does, and every quote said by name or
    // number, as servers and libraries write them.
    let escaped = |quote: &str, apos: &str, all: bool| {
        value.chars().fold(String::new(), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' if all => out.push_str("&lt;"),
                '>' if all => out.push_str("&gt;"),
                '"' if !quote.is_empty() => out.push_str(quote),
                '\'' if !apos.is_empty() => out.push_str(apos),
                '\u{a0}' => out.push_str("&nbsp;"),
                c => out.push(c),
            }
            out
        })
    };
    add(escaped("", "", true));
    add(escaped("&quot;", "", false));
    for (quote, apos) in [("&quot;", "&#39;"), ("&quot;", "&#x27;"), ("&#34;", "&#39;"), ("&quot;", "&apos;"), ("&#x22;", "&#x27;")] {
        add(escaped(quote, apos, true));
    }
    // Base64, standard and for addresses, whole (with its padding or without) ...
    let bytes = value.as_bytes();
    for engine in [&STANDARD, &URL_SAFE, &STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
        add(engine.encode(bytes));
    }
    // ... and the part of it a longer encoding always holds, wherever the value starts in it: at an offset of k bytes
    // into a group of three, the first characters mix in what came before and the last what comes after.
    for k in 0..3usize {
        let mut shifted = vec![0u8; k];
        shifted.extend_from_slice(bytes);
        let head = (k * 8).div_ceil(6);
        let tail = usize::from(shifted.len() % 3 != 0);
        for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
            let all = engine.encode(&shifted);
            if let Some(core) = all.get(head..all.len().saturating_sub(tail)).filter(|c| c.len() >= 4) {
                add(core.to_string());
            }
        }
    }
    forms
}

/// The vault's passwords for each site, (site, password, login name), read once a site is browsed and before anything
/// is filled there: a page can show a login's password itself (a demo site's hint, an account page), and nothing the
/// browser says back shows one to the agent, filled or not (QA check 5). Kept in memory only.
static KNOWN: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
/// A vault value shorter than this is too common a string to hide everywhere a page says it.
const KNOWN_SHORTEST: usize = 4;

/// Reads the vault's passwords for `site`'s logins once, so [`unsaid`] hides them before any is filled. Fails closed:
/// a login whose password can't be read can't be hidden, so the caller shows nothing of the site.
pub fn know_vault(site: &str, keys: &dyn unbrowse_core::KeyStore) -> Result<(), String> {
    let logins: Vec<_> = crate::vault::list()
        .into_iter()
        .map(|l| crate::vault::Ref { site: l.site, account: l.account, new: false, code: false })
        .filter(|r| r.fits(site))
        .filter(|r| !KNOWN.locked().iter().any(|(s, _, name)| s == site && *name == r.name()))
        .collect();
    if logins.is_empty() {
        return Ok(());
    }
    let unread = |e: String| format!("the vault's passwords for {site} can't be read ({e}), so the node can't hide them in what it shows of the site: it shows nothing of it until they can be");
    let keep = crate::rootkey::vault_keep(Ok(keys)).map_err(unread)?;
    for r in logins {
        let password = crate::vault::secret_for(&keep, keys, &r).map_err(unread)?;
        know(site, &password, &r.name());
    }
    Ok(())
}

/// Notes that `secret` is `site`'s vault login `name`, for [`unsaid`] to hide.
pub(crate) fn know(site: &str, secret: &str, name: &str) {
    if secret.chars().count() < KNOWN_SHORTEST {
        return;
    }
    let mut known = KNOWN.locked();
    known.retain(|(s, _, n)| !(s == site && n == name));
    known.push((site.to_string(), secret.to_string(), name.to_string()));
}

/// `text` from `site`'s browser, with every password the node filled there from the vault, and every one the vault
/// holds for the site, said as its login's name, whether the page says it as itself or as an address carries it.
fn unsaid(site: &str, text: String) -> String {
    let text = FILLED.locked().iter().filter(|(s, ..)| s == site).fold(text, |t, (_, password, name, _)| said_forms(password).iter().fold(t, |t, form| t.replace(form.as_str(), name)));
    KNOWN.locked().iter().filter(|(s, ..)| s == site).fold(text, |t, (_, password, name)| said_forms(password).iter().fold(t, |t, form| t.replace(form.as_str(), name)))
}

/// A page's address as the place a secret was typed: without its fragment, which the page or a link can change
/// without loading another document.
fn place_of(url: &str) -> String {
    url.split('#').next().unwrap_or_default().to_string()
}

/// The document `tab` of `site`'s browser shows, as the browser names it (`document`: its main frame's loader id),
/// which only a new load changes. `None` for a browser that can't say.
fn document_of(site: &str, tab: &str) -> Option<String> {
    let said = send(site, serde_json::json!({ "id": format!("document-{}", store::now()), "action": "document", "tab": tab })).ok()?;
    said.get("document").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).map(|d| format!("document:{d}"))
}

/// The tabs of each site's browser an agent's script ran in, (site, tab), since they opened: a script can leave a
/// listener behind that hears whatever the node types next (the page sees a field's value change), so no vault
/// secret goes into such a tab until it is closed. Kept on disk with the holds (`restore_holds`), since a node's browsers
/// keep running while it restarts.
static SCRIPTED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Notes that an agent's script runs in `tab` on `site`, before it runs.
pub(crate) fn mark_scripted(site: &str, tab: &str) -> bool {
    let mut s = SCRIPTED.locked();
    if !s.iter().any(|(a, b)| a == site && b == tab) {
        s.push((site.to_string(), tab.to_string()));
        drop(s);
        save_holds();
        return true;
    }
    false
}

/// Takes back a mark `mark_scripted` just made for a script that was then refused, so it never ran.
fn unmark_scripted(site: &str, tab: &str) {
    SCRIPTED.locked().retain(|(a, b)| !(a == site && b == tab));
    save_holds();
}

/// The mark a closed scripted tab leaves on its site while pages it may have opened (popups, which no session's tab
/// names) stay open: what its scripts left there went with them, not with the tab.
const OPENED_BY_A_SCRIPT: &str = "pages a scripted tab opened";

/// The sites with a tab open that an agent's script ran in, or a page such a tab opened. A site's mark for pages a
/// closed tab opened goes once its browser has no page that no session's tab names.
pub(crate) fn scripted_sites() -> Vec<String> {
    let orphans: Vec<String> = SCRIPTED.locked().iter().filter(|(_, t)| t == OPENED_BY_A_SCRIPT).map(|(s, _)| s.clone()).collect();
    for site in orphans {
        if unnamed_pages(&site) == Some(0) {
            SCRIPTED.locked().retain(|(s, t)| !(s == &site && t == OPENED_BY_A_SCRIPT));
            save_holds();
        }
    }
    SCRIPTED.locked().iter().map(|(site, _)| site.clone()).collect()
}

/// What a caller asks whether an agent's script may have run in.
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    /// A session's tab: where the node fills a secret, or which it hands to the owner.
    Tab(&'a str),
    /// The page the owner's window is attached to (`target`, the browser's id for it): the window types into the page
    /// it attached to, whichever tab is in front now.
    Page(&'a str),
}

/// Whether an agent's script may have run where `scope` names on `site`, as far as the node can say. Fails closed:
/// holds the last run left that couldn't be read (`restore_holds`) count as a script in every browser that lived through
/// it, and so does a page a scripted tab opened (a popup, which no tab names). Otherwise a tab counts when a script ran in it since it opened,
/// and a page when a scripted tab of the site is that page, or is one whose page the node can't name.
pub(crate) fn script_may_have_run(site: &str, scope: Scope) -> bool {
    let marks: Vec<String> = SCRIPTED.locked().iter().filter(|(a, _)| a == site).map(|(_, t)| t.clone()).collect();
    may_have_run(in_doubt(site), &marks, scope, |tab| target_of(site, tab))
}

/// [`script_may_have_run`] on any site `covers` takes (a passkey's site and the hosts under it), anywhere on it.
pub(crate) fn script_may_have_run_on_any(covers: impl Fn(&str) -> bool) -> bool {
    !DOUBTED.locked().is_empty() || scripted_sites().iter().any(|s| covers(s))
}

/// The rule [`script_may_have_run`] reads, over the marks of one site and what each marked tab's page is.
fn may_have_run(unsure: bool, marks: &[String], scope: Scope, page_of: impl Fn(&str) -> Option<String>) -> bool {
    if unsure || marks.iter().any(|t| t == OPENED_BY_A_SCRIPT) {
        return true;
    }
    match scope {
        Scope::Tab(tab) => marks.iter().any(|t| t == tab),
        Scope::Page(target) => marks.iter().any(|tab| page_of(tab).is_none_or(|t| t == target)),
    }
}

/// What the owner and the asking agent are told when a page an agent's script ran in would be handed to the owner.
pub(crate) const SCRIPTED_FOR_THE_OWNER: &str = "an agent script ran in this tab since it opened, and what it left on the page could read what the owner types there: the node hands no such page to the owner. Close this tab (close), open the page again, and ask the owner before running any script";

/// How many pages `site`'s browser has open that no session's tab names (popups a tab opened): `None` when it can't
/// say, or isn't running.
fn unnamed_pages(site: &str) -> Option<usize> {
    if !running(site) {
        return Some(0);
    }
    Some(tabs(site)?.iter().filter(|t| t["label"].as_str().is_none_or(str::is_empty)).count())
}

/// Refuses an agent's script where a passkey is in reach (`passkey::holds_scripts`): it could have the node's
/// authenticator sign a challenge of its own and carry the assertion off the node.
pub(crate) fn no_script_near_a_passkey(site: &str, args: &[String]) -> Result<(), String> {
    if runs_script(args) && crate::passkey::holds_scripts(site) {
        return Err("the node keeps a passkey for this site (or the owner is enrolling one), so no agent script runs on its pages: a script could use the passkey outside the site's own sign-in. Use snapshot, get and click instead; the owner can keep passkeys off this site with `unbrowse-node passkey never <site>`".into());
    }
    Ok(())
}

/// Forgets the scripts of `tab` on `site` (every tab, for `None`): the tab closed, and what they left went with it.
/// A tab's popups outlive it, though: while its browser has a page no session's tab names, the site keeps a mark
/// ([`OPENED_BY_A_SCRIPT`]). The whole browser closing forgets every mark and every hold of the site.
fn scripts_closed(site: &str, tab: Option<&str>) {
    scripts_closed_with(site, tab, || unnamed_pages(site));
}

fn scripts_closed_with(site: &str, tab: Option<&str>, unnamed: impl FnOnce() -> Option<usize>) {
    let mut s = SCRIPTED.locked();
    match tab {
        None => {
            s.retain(|(a, _)| a != site);
            drop(s);
            PLACES.locked().retain(|p| p.site != site);
            UNHEARD.locked().retain(|p| p.site != site);
            let gone = door_name(site);
            DOUBTED.locked().retain(|d| *d != gone);
        }
        Some(t) => {
            let was = s.iter().any(|(a, b)| a == site && b == t);
            s.retain(|(a, b)| !(a == site && b == t));
            drop(s);
            if was && unnamed() != Some(0) {
                let mut s = SCRIPTED.locked();
                if !s.iter().any(|(a, b)| a == site && b == OPENED_BY_A_SCRIPT) {
                    s.push((site.to_string(), OPENED_BY_A_SCRIPT.to_string()));
                }
            }
        }
    }
    save_holds();
}

/// Refuses a vault secret in a tab an agent's script ran in since it opened.
fn no_secret_after_a_script(site: &str, tab: &str) -> Result<(), String> {
    if script_may_have_run(site, Scope::Tab(tab)) {
        return Err("an agent script ran in this tab since it opened, and what it left on the page could read what the node types: the node fills no secret here. Close this tab (close), open the page again, and fill before running any script".into());
    }
    Ok(())
}

/// Refuses a script on a page the node filled a vault secret into: a script can read the field and send it anywhere,
/// which no scrubbing of what comes back can stop. The hold lasts for the whole life of the document the secret went
/// into, whatever the page does to its fields: a page's own "show password" button turns a password field into a text
/// field without the value leaving it, so no count of password fields can say the secret has gone. Once the browser
/// loads another document (the sign-in went through, or the agent opened something else), scripts run again.
fn no_script_near_a_login(site: &str, tab: &str, args: &[String]) -> Result<(), String> {
    if !held_near_a_secret(args) {
        return Ok(());
    }
    if !FILLED.locked().iter().any(|(s, ..)| s == site) && !PLACES.locked().iter().any(|p| p.site == site) && !in_doubt(site) {
        return Ok(());
    }
    let ask = |what: &[&str]| run(site, Some(tab), what).ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    // The node's fills are held to the document they went into, which a fragment or pushState doesn't change; what
    // the owner typed by hand, and a fill a browser couldn't name the document of, to the page's address.
    let document = document_of(site, tab);
    let now = ask(&["get", "url"]).unwrap_or_default();
    let holds = holds_at(site, document.as_deref(), &now);
    if holds {
        return Err("this page holds a secret the node filled from the vault or the owner typed by hand, so it runs no script and takes no picture here while it may still hold it: a script could read it, and a picture shows it. Submit the form or open another page first".into());
    }
    Ok(())
}

/// Whether a command's answer says what is on the page: its fields, its markup, its text, or the address a form sent by
/// GET leaves a value in. A count, a box or a style says nothing a field holds, and the node's own replay of a sign-in
/// reads a count.
fn says_the_page(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("snapshot" | "find") => true,
        Some("get") => !matches!(args.get(1).map(String::as_str), Some("count" | "box" | "styles")),
        _ => false,
    }
}

/// Refuses a read of a page holding a secret the node no longer knows: what comes back is scrubbed from memory
/// (`unsaid`), and a restart empties that while the browser keeps the page. A hold that outlives its scrubbing would
/// hand the field's value to the first `get value`, so the page says nothing until it is left.
fn no_read_where_nothing_hides(site: &str, tab: &str, args: &[String]) -> Result<(), String> {
    if !says_the_page(args) || !(in_doubt(site) || UNHEARD.locked().iter().any(|p| p.site == site)) {
        return Ok(());
    }
    let now = run(site, Some(tab), &["get", "url"]).ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let places: Vec<Place> = UNHEARD.locked().iter().filter(|p| p.site == site).cloned().collect();
    let known = KNOWN.locked();
    if unhidden_at(in_doubt(site), &places, &|name| known.iter().any(|(s, _, n)| s == site && n == name), document_of(site, tab).as_deref(), &now) {
        return Err("this page held a secret when the node restarted, and the node no longer has what it would hide from you, so it says nothing of this page: anything it read back could be that secret. Close it (close) and open the page again, or open another page".into());
    }
    Ok(())
}

/// The rule [`no_read_where_nothing_hides`] reads: whether a page may show a secret nothing can hide. `places` are the
/// holds the last run left on the site; one the vault's logins still name (`known`) can be hidden after all. Fails
/// closed as [`holds_at`] does: a browser in doubt holds every page, a page the browser can't name holds what the site
/// held, and a page at a held address holds it too, though it is another document.
fn unhidden_at(doubted: bool, places: &[Place], known: &dyn Fn(&str) -> bool, document: Option<&str>, now: &str) -> bool {
    if doubted {
        return true;
    }
    let mut lost = places.iter().filter(|p| !known(&p.name)).peekable();
    if lost.peek().is_none() {
        return false;
    }
    let Some(d) = document else { return true };
    lost.any(|p| now.is_empty() || place_of(&p.page) == place_of(d) || place_of(&p.page) == place_of(now) || place_of(&p.at) == place_of(now))
}

/// Whether a command waits while a page may hold a secret: one that runs the agent's script (it could read the
/// field), and one that makes a picture of the page (a picture can't be said back with references).
fn held_near_a_secret(args: &[String]) -> bool {
    runs_script(args) || matches!(args.first().map(String::as_str), Some("screenshot"))
}

/// Whether the page at `now` (a document's name, or an address) in `site`'s browser may still hold a secret the node
/// typed, or the owner typed by hand. It holds every secret typed into it for as long as the agent is on it: a field
/// that changes kind (a "show password" button), or takes another name, still holds the value, so nothing the page
/// says of its fields can let scripts back. An unknown place holds whatever was typed on the site.
fn holds_a_secret(site: &str, now: &str) -> bool {
    FILLED.locked().iter().filter(|(s, ..)| s == site).any(|(.., page)| now.is_empty() || place_of(page) == place_of(now))
        || PLACES.locked().iter().filter(|p| p.site == site).any(|p| now.is_empty() || place_of(&p.page) == place_of(now))
}

/// Whether the page `tab` shows (the browser's name for its document, `None` when it couldn't say, and its address
/// `now`) may hold a secret typed on `site`. Fails closed: a site with a secret held anywhere holds every page whose
/// document the browser can't name; and a page at the address a held document was at holds too, though it is another
/// document (going back in history may give the fields what was typed back, with or without the old document).
fn holds_at(site: &str, document: Option<&str>, now: &str) -> bool {
    let any = FILLED.locked().iter().any(|(s, ..)| s == site) || PLACES.locked().iter().any(|p| p.site == site) || in_doubt(site);
    if !any {
        return false;
    }
    let Some(d) = document.filter(|_| !in_doubt(site)) else {
        return true;
    };
    holds_a_secret(site, d) || holds_a_secret(site, now) || PLACES.locked().iter().filter(|p| p.site == site).any(|p| !now.is_empty() && place_of(&p.at) == place_of(now))
}

/// Where a secret was typed on a site, without the secret: the page it is held to (the browser's name for the
/// document, or an address) and the address that page was at. Kept on disk (`secret-holds.json`, the owner's alone)
/// with the tabs scripts ran in, so a node that restarts while its browsers keep running holds them still.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Place {
    site: String,
    name: String,
    page: String,
    at: String,
}

static PLACES: Mutex<Vec<Place>> = Mutex::new(Vec::new());

/// The holds the last run left: a secret went into these pages, and what it was went with the run, so nothing the page
/// says can be scrubbed of it (`no_read_where_nothing_hides`). A whole browser closing forgets its own.
static UNHEARD: Mutex<Vec<Place>> = Mutex::new(Vec::new());

/// The owner's hands are typing into these pages, (site, address), and the typing hasn't ended: what they typed is
/// only read when it does (`hands::end_typing`), and a restart in between would leave no hold at all. On disk with the
/// holds, so the next run holds the page, without knowing whether the field was a secret.
static TYPING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Notes that the owner started typing on `site`'s page at `page`.
pub fn owner_typing(site: &str, page: &str) {
    let mut typing = TYPING.locked();
    if !typing.iter().any(|(s, p)| s == site && p == page) {
        typing.push((site.to_string(), page.to_string()));
        drop(typing);
        save_holds();
    }
}

/// The owner's typing on `site` ended, and what it held was read.
pub fn owner_done_typing(site: &str) {
    let mut typing = TYPING.locked();
    if typing.iter().any(|(s, _)| s == site) {
        typing.retain(|(s, _)| s != site);
        drop(typing);
        save_holds();
    }
}

/// Holds `secret`, the vault's `name`, on `site`'s page `page` (a document's name or an address) at address `at`:
/// what comes back from the browser says the name instead, and no agent script runs there while it may hold it.
fn hold_secret(site: &str, secret: &str, name: &str, page: &str, at: &str) {
    {
        let mut filled = FILLED.locked();
        filled.retain(|(s, p, ..)| !(s == site && p == secret));
        filled.push((site.to_string(), secret.to_string(), name.to_string(), page.to_string()));
        keep_filled(&mut filled);
    }
    keep_place(site, name, page, at);
}

/// Holds `secret` on its page (`hold_secret`), then has the browser type it (`type_it`): whatever the browser answers, even
/// an error after it typed, the page is held already.
fn held_then_typed<T>(site: &str, tab: &str, secret: &str, name: &str, page: &str, at: &str, type_it: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    hold_secret(site, secret, name, page, at);
    // Read again now that the page is held: a script sent at once with this fill may have marked the tab after the
    // first check, and from here on any script sees the hold.
    no_secret_after_a_script(site, tab)?;
    type_it()
}

fn keep_place(site: &str, name: &str, page: &str, at: &str) {
    let mut places = PLACES.locked();
    let p = Place { site: site.into(), name: name.into(), page: page.into(), at: place_of(at) };
    if !places.contains(&p) {
        places.push(p);
    }
    // The newest few of each (site, name), as with the secrets.
    let mut seen: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let mut keep: Vec<bool> = places.iter().rev().map(|p| {
        let n = seen.entry((p.site.clone(), p.name.clone())).or_default();
        *n += 1;
        *n <= FILLED_PER_NAME
    }).collect();
    keep.reverse();
    let mut i = 0;
    places.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    drop(places);
    save_holds();
}

/// What is kept on disk of the holds: where secrets were typed and the tabs scripts ran in, never a secret.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Holds {
    places: Vec<Place>,
    scripted: Vec<(String, String)>,
    #[serde(default)]
    typing: Vec<(String, String)>,
    /// The browsers in doubt (`DOUBTED`): a file rewritten after a bad one still says what the bad one couldn't.
    #[serde(default)]
    doubted: Vec<String>,
}

fn holds_file() -> std::path::PathBuf {
    store::home().join("secret-holds.json")
}

fn save_holds() {
    #[cfg(test)]
    if !store::has_scratch_home() {
        return;
    }
    // One save at a time, each writing what is held as it writes: two at once could rename an older copy over a newer
    // one, or interleave into a file that doesn't read.
    static SAVING: Mutex<()> = Mutex::new(());
    let _one = SAVING.locked();
    let h = Holds { places: PLACES.locked().clone(), scripted: SCRIPTED.locked().clone(), typing: TYPING.locked().clone(), doubted: DOUBTED.locked().clone() };
    let path = holds_file();
    let Ok(text) = serde_json::to_string(&h) else { return };
    let part = path.with_extension("json.part");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let written = o.open(&part).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    if written.is_ok() && std::fs::rename(&part, &path).is_ok() {
        let _ = unbrowse_core::keystore::keep_private(&path);
    } else {
        eprintln!("couldn't keep the browser's secret holds in {}", path.display());
    }
}

/// The browsers, by their door's file name, that lived through a run whose holds couldn't be read: nothing says what
/// their pages hold, so every page of theirs holds, as though a secret were in it. A browser that starts later has
/// nothing of that run in it. Kept in the holds' file, so the next start stays in doubt until the browser has gone.
static DOUBTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn door_name(site: &str) -> String {
    door(site).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether `site`'s browser is one the node has lost track of.
fn in_doubt(site: &str) -> bool {
    let doubted = DOUBTED.locked();
    !doubted.is_empty() && doubted.contains(&door_name(site))
}

/// The browsers in doubt, given what the last run kept (`None` when it couldn't be read) and the `doors` of the browsers
/// running now: every one after a file that doesn't read, else those the file already doubted that are still here.
fn still_doubted(kept: Option<&Holds>, doors: Vec<String>) -> Vec<String> {
    match kept {
        None => doors,
        Some(h) => h.doubted.iter().filter(|d| doors.contains(d)).cloned().collect(),
    }
}

/// The doors of the browsers running now.
fn doors() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(sockets()) else { return Vec::new() };
    dir.flatten()
        .filter(|f| f.path().extension().is_some_and(|x| x == "sock" || x == "port") && answers(&f.path()))
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .collect()
}

/// The site a browser's files name: its profile is named for a host of the site, and its files for the site. None
/// where the two don't agree (`session_of`, as the folder fits it): nothing here is taken on a file's word.
fn site_of_files(session: &str, profile: &str, session_of: impl Fn(&str) -> String) -> Option<String> {
    let host = Path::new(profile.trim()).file_name()?.to_str()?;
    let site = site_of(host);
    (session_of(&site) == session).then_some(site)
}

/// At the node's start: the browsers that outlived the last run, found by their files, come back to the node's notice.
/// What it knew of them was in memory, so without this their pages would never close and the owner couldn't reach them.
pub fn find_browsers() {
    let Ok(dir) = std::fs::read_dir(sockets()) else { return };
    let mut found: Vec<String> = dir
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|x| x == "profile"))
        .filter_map(|f| site_of_files(f.path().file_stem()?.to_str()?, &std::fs::read_to_string(f.path()).ok()?, session_of))
        .filter(|site| running(site))
        .collect();
    found.sort();
    let mut opened = OPENED.locked();
    found.retain(|s| !opened.contains(s));
    opened.extend(found);
}

/// At the node's start: the holds the last run kept, for the sites whose browser kept running. A file that is there
/// but can't be read puts every running browser in doubt.
pub fn restore_holds() {
    let path = holds_file();
    let read = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => Err(e.to_string()),
        Ok(t) => serde_json::from_str::<Holds>(&t).map_err(|e| e.to_string()),
    };
    if let Err(e) = &read {
        eprintln!("{} can't be read ({e}): every page of the browsers still running is held as holding a secret until they close", path.display());
    }
    *DOUBTED.locked() = still_doubted(read.as_ref().ok(), doors());
    let Ok(h) = read else {
        save_holds();
        return;
    };
    let mut places = PLACES.locked();
    let mut unheard = UNHEARD.locked();
    let typed = h.typing.into_iter().map(|(site, page)| Place { site, name: crate::hands::BY_OWNER.to_string(), at: place_of(&page), page });
    for p in h.places.into_iter().chain(typed).filter(|p| running(&p.site)) {
        if !unheard.contains(&p) {
            unheard.push(p.clone());
        }
        if !places.contains(&p) {
            places.push(p);
        }
    }
    drop(unheard);
    drop(places);
    let mut scripted = SCRIPTED.locked();
    for m in h.scripted.into_iter().filter(|(site, _)| running(site)) {
        if !scripted.contains(&m) {
            scripted.push(m);
        }
    }
    drop(scripted);
    save_holds();
}

/// The secrets the node typed, or the vault holds, for `site`, each with its name: what a route's answer on that site
/// says as the name instead (`run::call_with`), as a browse reply does.
pub(crate) fn secrets_of(site: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = FILLED.locked().iter().filter(|(s, ..)| s == site).map(|(_, secret, name, _)| (secret.clone(), name.clone())).collect();
    out.extend(KNOWN.locked().iter().filter(|(s, ..)| s == site).map(|(_, secret, name)| (secret.clone(), name.clone())));
    out
}

/// Something the owner typed by hand into a secret field of `site`'s page (`hands`): said as `[typed by the owner]`
/// in everything the browser returns to an agent, and no agent script runs on that page while it may hold it.
pub fn owner_typed(site: &str, secret: &str, page: &str) {
    if secret.is_empty() {
        return;
    }
    let mut filled = FILLED.locked();
    // A password the node filled from the vault keeps its login's name.
    if filled.iter().any(|(s, p, name, _)| s == site && p == secret && name.starts_with("vault:")) {
        return;
    }
    filled.retain(|(s, p, ..)| !(s == site && p == secret));
    filled.push((site.to_string(), secret.to_string(), crate::hands::BY_OWNER.to_string(), page.to_string()));
    keep_filled(&mut filled);
    drop(filled);
    keep_place(site, crate::hands::BY_OWNER, page, page);
}

/// What the agent read on `site`, with when.
pub fn reads(site: &str) -> Vec<(f64, String)> {
    READS.locked().iter().filter(|(s, _, _)| s == site).map(|(_, t, text)| (*t, text.clone())).collect()
}

/// What the agent typed on each site lately, held in memory only: a click waits for the request that carries it.
static TYPED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
const TYPED_KEPT: usize = 8;

/// The routes each session's browsing learned on each site since it opened its tab there, (site, session, route).
/// Each browse reply names its own session's, so the agent calls a route as soon as its steps made one instead of
/// clicking through the flow again, and never hears of a route another session's steps made.
static LEARNED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
/// How many (site, session, route) notes are kept, the oldest going first.
const LEARNED_KEPT: usize = 1024;

/// When each session's commands started on each site, (site, session, time): a learned route is the session's whose
/// step was running when the route's call went out (`acting_at`). One browser serves a site's sessions and keeps one
/// log, so the learner can't tell their requests apart itself.
static ACTED: Mutex<Vec<(String, String, f64)>> = Mutex::new(Vec::new());

/// Notes that `session` started a command on `site` at `t`.
pub fn note_acted(site: &str, session: &str, t: f64) {
    let mut acted = ACTED.locked();
    acted.push((site.to_string(), session.to_string(), t));
    let n = acted.len();
    if n > LEARNED_KEPT {
        acted.drain(..n - LEARNED_KEPT);
    }
}

/// The session whose command on `site` was the latest to start at or before `t`: the one whose step sent a call made
/// then. None when no session's command had started on the site by then.
pub fn acting_at(site: &str, t: f64) -> Option<String> {
    ACTED.locked().iter().filter(|(s, _, at)| s == site && *at <= t).max_by(|a, b| a.2.total_cmp(&b.2)).map(|(_, w, _)| w.clone())
}

/// Whether a session other than `session` started a command on `site` after `since`.
pub fn others_acted(site: &str, session: &str, since: f64) -> bool {
    ACTED.locked().iter().any(|(s, w, at)| s == site && w != session && *at > since)
}

/// Notes a route learned on `site` from a call sent at `sent`, for the session whose step sent it; `asking`'s, the
/// session whose command ran the learn, when no session had acted on the site by then.
pub fn credit_learned(site: &str, asking: &str, id: &str, sent: f64) {
    let by = acting_at(site, sent).unwrap_or_else(|| asking.to_string());
    note_learned(site, &by, id);
}

/// Notes a route `session`'s browsing of `site` learned (or found already known).
pub fn note_learned(site: &str, session: &str, id: &str) {
    let mut learned = LEARNED.locked();
    if !learned.iter().any(|(s, w, i)| s == site && w == session && i == id) {
        learned.push((site.to_string(), session.to_string(), id.to_string()));
        let n = learned.len();
        if n > LEARNED_KEPT {
            learned.drain(..n - LEARNED_KEPT);
        }
    }
}

/// The routes `session`'s browsing of `site` learned since it opened its tab there, oldest first.
pub fn learned(site: &str, session: &str) -> Vec<String> {
    LEARNED.locked().iter().filter(|(s, w, _)| s == site && w == session).map(|(.., i)| i.clone()).collect()
}

/// Waits for what a command set off to land. A request carrying something typed on the site ends the wait as soon
/// as it is logged (it was sent and answered); else the wait ends once the site's own hosts have been quiet for
/// `quiet`. Other hosts' calls (a page's ads and beacons, which never stop) keep nothing waiting. `most` at the
/// longest.
pub fn settle(site: &str, quiet: std::time::Duration, most: std::time::Duration) {
    use std::io::{Read, Seek, SeekFrom};
    let log = capture_dir().join(format!("{}.jsonl", session_of(site)));
    let suffix = site_of(site);
    let typed: Vec<String> = TYPED.locked().iter().filter(|(s, _)| *s == site).map(|(_, v)| v.clone()).collect();
    let mut at = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
    let mut partial = Vec::new();
    let (start, mut still) = (std::time::Instant::now(), std::time::Instant::now());
    while start.elapsed() < most {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let mut fresh = Vec::new();
        if let Ok(mut f) = std::fs::File::open(&log) {
            if f.seek(SeekFrom::Start(at)).is_ok() && f.read_to_end(&mut fresh).is_ok() {
                at += fresh.len() as u64;
            }
        }
        partial.extend(fresh);
        let mut own = false;
        if let Some(end) = partial.iter().rposition(|&b| b == b'\n') {
            let lines: Vec<u8> = partial.drain(..=end).collect();
            for line in String::from_utf8_lossy(&lines).lines() {
                if carries_typed(line, &typed) {
                    return;
                }
                own |= own_exchange(line, &suffix);
            }
        }
        if own {
            still = std::time::Instant::now();
        } else if still.elapsed() >= quiet {
            return;
        }
    }
}

/// Whether a browsing log line is a request that sent one of the typed values, as typed or as a URL carries it.
fn carries_typed(line: &str, typed: &[String]) -> bool {
    if typed.is_empty() || !line.contains("\"exchange\"") {
        return false;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return false };
    if v["type"] != "exchange" {
        return false;
    }
    let request = v.pointer("/entry/request").map(|r| r.to_string()).unwrap_or_default();
    typed.iter().any(|t| unbrowse_learn::trace::carries_text(&request, t))
}

/// Whether a browsing log line is an exchange with one of the site's own hosts.
fn own_exchange(line: &str, suffix: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return false };
    v["type"] == "exchange"
        && v.pointer("/entry/request/url")
            .and_then(|u| u.as_str())
            .is_some_and(|u| on_site(u, suffix))
}

/// Whether anything was typed on `site` lately.
pub fn typed_on(site: &str) -> bool {
    TYPED.locked().iter().any(|(s, _)| s == site)
}

/// Forgets what `session`'s browsing of `site` learned: it closed its tab. Once the site's whole browser has closed,
/// what was typed there goes too.
pub fn forget_learned(site: &str, session: &str) {
    LEARNED.locked().retain(|(s, w, _)| !(s == site && w == session));
    if !TABS.locked().iter().any(|h| h.site == site) {
        LEARNED.locked().retain(|(s, ..)| s != site);
        ACTED.locked().retain(|(s, ..)| s != site);
        TYPED.locked().retain(|(s, _)| s != site);
    }
}

/// Remembers what `session` is doing on `site`.
pub fn set_goal(site: &str, session: &str, goal: &str) {
    let mut goals = GOALS.locked();
    goals.retain(|(s, w, _)| !(s == site && w == session));
    if !goal.trim().is_empty() {
        goals.push((site.to_string(), session.to_string(), goal.trim().to_string()));
        let n = goals.len();
        if n > GOALS_KEPT {
            goals.drain(..n - GOALS_KEPT);
        }
    }
}

/// What `session` said it is doing on `site`, and nothing another session said: what it browses is learned under its own
/// goal, so one agent's page is never kept as what another came to do.
pub fn goal_of(site: &str, session: &str) -> Option<String> {
    GOALS.locked().iter().rev().find(|(s, w, _)| s == site && w == session).map(|(.., g)| g.clone())
}

/// Where every browsing session's log lands: the node's to learn from, beside its other data.
pub fn capture_dir() -> PathBuf {
    store::home().join("browse")
}

/// Where the page a site's browser last opened is noted.
pub fn page_file(site: &str) -> PathBuf {
    capture_dir().join(format!("{}.page", session_of(site)))
}

/// The session for a site: one browser per site, so a login holds across the agent's steps. Two sites never share
/// one: the name spells the site out in what a session name may hold (lower-case letters, digits, `_` and `-`), a dot
/// as `_`, a hyphen as `--` and any other byte as `-` and its hex, so the name is that site's and no other's.
///
/// The name is also the site's socket in `sockets()`, and a Unix socket's path holds at most 103 bytes: a long host
/// under a long home would be a session the browser refuses to start. A name that doesn't fit there keeps as much of
/// itself as fits and ends in a hash of the whole name, so it is still that site's alone; a name that fits is
/// unchanged, and so are the profile and logs kept under it.
pub fn session_of(site: &str) -> String {
    fitted(spelled(site), sockets().as_os_str().len())
}

/// The longest a Unix socket's path may be (`sun_path` less its terminating NUL, on macOS the shorter).
const SOCKET_PATH_MAX: usize = 103;

/// `name` cut to fit, with its socket, in a folder whose path is `dir` bytes long: its head, `-`, and 12 hex digits of
/// the whole name's SHA-256. Unchanged when it fits, or when the folder leaves no room for even a cut one.
fn fitted(name: String, dir: usize) -> String {
    use sha2::Digest;
    let room = SOCKET_PATH_MAX.saturating_sub(dir + "/".len() + ".sock".len());
    const HASH: usize = 12;
    let head = room.saturating_sub(HASH + 1);
    if name.len() <= room || head < "browse_".len() + 1 {
        return name;
    }
    let hash = sha2::Sha256::digest(name.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}", &name[..head], &hex[..HASH])
}

/// The site spelled out as a session name, before it is fitted to its socket.
fn spelled(site: &str) -> String {
    let mut name = String::from("browse_");
    for b in site.bytes() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' => name.push(b as char),
            b'.' => name.push('_'),
            b'-' => name.push_str("--"),
            _ => name.push_str(&format!("-{b:02x}")),
        }
    }
    name
}

/// The browser program a route's browser step and a fallback mint run: the node's own (`binary`). A step that runs
/// in the page (a call that needs the page's context, a value only its code computes) shells out to it, so naming
/// anything else (the in-process engine has no program) fails every such step with "No such file or directory".
pub(crate) fn step_program() -> Option<String> {
    binary().ok().map(|p| std::path::absolute(&p).unwrap_or(p).display().to_string())
}

/// The browser engine's CLI, the browser add-on's program (`browsers.rs`): `UNBROWSE_BROWSER` when it names one, else
/// `agent-browser` beside the node (an install from before the browser was an add-on), else the one the node
/// installed (`unbrowse browser install`), else the CLI built beside the engine the node links. Never the PATH's: an
/// `agent-browser` there may be a build without capture, and browsing through it would teach the node nothing.
pub(crate) fn binary() -> Result<PathBuf, String> {
    let name = crate::browsers::program_file();
    let named = std::env::var_os("UNBROWSE_BROWSER").map(PathBuf::from);
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(&name)));
    // The CLI built beside the engine is a developer's: its path is the build machine's, which on an installed node
    // may be a folder another user of this computer can make and put a program in. Only a debug build looks there.
    let engine = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../unbrowse-browser/cli/target");
    let built = cfg!(debug_assertions).then(|| [engine.join("release").join(&name), engine.join("debug").join(&name)]).into_iter().flatten().map(Some);
    [named, beside, Some(crate::browsers::addon_program())]
        .into_iter()
        .chain(built)
        .flatten()
        .find(|p| p.is_file())
        .ok_or_else(|| format!("the node's browser program isn't installed: run `{}`, or set UNBROWSE_BROWSER to it", crate::browsers::INSTALL))
}

/// Checks the command is one an agent may give, and says which site it acts on: the opened page's, else the one
/// named, else the last one `session` browsed.
fn site_for(args: &[String], site: Option<&str>, session: &str) -> Result<(String, Option<url::Url>), String> {
    let verb = args.first().ok_or("say what to do, e.g. [\"open\", \"https://example.com\"] or [\"snapshot\", \"-i\"]")?;
    if !COMMANDS.contains(&verb.as_str()) {
        return Err(format!("the node's browser doesn't take {verb}; it takes {}", COMMANDS.join(", ")));
    }
    if let Some((_, asks)) = ASKS.iter().find(|(v, _)| v == verb) {
        if let Some(what) = args.get(1).filter(|w| !asks.contains(&w.as_str())) {
            return Err(format!("{verb} {what} isn't for agents; {verb} takes {}", asks.join(", ")));
        }
    }
    // The browser reads its own flags from anywhere in the command, a value's place included, so every argument that
    // reads as a flag is checked, each on its own: a number (`scroll down -500`) is none.
    let flags = FLAGS.iter().find(|(v, _)| v == verb).map_or(&[][..], |(_, f)| *f);
    let number = |a: &str| a[1..].chars().any(|c| c.is_ascii_digit()) && a[1..].chars().all(|c| c.is_ascii_digit() || c == '.');
    if let Some(flag) = args[1..].iter().find(|a| a.starts_with('-') && a.len() > 1 && !flags.contains(&a.as_str()) && !number(a)) {
        return Err(format!("{flag} isn't for agents here: the node picks the browser, its profile and its session"));
    }
    let opened = matches!(verb.as_str(), "open" | "goto" | "navigate")
        .then(|| args.get(1))
        .flatten()
        .map(|u| u.parse::<url::Url>().map_err(|e| format!("not a URL: {e}")))
        .transpose()?;
    if let Some(u) = &opened {
        if !matches!(u.scheme(), "http" | "https") {
            return Err("only http and https pages can be browsed".into());
        }
        if this_machine(u) {
            return Err("the node's browser browses the web, never this machine's own services".into());
        }
    }
    // A vault login or card is typed by the node, into its own field: anywhere else its name would go to the page as
    // text.
    if args.iter().enumerate().any(|(n, a)| crate::vault::is_ref(a) && !(verb == "fill" && n == 2 && args.len() == 3)) {
        return Err("a vault login or card goes in with fill <ref> vault:…, one field at a time".into());
    }
    let site = match (&opened, site.filter(|s| !s.trim().is_empty())) {
        (Some(u), _) => u.host_str().map(site_of),
        (None, Some(s)) => Some(site_of(s.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or(s))),
        (None, None) => LAST.locked().iter().find(|(w, _)| w == session).map(|(_, s)| s.clone()),
    }
    .filter(|s| !s.is_empty())
    .ok_or_else(|| tab_taken_from(&tab_of(session), args).unwrap_or_else(|| "open a page first: [\"open\", \"https://…\"]".to_string()))?;
    Ok((site, opened))
}

/// Whether a page's address is this machine: a loopback or unspecified address, or a name under `localhost`, which
/// the browser answers from this machine without asking anyone. What listens there is the node's own (its browsers'
/// control servers, its API), never a page of the web.
fn this_machine(u: &url::Url) -> bool {
    use std::net::IpAddr;
    let own = |ip: IpAddr| match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        }
    };
    match u.host() {
        Some(url::Host::Ipv4(ip)) => own(ip.into()),
        Some(url::Host::Ipv6(ip)) => own(ip.into()),
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        None => false,
    }
}

/// Which site a command of `session`'s acts on, once it is known to be one an agent may give.
pub fn site(args: &[String], site: Option<&str>, session: &str) -> Result<String, String> {
    site_for(args, site, session).map(|(s, _)| s)
}

/// Notes the site `session` browsed last.
fn browsed(session: &str, site: &str) {
    let mut last = LAST.locked();
    last.retain(|(w, _)| w != session);
    last.push((session.to_string(), site.to_string()));
    let n = last.len();
    if n > LAST_KEPT {
        last.drain(..n - LAST_KEPT);
    }
}

/// Runs one command in the node's browser for `who`, in `session`'s own tab of the site's browser, and returns what
/// the browser printed (a snapshot, a value, a confirmation). The first page of a site opens headless in the site's
/// profile: no window appears unless the door needs a person. `close` closes the session's tab, and the browser with
/// it once no other session has a tab there.
pub fn act(args: &[String], site: Option<&str>, who: &str, session: &str) -> Result<String, String> {
    let (site, opened) = site_for(args, site, session)?;
    if let Some(why) = tab_taken_from(&tab_of(session), args) {
        return Err(why);
    }
    // An ask on a site whose browser has gone has no page for the owner to act on: it would lock every agent out of
    // the site until it lapsed. Opening the page again ends it (the asker hears no_answer) and starts afresh.
    if args.first().is_some_and(|c| c == "open") && !crate::hands::held(&site) && cdp_of(&site).is_none() {
        crate::hands::answer(&site, crate::hands::Answer::NoAnswer);
    }
    // The owner has the page: it is theirs until they give it back.
    if let Some(why) = crate::hands::busy(&site) {
        return Err(why);
    }
    let settings = store::load_settings();
    if settings.paused {
        return Err("the node is paused by its owner".into());
    }
    excluded(&settings, &site)?;
    let tab = tab_of(session);
    // The script's mark goes on before the holds are read, and a fill holds the page before it reads the marks
    // (`held_then_typed`), so of a script and a fill sent at once one always sees the other: never a script that ran
    // beside a secret typed after its check (external security review round 4, on #223).
    let marked = runs_script(args) && mark_scripted(&site, &tab);
    if let Err(e) = no_script_near_a_login(&site, &tab, args).and_then(|_| no_script_near_a_passkey(&site, args)).and_then(|_| no_read_where_nothing_hides(&site, &tab, args)) {
        if marked {
            unmark_scripted(&site, &tab);
        }
        return Err(e);
    }
    if let Some(u) = &opened {
        runs_in(&sockets(), &site, &store::profile_dir(u.host_str().unwrap_or_default()));
        // The page it is on, for the learner: its log grows with every answer the page loads, and the part of it a
        // later learn reads may start after the page was opened (`learn::learn_with`).
        let _ = std::fs::write(page_file(&site), u.as_str());
    }
    let closes = args.first().is_some_and(|v| v == "close");
    let out = if closes {
        close(&site, &tab)?
    } else {
        // Tabs gone idle close, and a new one finds room, before this one acts.
        if session != HEAL {
            sweep(&site, Some(&tab));
        }
        let out = Said::of(run(&site, Some(&tab), &script_timeout_first(args))?);
        if out.ok {
            let mut opened = OPENED.locked();
            if !opened.contains(&site) {
                opened.push(site.clone());
            }
            drop(opened);
            // The node's own heal is never the page the owner is shown.
            if session != HEAL {
                to_front(&site, session);
            }
        }
        out
    };
    // A session that closed what it had has no last site: its next command says to open a page, and starts no browser.
    if closes && out.ok {
        LAST.locked().retain(|(w, s)| !(w == session && *s == site));
    } else {
        browsed(session, &site);
    }
    let out = Said { out: unsaid(&site, out.out), err: unsaid(&site, out.err), ..out };
    let (text, err) = (out.out.trim_end().to_string(), out.err.trim_end().to_string());
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: site.clone(),
        what: described(args),
        kind: "browse".into(),
        result: if out.ok { "done" } else { "failed" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: (!out.ok).then(|| err.chars().take(200).collect()),
    });
    if !out.ok {
        return Err(if err.is_empty() { text } else { err });
    }
    if let (Some("fill" | "type"), Some(value)) = (args.first().map(String::as_str), args.get(2).filter(|v| v.trim().len() >= 2)) {
        let mut typed = TYPED.locked();
        typed.push((site.clone(), value.clone()));
        let n = typed.len();
        if n > TYPED_KEPT {
            typed.drain(..n - TYPED_KEPT);
        }
    }
    if matches!(args.first().map(String::as_str), Some("snapshot" | "get" | "eval")) && !text.is_empty() {
        let mut reads = READS.locked();
        let mut end = text.len().min(READ_LIMIT);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        reads.push((site.clone(), store::now() as f64, text[..end].to_string()));
        let n = reads.len();
        if n > READS_KEPT {
            reads.drain(..n - READS_KEPT);
        }
    }
    Ok(text)
}

/// What the browser said to one command: whether it did it, and what it printed.
struct Said {
    ok: bool,
    out: String,
    err: String,
}

impl Said {
    fn of(o: std::process::Output) -> Said {
        Said { ok: o.status.success(), out: String::from_utf8_lossy(&o.stdout).into_owned(), err: String::from_utf8_lossy(&o.stderr).into_owned() }
    }
}

/// What `close` from a session closes.
#[derive(Debug, PartialEq, Eq)]
enum Closing {
    /// The session's own tab: other sessions still have theirs.
    Tab,
    /// Nothing: the session has no tab there, and other sessions do.
    Nothing,
    /// The site's whole browser: no other session has a tab in it.
    Browser,
}

/// What `close` from the session whose tab is `tab` closes, given the labels of the tabs the site's browser has open
/// (`None` when it couldn't say) and how many other sessions' tabs the node noted there. A tab another session holds
/// keeps the browser open, whether or not this session has one of its own: closing never takes another session's
/// page. The node's own tab for healing a route (`heal_tab`) is nobody's session.
fn closing(labels: Option<&[String]>, tab: &str, others_noted: usize) -> Closing {
    let Some(labels) = labels else {
        return if others_noted > 0 { Closing::Nothing } else { Closing::Browser };
    };
    let heal = heal_tab();
    let others = labels.iter().any(|l| l != tab && *l != heal);
    match (labels.iter().any(|l| l == tab), others) {
        (_, false) => Closing::Browser,
        (true, true) => Closing::Tab,
        (false, true) => Closing::Nothing,
    }
}

/// `close` from the session whose tab is `tab`: its own tab while another session has one, else the site's browser.
fn close(site: &str, tab: &str) -> Result<Said, String> {
    let up = running(site);
    let labels = up.then(|| tab_labels(site)).flatten();
    let what = if up { closing(labels.as_deref(), tab, others(site, tab)) } else { Closing::Browser };
    match what {
        Closing::Tab => {
            let out = Said::of(run(site, None, &["tab", "close", tab])?);
            if out.ok {
                TABS.locked().retain(|h| !(h.site == site && h.tab == tab));
                scripts_closed(site, Some(tab));
                return Ok(Said { out: format!("Closed this session's tab. {site}'s browser stays open for the other sessions browsing it."), ..out });
            }
            Ok(out)
        }
        Closing::Nothing => {
            TABS.locked().retain(|h| !(h.site == site && h.tab == tab));
            scripts_closed(site, Some(tab));
            Ok(Said { ok: true, out: format!("This session has no tab open in {site}'s browser, so nothing was closed: other sessions' tabs stay open."), err: String::new() })
        }
        Closing::Browser => {
            let said = run(site, Some(tab), &["close"]);
            if browser_went(said.as_ref().is_ok_and(|o| o.status.success()), running(site)) {
                browser_gone(site);
            }
            Ok(Said::of(said?))
        }
    }
}

/// An eval's `--timeout <ms>` where the browser reads it, before the script, wherever the agent put it.
fn script_timeout_first(args: &[String]) -> Vec<String> {
    let mut args = args.to_vec();
    if args.first().map(String::as_str) == Some("eval") {
        if let Some(at) = args.iter().position(|a| a == "--timeout").filter(|at| *at > 1 && at + 1 < args.len()) {
            let ms = args.remove(at + 1);
            args.remove(at);
            args.splice(1..1, ["--timeout".to_string(), ms]);
        }
    }
    args
}

/// Refuses a site the owner excluded. The site's browser goes anywhere on the site, so a host of it that was excluded
/// excludes the whole site's browser.
fn excluded(settings: &store::Settings, site: &str) -> Result<(), String> {
    if settings.excluded.iter().any(|e| at_or_under(site, e) || same_site(site, e)) {
        return Err(format!("{site} is excluded from mapping in Settings"));
    }
    Ok(())
}

/// The vault login a command fills, if it is `fill <target> vault:…`.
pub fn vault_fill(args: &[String]) -> Option<crate::vault::Ref> {
    (args.len() == 3 && args[0] == "fill").then(|| crate::vault::Ref::parse(&args[2])).flatten()
}

/// What the browser's own frame check holds the field to: the login's site, and for a port-scoped login its whole
/// origin (https, that port), so a frame of the right site on another port or scheme gets nothing either.
fn frame_site(r: &crate::vault::Ref) -> String {
    let site = unbrowse_learn::identity::site_of(&r.site);
    match r.port() {
        Some(port) => format!("https://{site}:{port}"),
        None => site,
    }
}

/// Fills a login from the vault into `target`, for `who`. The node types the password itself, and only into a field
/// whose page and own frame are on the login's site: a page elsewhere (a lookalike, a redirect) or another site's
/// frame inside the right page gets nothing. The password goes to
/// the browser over its own socket, never on a command line, and the walk record says the login's name instead.
pub fn fill_from_vault(args: &[String], site: Option<&str>, who: &str, session: &str, keys: &dyn unbrowse_core::KeyStore) -> Result<String, String> {
    let settings = store::load_settings();
    if settings.paused {
        return Err("the node is paused by its owner".into());
    }
    let r = vault_fill(args).ok_or("fill <target> vault:<site>:<account>")?;
    let (site, _) = site_for(args, site, session)?;
    let tab = tab_of(session);
    if let Some(why) = crate::hands::busy(&site) {
        return Err(why);
    }
    excluded(&settings, &site)?;
    no_secret_after_a_script(&site, &tab)?;
    let target = &args[1];
    let page = run(&site, Some(&tab), &["get", "url"])?;
    let page = String::from_utf8_lossy(&page.stdout).trim().to_string();
    let at = url::Url::parse(&page).ok().and_then(|u| Some(format!("{}://{}", u.scheme(), u.host_str()?))).ok_or("open the login page first")?;
    if !r.fits_page(&page) {
        return Err(format!(
            "{} is the login for {}, and this page is on {at}: the node fills a login only into its own site, over https (and its own port, for a port-scoped login)",
            r.name(),
            r.site
        ));
    }
    let keep = crate::rootkey::vault_keep(Ok(keys))?;
    let password = crate::vault::secret_for(&keep, keys, &r)?;
    // The page's address is on the login's site, and the browser checks the field's own frame too: a frame from
    // another site inside a page of the right one gets nothing.
    let on = frame_site(&r);
    // A password goes only into a password field, a code only into a field made for one: the browser checks the
    // field it writes into, so a comment box on the right site never takes the login and posts it.
    let field = if r.code { "code" } else { "password" };
    // Held before it is typed, whatever the browser answers: a browser that types it and then fails (one too old to
    // check the field, a reply that times out) leaves the page holding it, and the hold must already be there.
    let held = document_of(&site, &tab).unwrap_or_else(|| place_of(&page));
    let sent = held_then_typed(&site, &tab, &password, &r.name(), &held, &page, || {
        send(&site, serde_json::json!({ "id": format!("vault-{}", store::now()), "action": "fill", "selector": target, "value": password, "as": r.name(), "site": on, "field": field, "tab": tab }))
            .and_then(|said| checked_field(&said))
    });
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: site.clone(),
        what: format!("Filled the vault login {} into {target}", r.name()),
        kind: "vault".into(),
        result: if sent.is_ok() { "done" } else { "failed" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: sent.as_ref().err().map(|e| e.chars().take(200).collect()),
    });
    sent?;
    crate::vault::keep_new(&keep, &r, who)?;
    browsed(session, &site);
    to_front(&site, session);
    // What a request carries of this typing is the login's name, as the walk record writes it.
    let mut typed = TYPED.locked();
    typed.push((site, r.name()));
    let n = typed.len();
    if n > TYPED_KEPT {
        typed.drain(..n - TYPED_KEPT);
    }
    Ok(format!("Filled {target} with {}", r.name()))
}

/// The browser's answer to a fill whose field it was asked to check: Ok only when it says it checked it. A browser
/// too old to check a field says nothing of it, and the fill counts as failed.
fn checked_field(said: &serde_json::Value) -> Result<serde_json::Value, String> {
    match said.get("field_checked").and_then(|c| c.as_bool()) {
        Some(true) => Ok(said.clone()),
        _ => Err("the node's browser didn't say it checked the field the secret went into: update the browser (unbrowse browser install) before filling from the vault".into()),
    }
}

/// The card field a command fills, if it is `fill <target> vault:card:…`.
pub fn card_fill(args: &[String]) -> Option<crate::vault::CardRef> {
    let stated = args.len() == 5 && args[3] == "--amount";
    ((args.len() == 3 || stated) && args[0] == "fill").then(|| crate::vault::CardRef::parse(&args[2])).flatten()
}

/// What a card fill says the checkout costs: `fill <target> vault:card:… --amount 12.50`.
pub fn card_amount(args: &[String]) -> Option<f64> {
    (args.len() == 5 && args[3] == "--amount").then(|| args[4].trim().parse().ok()).flatten()
}

/// Whether `text` shows `amount` as a number of its own, however it is written (`12.50`, `12,50`, `1,234.50`). The node
/// can't tell a total from any other number on the page, so this only stops an agent stating an amount the page never
/// shows: what a limit trusts past that is the agent's word and the site's the owner named.
pub fn shows_amount(text: &str, amount: f64) -> bool {
    let same = |t: &str| t.parse::<f64>().is_ok_and(|n| (n - amount).abs() < 0.005);
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).map(|t| t.trim_matches(|c| c == '.' || c == ',')).any(|t| {
        !t.is_empty() && (same(&t.replace(',', "")) || (t.matches(',').count() == 1 && !t.contains('.') && same(&t.replace(',', "."))))
    })
}

/// Whether this session's checkout page shows `amount`.
pub fn checkout_shows(site: &str, session: &str, amount: f64) -> bool {
    run(site, Some(&tab_of(session)), &["get", "text", "body"]).ok().filter(|o| o.status.success()).is_some_and(|o| shows_amount(&String::from_utf8_lossy(&o.stdout), amount))
}

/// How long the owner's approval of one checkout lasts: long enough to fill the number, expiry, code and name and
/// send the form, short enough that a later purchase asks again.
pub const CARD_GRANT_SECS: u64 = 600;

/// The checkouts the owner approved: (the page's site, the card's label, the browsing session whose checkout they
/// saw, until when). Kept in memory only, so a node that restarts asks again.
static GRANTS: Mutex<Vec<(String, String, String, u64)>> = Mutex::new(Vec::new());

/// Records the owner's approval of paying with `label` on `site`'s page, in `session`'s tab, for [`CARD_GRANT_SECS`].
/// The approval is for the checkout the owner saw: another session's checkout on the same site, in a tab of its own,
/// is another purchase and asks again.
pub fn grant_card(site: &str, label: &str, session: &str) {
    let now = store::now();
    let mut g = GRANTS.locked();
    g.retain(|(s, l, w, until)| *until > now && !(s == site && l == label && w == session));
    g.push((site.to_string(), label.to_string(), session.to_string(), now + CARD_GRANT_SECS));
}

/// Whether the owner approved paying with `label` on `site`'s page in `session`'s tab, and the approval hasn't run
/// out.
pub fn card_granted(site: &str, label: &str, session: &str) -> bool {
    let now = store::now();
    GRANTS.locked().iter().any(|(s, l, w, until)| s == site && l == label && w == session && *until > now)
}

/// The site of the page `session`'s tab of `site`'s browser shows, if it came over https: the only page a card goes
/// into.
pub fn checkout_site(site: &str, session: &str) -> Result<(String, String), String> {
    let page = run(site, Some(&tab_of(session)), &["get", "url"])?;
    let page = String::from_utf8_lossy(&page.stdout).trim().to_string();
    let u = url::Url::parse(&page).map_err(|_| "open the checkout page first")?;
    let host = u.host_str().ok_or("open the checkout page first")?;
    if u.scheme() != "https" {
        return Err(format!("this page is on {}://{host}: a card goes only into a page that came over https", u.scheme()));
    }
    Ok((site_of(host), page))
}

/// Fills a card field from the vault into `target`, for `who`, once the owner approved paying with that card on this
/// page's site ([`grant_card`]; the agent API asks them first). The node types the value itself, and only into a field
/// whose own frame is on the page's site: a frame from another site inside the checkout gets nothing. The value goes
/// to the browser over its own socket, never on a command line; the walk record says the reference, and what the
/// browser says back says the reference where the page shows the number, the expiry or the code.
pub fn fill_card(args: &[String], site: Option<&str>, who: &str, session: &str, keys: &dyn unbrowse_core::KeyStore) -> Result<String, String> {
    let settings = store::load_settings();
    if settings.paused {
        return Err("the node is paused by its owner".into());
    }
    let r = card_fill(args).ok_or("fill <target> vault:card:<label>:<field>")?;
    let (site, _) = site_for(args, site, session)?;
    let tab = tab_of(session);
    if let Some(why) = crate::hands::busy(&site) {
        return Err(why);
    }
    excluded(&settings, &site)?;
    no_secret_after_a_script(&site, &tab)?;
    let target = &args[1];
    let (on, page) = checkout_site(&site, session)?;
    if !card_granted(&on, &r.label, session) {
        return Err(format!("the owner hasn't approved paying with {} on {on}: fill it through the node's agent API, which asks them", r.shown()?));
    }
    let keep = crate::rootkey::vault_keep(Ok(keys))?;
    let value = crate::vault::card_value(&keep, &r)?;
    // The number, code and expiry go in under their reference, so the walk record and every request after say it
    // instead. A month, a year or a name goes in as itself: naming it would rename every "12" the record holds.
    let mut cmd = serde_json::json!({ "id": format!("vault-{}", store::now()), "action": "fill", "selector": target, "value": value.as_str(), "site": on, "tab": tab });
    if r.field.is_secret() {
        cmd["as"] = serde_json::json!(r.name());
        // The number, code and expiry go only into an input, never free text or editable content.
        cmd["field"] = serde_json::json!("card");
    }
    let checks = r.field.is_secret();
    if r.field.is_secret() {
        // Held before it is typed, as a vault login is; the number also as the page may show it back, in fours.
        let held = document_of(&site, &tab).unwrap_or_else(|| place_of(&page));
        hold_secret(&site, &value, &r.name(), &held, &page);
        if r.field == unbrowse_core::CardField::Number {
            let grouped = value.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ");
            hold_secret(&site, &grouped, &r.name(), &held, &page);
        }
        // As for a login (`held_then_typed`): read the marks again now the page is held.
        no_secret_after_a_script(&site, &tab)?;
    }
    let sent = send(&site, cmd).and_then(|said| if checks { checked_field(&said) } else { Ok(said) });
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: site.clone(),
        what: format!("Filled {} from {} into {target}", r.field.name(), r.shown()?),
        kind: "vault".into(),
        result: if sent.is_ok() { "done" } else { "failed" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: sent.as_ref().err().map(|e| e.chars().take(200).collect()),
    });
    sent?;
    browsed(session, &site);
    to_front(&site, session);
    // What a request carries of this typing: the reference for a named field, the value itself for the others.
    let mut typed = TYPED.locked();
    typed.push((site, if r.field.is_secret() { r.name() } else { value.to_string() }));
    let n = typed.len();
    if n > TYPED_KEPT {
        typed.drain(..n - TYPED_KEPT);
    }
    Ok(format!("Filled {target} with {}", r.name()))
}

/// Has `site`'s browser name `value` in its walk record, in what it already wrote and from now on: for a secret the
/// owner typed by hand, or a value the learner found the site only checks. A browser that isn't running has nothing
/// open to rewrite; its record is read again only by the learner, which keeps no secret's value. This is the node's
/// own housekeeping: it never waits behind the agents' commands on the site ([`send_now`]), a browser busy with a
/// long one names it before it writes anything else, and an attempt that fails is tried again. Err says the record
/// may still hold it.
pub fn forget(site: &str, value: &str) -> Result<(), String> {
    let mut last = String::new();
    for wait in [0, 250, 1000] {
        // The file, not `running`: a door nothing answers at may be a browser that hung, so this says the value may
        // still be in the record rather than call it done.
        if !door(site).exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
        let cmd = serde_json::json!({ "id": format!("forget-{}", store::now()), "action": "capture_forget", "value": value });
        match send_now(site, cmd, FORGET_WAIT) {
            Ok(_) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(format!("{site}'s browser didn't take the value out of its walk record: {last}"))
}

/// How long one try at [`forget`] waits for the browser's answer. A browser busy with another command answers at
/// once (the value is named before it writes anything else), so a wait this long is a browser that hung.
const FORGET_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// One request to a site's browser over its socket, as the CLI sends it, in its turn behind other sessions' commands:
/// for what must never be on a command line.
fn send(site: &str, cmd: serde_json::Value) -> Result<serde_json::Value, String> {
    let gate = gate(&format!("site:{site}"));
    let _turn = take_turn(&gate, site)?;
    send_now(site, cmd, std::time::Duration::from_secs(60))
}

/// One request to a site's browser over its socket now, waiting up to `wait` for its answer: for the node's own
/// housekeeping (a secret to forget, the browser's tabs and DevTools address), which never waits its turn behind
/// the agents' commands. A browser busy with one answers these without waiting for it. Never launches a browser.
fn send_now(site: &str, mut cmd: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, String> {
    use std::io::{BufRead, BufReader, Write};
    cmd["noLaunch"] = serde_json::json!(true);
    let not_running = || "open the login page first: the site's browser isn't running".to_string();
    #[cfg(unix)]
    let mut stream = std::os::unix::net::UnixStream::connect(door(site)).map_err(|_| not_running())?;
    #[cfg(windows)]
    let mut stream = {
        let port: u16 = std::fs::read_to_string(door(site)).ok().and_then(|p| p.trim().parse().ok()).ok_or_else(not_running)?;
        std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|_| not_running())?
    };
    let _ = stream.set_read_timeout(Some(wait));
    stream.write_all(format!("{cmd}\n").as_bytes()).map_err(|e| format!("the node's browser didn't take it: {e}"))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| format!("the node's browser didn't answer: {e}"))?;
    let reply: serde_json::Value = serde_json::from_str(&line).map_err(|_| "the node's browser answered with something else".to_string())?;
    if reply["success"].as_bool() == Some(true) {
        Ok(reply["data"].clone())
    } else {
        Err(reply["error"].as_str().unwrap_or("the browser couldn't fill it").to_string())
    }
}

/// The action as the activity log shows it: what was done and where, never what was typed or run.
fn described(args: &[String]) -> String {
    let verb = args.first().map(String::as_str).unwrap_or_default();
    let target = args.get(1).map(String::as_str).unwrap_or_default();
    match verb {
        "fill" | "type" => format!("Typed into {target}"),
        "eval" => "Ran a script on the page".into(),
        "upload" => format!("Uploaded a file to {target}"),
        "open" | "goto" | "navigate" => format!("Opened {}", target.split('?').next().unwrap_or(target)),
        _ if target.is_empty() => format!("Browser: {verb}"),
        _ => format!("Browser: {verb} {target}"),
    }
}

/// Where the node's browsers listen: their own folder, apart from any other agent-browser on this machine.
fn sockets() -> PathBuf {
    store::home().join("browser")
}

/// Where a site's running browser answers: its socket, or on Windows the file holding its port on 127.0.0.1.
fn door(site: &str) -> PathBuf {
    sockets().join(format!("{}.{}", session_of(site), if cfg!(windows) { "port" } else { "sock" }))
}

/// Whether something answers at the door file `file`. The file alone says nothing: a browser that died left it behind.
fn answers(file: &Path) -> bool {
    #[cfg(unix)]
    return std::os::unix::net::UnixStream::connect(file).is_ok();
    #[cfg(windows)]
    return std::fs::read_to_string(file).ok().and_then(|p| p.trim().parse::<u16>().ok()).is_some_and(|port| std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
}

/// Whether `site`'s browser is running: it answers at its door. Connecting costs a browser nothing, and only a command
/// counts as use of it.
fn running(site: &str) -> bool {
    answers(&door(site))
}

/// Where a site's session keeps the profile its browser runs in, beside its socket in `sockets`.
fn profile_file(sockets: &Path, site: &str) -> PathBuf {
    sockets.join(format!("{}.profile", session_of(site)))
}

/// Has a site's browser run in `profile` from the next command until it is closed. A session already running in a
/// profile keeps it: a page of another host on the same site opens in the browser that is open.
fn runs_in(sockets: &Path, site: &str, profile: &Path) {
    let file = profile_file(sockets, site);
    if !file.exists() {
        let _ = std::fs::create_dir_all(sockets);
        let _ = std::fs::write(&file, profile.to_string_lossy().as_bytes());
    }
}

/// A closed browser is launched afresh by the next page opened.
fn closed(sockets: &Path, site: &str) {
    let _ = std::fs::remove_file(profile_file(sockets, site));
}

/// How a site's browser is launched, given on every command alike: a command that names a launch the browser isn't
/// running relaunches it, and the page it had open is gone. Always in the site's own profile, from `profiles`: the
/// one its first page opened in, else the site's own before any page has (a browser with no profile named would be
/// the one every other profile-less browser on this machine shares).
fn launch(sockets: &Path, profiles: &Path, site: &str) -> Vec<String> {
    let profile = match std::fs::read_to_string(profile_file(sockets, site)) {
        Ok(profile) if !profile.trim().is_empty() => profile.trim().to_string(),
        _ => profiles.join(site).to_string_lossy().into_owned(),
    };
    let mut switches: Vec<String> = vec!["--disable-blink-features=AutomationControlled".into()];
    // The browser's own page loads resolve through the node's egress rule too (`unbrowse_learn::proxy`), so a page an
    // agent opens can't point a public name at the owner's loopback, intranet or the metadata address. The tunnel
    // carries the browser's own TLS, so a site still reads the browser's handshake.
    match unbrowse_learn::proxy::flags() {
        Some(flags) => switches.extend(flags),
        None => eprintln!("browser: the egress proxy didn't start: pages resolve in the browser"),
    }
    // The CLI takes one value after `--args`, its switches separated by commas: a second argument after it is read as
    // the command, and every command fails ("Unknown command: --proxy-server=…", 13.16.0).
    vec!["--profile".into(), profile, "--args".into(), switches.join(",")]
}

/// The browser CLI for a site's session. Every command the node gives goes through this, with capture on: the
/// first command starts the session's browser (the one `browsers` picks), and a browser started without capture
/// would record nothing for the node to learn. With a `tab`, the command acts on that tab of the browser, made the
/// first time it is named; without, on whichever tab the browser has in front.
fn cli(site: &str, tab: Option<&str>) -> Result<Command, String> {
    let (dir, sockets) = (capture_dir(), sockets());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::create_dir_all(&sockets);
    let chromium = crate::browsers::current().ok_or_else(crate::browsers::missing)?;
    // Named whole: the CLI runs in the node's folder, where a relative name would be another file.
    let binary = binary()?;
    let mut cmd = Command::new(std::path::absolute(&binary).unwrap_or(binary));
    unbrowse_learn::mint::on_its_own(&mut cmd, &store::home())?;
    cmd.env("UNBROWSE_CAPTURE_DIR", &dir).env("AGENT_BROWSER_SOCKET_DIR", &sockets).env("AGENT_BROWSER_EXECUTABLE_PATH", chromium);
    in_tab(&mut cmd, tab);
    cmd.args(["--session", &session_of(site)]).args(launch(&sockets, &store::profiles_dir(), site));
    Ok(cmd)
}

/// Has the browser run `cmd` in `tab`: the CLI names it on the command (`AGENT_BROWSER_TAB`), and the browser switches
/// to that tab, making it the first time, before running it. Never inherited: `on_its_own` drops what the node was
/// started with.
fn in_tab(cmd: &mut Command, tab: Option<&str>) {
    match tab {
        Some(tab) => cmd.env("AGENT_BROWSER_TAB", tab),
        None => cmd.env_remove("AGENT_BROWSER_TAB"),
    };
}

/// How long a command waits its turn at a site's browser, behind other sessions' commands, before saying it's busy.
const TURN_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// How long the first command of a site's browser waits for a walk already working in the site's profile to end.
const PROFILE_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// One lock per name: a site's browser (`site:<site>`), a profile (`profile:<path>`).
fn gate(name: &str) -> std::sync::Arc<Mutex<()>> {
    static GATES: Mutex<Vec<(String, std::sync::Arc<Mutex<()>>)>> = Mutex::new(Vec::new());
    let mut gates = GATES.locked();
    if let Some((_, g)) = gates.iter().find(|(n, _)| n == name) {
        return g.clone();
    }
    let g = std::sync::Arc::new(Mutex::new(()));
    gates.push((name.to_string(), g.clone()));
    g
}

/// Holds `gate` once it is free, waiting up to `most`.
fn hold(gate: &Mutex<()>, most: std::time::Duration) -> Option<std::sync::MutexGuard<'_, ()>> {
    let since = std::time::Instant::now();
    loop {
        match gate.try_lock() {
            Ok(held) => return Some(held),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(_) if since.elapsed() < most => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
}

/// Waits this command's turn at `site`'s browser. The browser runs one command at a time; waiting here instead of
/// at its socket keeps another session's long command from running out the time this one's answer is given.
fn take_turn<'a>(gate: &'a Mutex<()>, site: &str) -> Result<std::sync::MutexGuard<'a, ()>, String> {
    hold(gate, TURN_WAIT).ok_or_else(|| format!("{site}'s browser was busy with other sessions' commands for {} s: try again shortly", TURN_WAIT.as_secs()))
}

/// Runs one command of the browser CLI on `site`'s browser, in `tab`, in its turn. The first command, which starts the
/// browser, waits for a walk working in the profile it opens (`hold_profile`): the profile opens in one browser at a
/// time.
fn run<S: AsRef<std::ffi::OsStr>>(site: &str, tab: Option<&str>, args: &[S]) -> Result<std::process::Output, String> {
    let gate = gate(&format!("site:{site}"));
    let _turn = take_turn(&gate, site)?;
    let _profile = (!running(site)).then(|| hold_profile(&launch_profile(site)));
    cli(site, tab)?.args(args).output().map_err(|e| format!("the node's browser didn't start: {e}"))
}

/// The profile `site`'s browser runs in, or starts in.
fn launch_profile(site: &str) -> PathBuf {
    PathBuf::from(&launch(&sockets(), &store::profiles_dir(), site)[1])
}

/// The profiles held now by a browser launched in them (`hold_profile`).
static PROFILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static PROFILE_FREED: std::sync::Condvar = std::sync::Condvar::new();

/// Holds the profile at `profile` while a browser launched in it works: a walk (`learn::walk_as`), or a site's
/// browser while it starts. Another that wants the profile waits for it (up to `PROFILE_WAIT`) instead of failing on
/// the profile's lock, and goes ahead after that, as it would have.
pub fn hold_profile(profile: &Path) -> ProfileHeld {
    let since = std::time::Instant::now();
    let mut held = PROFILES.locked();
    while held.iter().any(|p| p == profile) {
        let Some(left) = PROFILE_WAIT.checked_sub(since.elapsed()) else { return ProfileHeld(None) };
        held = PROFILE_FREED.wait_timeout(held, left).unwrap_or_else(|p| p.into_inner()).0;
    }
    held.push(profile.to_path_buf());
    ProfileHeld(Some(profile.to_path_buf()))
}

/// A profile held by [`hold_profile`], given back when dropped.
pub struct ProfileHeld(Option<PathBuf>);

impl Drop for ProfileHeld {
    fn drop(&mut self) {
        if let Some(profile) = self.0.take() {
            let mut held = PROFILES.locked();
            if let Some(at) = held.iter().position(|p| *p == profile) {
                held.remove(at);
            }
            PROFILE_FREED.notify_all();
        }
    }
}

/// The DevTools address of a browser already running in the profile at `profile`, if one is: the node's browser for
/// the site, else any other the profile is open in (one a walk left open for a person), found by the address the
/// browser writes into its profile. A walk works in it, in a tab of its own, since the profile opens in one browser at
/// a time.
pub fn browser_in(host: &str, profile: &Path) -> Option<String> {
    cdp_of(host).or_else(|| listening_in(profile))
}

/// The DevTools address the browser running in `profile` wrote there (`DevToolsActivePort`: its port, then its
/// path), when a browser answers at it as that one.
fn listening_in(profile: &Path) -> Option<String> {
    use std::io::{Read, Write};
    let written = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    let mut lines = written.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim().to_string();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500)).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
    stream.write_all(format!("GET /json/version HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).ok()?;
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    let ws = format!("ws://127.0.0.1:{port}{path}");
    // Another process that took the port since answers with another browser's address, or none.
    answer.contains(&path).then_some(ws)
}

/// The tabs `site`'s browser has open, as it lists them (`label`, `targetId`, `url`, `title`). Asking never starts a
/// browser.
fn tabs(site: &str) -> Option<Vec<serde_json::Value>> {
    if !running(site) {
        return None;
    }
    let data = send_now(site, serde_json::json!({ "id": format!("tabs-{}", store::now()), "action": "tab_list" }), ASK_WAIT).ok()?;
    data.get("tabs")?.as_array().cloned()
}

/// How long the node's own questions to a browser (its tabs, its DevTools address) wait for an answer. A browser busy
/// with an agent's command answers them as they were after its last one.
const ASK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The labels of the tabs `site`'s browser has open: the sessions' tabs.
fn tab_labels(site: &str) -> Option<Vec<String>> {
    Some(tabs(site)?.iter().filter_map(|t| t["label"].as_str().map(String::from)).collect())
}

/// What `site`'s browser says of the tab named `tab` (its `targetId`, `url`, `title`), when it has one. Asking never
/// starts a browser, nor makes the tab.
fn tab_info(site: &str, tab: &str) -> Option<serde_json::Value> {
    tabs(site)?.into_iter().find(|t| t["label"] == tab)
}

/// The DevTools target of the tab named `tab` in `site`'s browser, when it has one: the page the owner's window shows
/// for the session that tab is.
pub fn target_of(site: &str, tab: &str) -> Option<String> {
    tab_info(site, tab)?["targetId"].as_str().map(String::from)
}

/// The cookies the node's browser holds now, each with the domain it was set for: the session a route learned from
/// this browsing runs with. Asking never starts a browser that isn't running.
pub fn cookies(site: &str) -> Vec<(String, String, String)> {
    if !running(site) {
        return Vec::new();
    }
    let Ok(out) = run(site, None, &["--json", "cookies", "get"]) else { return Vec::new() };
    unbrowse_learn::mint::cookies_of(&String::from_utf8_lossy(&out.stdout))
}

/// The DevTools address of the node's browser for a site, when one is running: a walk or a heal on that site
/// works in it, since the site's profile can only be open in one browser at a time.
///
/// The node's own question: it never waits behind the agents' commands on the site ([`send_now`]).
pub fn cdp_of(site: &str) -> Option<String> {
    let site = site_of(site);
    if !running(&site) {
        return None;
    }
    let data = send_now(&site, serde_json::json!({ "id": format!("cdp-{}", store::now()), "action": "cdp_url" }), ASK_WAIT).ok()?;
    data.get("cdpUrl").and_then(|u| u.as_str()).filter(|u| u.starts_with("ws")).map(String::from)
}

/// The profile the node's browser for a site is running in, when one is running: a profile is open in one browser at
/// a time, so anything else that writes to it goes through that browser.
pub fn profile_in_use(site: &str) -> Option<PathBuf> {
    let site = site_of(site);
    if !running(&site) {
        return None;
    }
    let p = std::fs::read_to_string(profile_file(&sockets(), &site)).ok()?;
    (!p.trim().is_empty()).then(|| PathBuf::from(p.trim()))
}

/// The sites with a browser open that agents opened, oldest first.
pub fn open_sites() -> Vec<String> {
    OPENED.locked().iter().filter(|s| running(s)).cloned().collect()
}

/// The address of the page open in `tab` of `site`'s browser, else in the tab it has in front. Asking never starts
/// a browser that isn't running, nor makes the tab.
pub fn page_url(site: &str, tab: Option<&str>) -> Option<String> {
    if !running(site) {
        return None;
    }
    let url = match tab {
        Some(tab) => tab_info(site, tab)?["url"].as_str()?.to_string(),
        None => {
            let out = run(site, None, &["get", "url"]).ok().filter(|o| o.status.success())?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };
    url.starts_with("http").then_some(url)
}

/// What `tab` of `site`'s browser shows: the page's address, and its readable text (the body's) with the state of its
/// controls (what is checked, selected, typed: the snapshot's), compared by a digest. A click on a radio or a box
/// changes no text, only a control's state. None when the browser can't say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub url: String,
    pub content: u64,
}

/// What `tab` of `site`'s browser shows now. Asking never starts a browser that isn't running.
pub fn look(site: &str, tab: &str) -> Option<Look> {
    use std::hash::{Hash, Hasher};
    let url = page_url(site, Some(tab))?;
    let out = run(site, Some(tab), &["get", "text", "body"]).ok().filter(|o| o.status.success())?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    String::from_utf8_lossy(&out.stdout).split_whitespace().for_each(|w| w.hash(&mut h));
    if let Some(controls) = run(site, Some(tab), &["snapshot", "-i"]).ok().filter(|o| o.status.success()) {
        controls_state(&String::from_utf8_lossy(&controls.stdout)).hash(&mut h);
    }
    Some(Look { url, content: h.finish() })
}

/// The state of a page's controls, from its interactive snapshot (`snapshot -i`), without the refs the browser numbers
/// them by: the same controls in the same state read the same, whatever refs a new snapshot hands out.
fn controls_state(snapshot: &str) -> String {
    snapshot
        .lines()
        .map(|l| {
            let mut out = String::new();
            let mut rest = l;
            while let Some(at) = rest.find("ref=") {
                out.push_str(&rest[..at]);
                rest = rest[at..].trim_start_matches("ref=").trim_start_matches(|c: char| c.is_alphanumeric());
            }
            out.push_str(rest);
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a step came to, read from the walk: what it asked for, against what landed.
#[derive(Debug, PartialEq, Eq)]
pub enum Came {
    /// It did something: the page went somewhere or showed something else.
    Done,
    /// A click that changed nothing: the same address, the same content. A signed-out page often leaves a control
    /// for its members that way (a list's next page), with nothing to say why.
    Unchanged,
    /// The site sent the page elsewhere instead of the one asked for, naming it to come back to (`answer::detour`):
    /// a sign-in, a wall.
    Walled { at: String },
}

/// What a step of `verb` came to: `asked` is the page it opened (for open, goto and navigate), `before` and `after`
/// what the tab showed around it. A step that landed on a page naming the one it was on or asked for, to come back
/// to, was walled; a click after which the tab shows the same address and the same content changed nothing. Anything
/// the browser couldn't say counts as done, as the browser said.
pub fn came_to(verb: &str, asked: Option<&str>, before: Option<&Look>, after: Option<&Look>) -> Came {
    let Some(after) = after else { return Came::Done };
    let Ok(landed) = url::Url::parse(&after.url) else { return Came::Done };
    let wanted = asked.map(String::from).or_else(|| before.map(|b| b.url.clone()));
    if let Some(wanted) = wanted.and_then(|w| url::Url::parse(&w).ok()) {
        if unbrowse_learn::answer::detour(&wanted, &landed) {
            return Came::Walled { at: after.url.clone() };
        }
    }
    match before {
        Some(b) if matches!(verb, "click" | "dblclick") && b == after => Came::Unchanged,
        _ => Came::Done,
    }
}

/// The site `session` browsed last, if any.
pub fn last_site(session: &str) -> Option<String> {
    LAST.locked().iter().find(|(w, _)| w == session).map(|(_, s)| s.clone())
}

#[cfg(test)]
mod tests;
