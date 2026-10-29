//! The node's browser, driven by hand: an agent that has to act on a page (log in, fill a form, send a message)
//! opens, reads, clicks and types through the node, never a browser of its own. Every action runs in the node's
//! browser, in the site's own profile, with capture on, so the flow is the node's to learn from
//! (`learn::learn_auto`): the call the agent's typing set off becomes a route, and the logins it used stay here.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use unbrowse_learn::identity::{at_or_under, on_site, site_of};

use crate::store::{self, Activity};

/// What an agent may ask the browser to do: the page-driving commands, never the ones that pick another browser,
/// profile or session.
const COMMANDS: &[&str] = &[
    "open", "goto", "navigate", "snapshot", "click", "dblclick", "fill", "type", "press", "select", "check", "uncheck",
    "hover", "focus", "scroll", "scrollintoview", "upload", "get", "is", "find", "wait", "back", "forward", "reload",
    "eval", "screenshot", "close",
];

/// The flags those commands read. A flag outside these would be one that launches the browser some other way.
const FLAGS: &[&str] = &[
    "-i", "--interactive", "-c", "--compact", "-d", "--depth", "-s", "--selector", "--full", "--text", "--url", "--load",
    "--fn", "--timeout", "--annotate", "--name", "--exact",
];

/// The site the agent last browsed, for a command that names none.
static LAST: Mutex<Option<String>> = Mutex::new(None);

/// The sites whose browser agents have opened since the node started, oldest first: the ones the owner can take
/// over from the window.
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the agent said it is doing on each site: what the node names the routes it learns there.
static GOALS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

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
const FILLED_KEPT: usize = 16;

/// `text` from `site`'s browser, with every password the node filled there from the vault said as its login's name.
fn unsaid(site: &str, text: String) -> String {
    FILLED.lock().unwrap().iter().filter(|(s, ..)| s == site).fold(text, |t, (_, password, name, _)| t.replace(password.as_str(), name))
}

/// Refuses a script on a page the node filled a vault password into: a script can read the field and send it
/// anywhere, which no scrubbing of what comes back can stop. Once the browser is on another address (the sign-in
/// went through, or the agent opened something else), or the page holds no password field any more (an app that
/// signs in without changing its address takes the form away), scripts run again.
fn no_script_near_a_login(site: &str, args: &[String]) -> Result<(), String> {
    if args.first().map(String::as_str) != Some("eval") {
        return Ok(());
    }
    if !FILLED.lock().unwrap().iter().any(|(s, ..)| s == site) {
        return Ok(());
    }
    let ask = |what: &[&str]| cli(site).ok()?.args(what).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let now = ask(&["get", "url"]).unwrap_or_default();
    if holds_a_secret(site, &now, || ask(&["get", "count", "input[type=password]"])) {
        return Err("this page holds a secret the node filled from the vault or the owner typed by hand, so it runs no script here while it may still hold it: a script could read it. Submit the form or open another page first".into());
    }
    Ok(())
}

/// Whether the page at `now` in `site`'s browser may still hold a secret the node typed. `password_fields` counts the
/// page's password fields, asked only when it can decide: a password field that has gone took its password with it,
/// but a one-time code sits in an ordinary field no count can tell from any other, so a page the node typed a code
/// into holds it for as long as the agent is on it.
fn holds_a_secret(site: &str, now: &str, password_fields: impl FnOnce() -> Option<String>) -> bool {
    let filled = FILLED.lock().unwrap();
    let here: Vec<&String> = filled.iter().filter(|(s, ..)| s == site).filter(|(.., page)| now.is_empty() || page == now).map(|(_, _, name, _)| name).collect();
    if here.is_empty() {
        return false;
    }
    // A code, and anything the owner typed by hand, may sit in a field no count can tell from any other.
    let code = here.iter().any(|name| name.starts_with("vault:code:") || name.as_str() == crate::hands::BY_OWNER);
    drop(filled);
    now.is_empty() || code || password_fields().as_deref() != Some("0")
}

/// Something the owner typed by hand into a secret field of `site`'s page (`hands`): said as `[typed by the owner]`
/// in everything the browser returns to an agent, and no agent script runs on that page while it may hold it.
pub fn owner_typed(site: &str, secret: &str, page: &str) {
    if secret.is_empty() {
        return;
    }
    let mut filled = FILLED.lock().unwrap();
    // A password the node filled from the vault keeps its login's name.
    if filled.iter().any(|(s, p, name, _)| s == site && p == secret && name.starts_with("vault:")) {
        return;
    }
    filled.retain(|(s, p, ..)| !(s == site && p == secret));
    filled.push((site.to_string(), secret.to_string(), crate::hands::BY_OWNER.to_string(), page.to_string()));
    let n = filled.len();
    if n > FILLED_KEPT {
        filled.drain(..n - FILLED_KEPT);
    }
}

/// What the agent read on `site`, with when.
pub fn reads(site: &str) -> Vec<(f64, String)> {
    READS.lock().unwrap().iter().filter(|(s, _, _)| s == site).map(|(_, t, text)| (*t, text.clone())).collect()
}

/// What the agent typed on each site lately, held in memory only: a click waits for the request that carries it.
static TYPED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
const TYPED_KEPT: usize = 8;

/// The routes learned from browsing each site since its browser opened. Each browse reply names them, so the agent
/// calls a route as soon as it exists instead of clicking through its flow again.
static LEARNED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Notes a route learned (or found already known) from browsing `site`.
pub fn note_learned(site: &str, id: &str) {
    let mut learned = LEARNED.lock().unwrap();
    if !learned.iter().any(|(s, i)| s == site && i == id) {
        learned.push((site.to_string(), id.to_string()));
    }
}

/// The routes learned from browsing `site` since its browser opened, oldest first.
pub fn learned(site: &str) -> Vec<String> {
    LEARNED.lock().unwrap().iter().filter(|(s, _)| s == site).map(|(_, i)| i.clone()).collect()
}

/// Waits for what a command set off to land. A request carrying something typed on the site ends the wait as soon
/// as it is logged (it was sent and answered); else the wait ends once the site's own hosts have been quiet for
/// `quiet`. Other hosts' calls (a page's ads and beacons, which never stop) keep nothing waiting. `most` at the
/// longest.
pub fn settle(site: &str, quiet: std::time::Duration, most: std::time::Duration) {
    use std::io::{Read, Seek, SeekFrom};
    let log = capture_dir().join(format!("{}.jsonl", session_of(site)));
    let suffix = site_of(site);
    let typed: Vec<String> = TYPED.lock().unwrap().iter().filter(|(s, _)| *s == site).map(|(_, v)| v.clone()).collect();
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
    TYPED.lock().unwrap().iter().any(|(s, _)| s == site)
}

/// Forgets what browsing `site` learned and what was typed there: its browser closed.
pub fn forget_learned(site: &str) {
    LEARNED.lock().unwrap().retain(|(s, _)| s != site);
    TYPED.lock().unwrap().retain(|(s, _)| s != site);
}

/// Remembers what the agent is doing on `site`.
pub fn set_goal(site: &str, goal: &str) {
    let mut goals = GOALS.lock().unwrap();
    goals.retain(|(s, _)| s != site);
    if !goal.trim().is_empty() {
        goals.push((site.to_string(), goal.trim().to_string()));
    }
}

/// What the agent last said it is doing on `site`.
pub fn goal_of(site: &str) -> Option<String> {
    GOALS.lock().unwrap().iter().find(|(s, _)| s == site).map(|(_, g)| g.clone())
}

/// Where every browsing session's log lands: the node's to learn from, beside its other data.
pub fn capture_dir() -> PathBuf {
    store::home().join("browse")
}

/// The session for a site: one browser per site, so a login holds across the agent's steps.
pub fn session_of(site: &str) -> String {
    format!("browse_{}", site.replace(|c: char| !c.is_ascii_alphanumeric(), "_"))
}

/// The browser engine's CLI: `UNBROWSE_BROWSER`, else `agent-browser` beside the node, else the CLI built beside
/// the engine the node links. Never the PATH's: an `agent-browser` there may be a build without capture, and
/// browsing through it would teach the node nothing.
pub(crate) fn binary() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("UNBROWSE_BROWSER") {
        return Ok(PathBuf::from(p));
    }
    let name = format!("agent-browser{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(&name)));
    let engine = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../unbrowse-browser/cli/target");
    [beside, Some(engine.join("release").join(&name)), Some(engine.join("debug").join(&name))]
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .ok_or_else(|| "the node can't find its browser: set UNBROWSE_BROWSER to the agent-browser binary".into())
}

/// Checks the command is one an agent may give, and says which site it acts on: the opened page's, else the one
/// named, else the last one browsed.
fn site_for(args: &[String], site: Option<&str>) -> Result<(String, Option<url::Url>), String> {
    let verb = args.first().ok_or("say what to do, e.g. [\"open\", \"https://example.com\"] or [\"snapshot\", \"-i\"]")?;
    if !COMMANDS.contains(&verb.as_str()) {
        return Err(format!("the node's browser doesn't take {verb}; it takes {}", COMMANDS.join(", ")));
    }
    if let Some(flag) = args.iter().find(|a| a.starts_with('-') && a.len() > 1 && !FLAGS.contains(&a.split('=').next().unwrap_or(a))) {
        if !flag[1..].chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err(format!("{flag} isn't for agents: the node picks the browser, its profile and its session"));
        }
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
    }
    // A vault login is typed by the node, into its own field: anywhere else its name would go to the page as text.
    if args.iter().enumerate().any(|(n, a)| crate::vault::Ref::parse(a).is_some() && !(verb == "fill" && n == 2 && args.len() == 3)) {
        return Err("a vault login goes in with fill <ref> vault:<site>:<account>, one field at a time".into());
    }
    let site = match (&opened, site.filter(|s| !s.trim().is_empty())) {
        (Some(u), _) => u.host_str().map(site_of),
        (None, Some(s)) => Some(site_of(s.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or(s))),
        (None, None) => LAST.lock().unwrap().clone(),
    }
    .ok_or("open a page first: [\"open\", \"https://…\"]")?;
    Ok((site, opened))
}

/// Which site a command acts on, once it is known to be one an agent may give.
pub fn site(args: &[String], site: Option<&str>) -> Result<String, String> {
    site_for(args, site).map(|(s, _)| s)
}

/// Runs one command in the node's browser for `who`, and returns what the browser printed (a snapshot, a value,
/// a confirmation). The first page of a site opens headless in the site's profile: no window appears unless
/// the door needs a person.
pub fn act(args: &[String], site: Option<&str>, who: &str) -> Result<String, String> {
    let (site, opened) = site_for(args, site)?;
    // The owner has the page: it is theirs until they give it back.
    if let Some(why) = crate::hands::busy(&site) {
        return Err(why);
    }
    let settings = store::load_settings();
    if settings.paused {
        return Err("the node is paused by its owner".into());
    }
    if settings.excluded.iter().any(|e| at_or_under(&site, e)) {
        return Err(format!("{site} is excluded from mapping in Settings"));
    }
    no_script_near_a_login(&site, args)?;
    if let Some(u) = &opened {
        runs_in(&sockets(), &site, &store::home().join("profiles").join(u.host_str().unwrap_or_default()));
    }
    let out = cli(&site)?.args(args).output().map_err(|e| format!("the node's browser didn't start: {e}"))?;
    if args.first().is_some_and(|v| v == "close") {
        closed(&sockets(), &site);
        OPENED.lock().unwrap().retain(|s| s != &site);
    } else if out.status.success() {
        let mut opened = OPENED.lock().unwrap();
        if !opened.contains(&site) {
            opened.push(site.clone());
        }
    }
    *LAST.lock().unwrap() = Some(site.clone());
    let text = unsaid(&site, String::from_utf8_lossy(&out.stdout).trim_end().to_string());
    let err = unsaid(&site, String::from_utf8_lossy(&out.stderr).trim_end().to_string());
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: site.clone(),
        what: described(args),
        kind: "browse".into(),
        result: if out.status.success() { "done" } else { "failed" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: (!out.status.success()).then(|| err.chars().take(200).collect()),
    });
    if !out.status.success() {
        return Err(if err.is_empty() { text } else { err });
    }
    if let (Some("fill" | "type"), Some(value)) = (args.first().map(String::as_str), args.get(2).filter(|v| v.trim().len() >= 2)) {
        let mut typed = TYPED.lock().unwrap();
        typed.push((site.clone(), value.clone()));
        let n = typed.len();
        if n > TYPED_KEPT {
            typed.drain(..n - TYPED_KEPT);
        }
    }
    if matches!(args.first().map(String::as_str), Some("snapshot" | "get" | "eval")) && !text.is_empty() {
        let mut reads = READS.lock().unwrap();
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

/// The vault login a command fills, if it is `fill <target> vault:…`.
pub fn vault_fill(args: &[String]) -> Option<crate::vault::Ref> {
    (args.len() == 3 && args[0] == "fill").then(|| crate::vault::Ref::parse(&args[2])).flatten()
}

/// Fills a login from the vault into `target`, for `who`. The node types the password itself, and only into a field
/// whose page and own frame are on the login's site: a page elsewhere (a lookalike, a redirect) or another site's
/// frame inside the right page gets nothing. The password goes to
/// the browser over its own socket, never on a command line, and the walk record says the login's name instead.
pub fn fill_from_vault(args: &[String], site: Option<&str>, who: &str, keys: &dyn unbrowse_core::KeyStore) -> Result<String, String> {
    let settings = store::load_settings();
    if settings.paused {
        return Err("the node is paused by its owner".into());
    }
    let r = vault_fill(args).ok_or("fill <target> vault:<site>:<account>")?;
    let (site, _) = site_for(args, site)?;
    if let Some(why) = crate::hands::busy(&site) {
        return Err(why);
    }
    let target = &args[1];
    let page = cli(&site)?.args(["get", "url"]).output().map_err(|e| format!("the node's browser didn't answer: {e}"))?;
    let page = String::from_utf8_lossy(&page.stdout).trim().to_string();
    if url::Url::parse(&page).ok().and_then(|u| u.host_str().map(String::from)).is_none() {
        return Err("open the login page first".into());
    }
    if !r.fits_page(&page) {
        return Err(format!("{} is the login for {}, and this page is {page}: the node fills a login only into its own origin (site, scheme and port)", r.name(), r.site));
    }
    let password = crate::vault::secret_for(crate::DEV, keys, &r)?;
    // The page's address is on the login's site, and the browser checks the field's own frame too: a frame from
    // another site inside a page of the right one gets nothing.
    let on = unbrowse_learn::identity::site_of(&r.site);
    let sent = send(&site, serde_json::json!({ "id": format!("vault-{}", store::now()), "action": "fill", "selector": target, "value": password, "as": r.name(), "site": on }));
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
    crate::vault::keep_new(crate::DEV, &r, who)?;
    {
        let mut filled = FILLED.lock().unwrap();
        filled.retain(|(s, p, ..)| !(s == &site && p == &password));
        filled.push((site.clone(), password, r.name(), page.clone()));
        let n = filled.len();
        if n > FILLED_KEPT {
            filled.drain(..n - FILLED_KEPT);
        }
    }
    *LAST.lock().unwrap() = Some(site.clone());
    // What a request carries of this typing is the login's name, as the walk record writes it.
    let mut typed = TYPED.lock().unwrap();
    typed.push((site, r.name()));
    let n = typed.len();
    if n > TYPED_KEPT {
        typed.drain(..n - TYPED_KEPT);
    }
    Ok(format!("Filled {target} with {}", r.name()))
}

/// Has `site`'s browser name `value` in its walk record, in what it already wrote and from now on: for a value the
/// learner found the site only checks. A browser that isn't running has nothing open to rewrite; its record is
/// read again only by the learner, which keeps no secret's value.
pub fn forget(site: &str, value: &str) {
    if door(site).exists() {
        let _ = send(site, serde_json::json!({ "id": format!("forget-{}", store::now()), "action": "capture_forget", "value": value }));
    }
}

/// One request to a site's browser over its socket, as the CLI sends it: for what must never be on a command line.
fn send(site: &str, cmd: serde_json::Value) -> Result<serde_json::Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let not_running = || "open the login page first: the site's browser isn't running".to_string();
    #[cfg(unix)]
    let mut stream = std::os::unix::net::UnixStream::connect(door(site)).map_err(|_| not_running())?;
    #[cfg(windows)]
    let mut stream = {
        let port: u16 = std::fs::read_to_string(door(site)).ok().and_then(|p| p.trim().parse().ok()).ok_or_else(not_running)?;
        std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|_| not_running())?
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(60)));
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
/// running, its profile left out included, relaunches it, and the page it had open is gone.
fn launch(sockets: &Path, site: &str) -> Vec<String> {
    match std::fs::read_to_string(profile_file(sockets, site)) {
        Ok(profile) if !profile.trim().is_empty() => {
            vec!["--profile".into(), profile.trim().into(), "--args".into(), "--disable-blink-features=AutomationControlled".into()]
        }
        _ => Vec::new(),
    }
}

/// The browser CLI for a site's session. Every command the node gives goes through this, with capture on: the
/// first command starts the session's browser (the one `browsers` picks), and a browser started without capture
/// would record nothing for the node to learn.
fn cli(site: &str) -> Result<Command, String> {
    let (dir, sockets) = (capture_dir(), sockets());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::create_dir_all(&sockets);
    let chromium = crate::browsers::current().ok_or_else(crate::browsers::missing)?;
    let mut cmd = Command::new(binary()?);
    cmd.env("UNBROWSE_CAPTURE_DIR", &dir).env("AGENT_BROWSER_SOCKET_DIR", &sockets).env("AGENT_BROWSER_EXECUTABLE_PATH", chromium);
    cmd.args(["--session", &session_of(site)]).args(launch(&sockets, site));
    Ok(cmd)
}

/// The cookies the node's browser holds now, each with the domain it was set for: the session a route learned from
/// this browsing runs with. Asking never starts a browser that isn't running.
pub fn cookies(site: &str) -> Vec<(String, String, String)> {
    if !sockets().join(format!("{}.sock", session_of(site))).exists() {
        return Vec::new();
    }
    let Ok(mut cmd) = cli(site) else { return Vec::new() };
    let Ok(out) = cmd.args(["--json", "cookies", "get"]).output() else { return Vec::new() };
    unbrowse_learn::mint::cookies_of(&String::from_utf8_lossy(&out.stdout))
}

/// The DevTools address of the node's browser for a site, when one is running: a walk or a heal on that site
/// works in it, since the site's profile can only be open in one browser at a time.
pub fn cdp_of(site: &str) -> Option<String> {
    let site = site_of(site);
    if !sockets().join(format!("{}.sock", session_of(&site))).exists() {
        return None;
    }
    let out = cli(&site).ok()?.args(["get", "cdp-url"]).output().ok()?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && url.starts_with("ws")).then_some(url)
}

/// The sites with a browser open that agents opened, oldest first.
pub fn open_sites() -> Vec<String> {
    OPENED.lock().unwrap().iter().filter(|s| door(s).exists()).cloned().collect()
}

/// The address of the page open in `site`'s browser. Asking never starts a browser that isn't running.
pub fn page_url(site: &str) -> Option<String> {
    if !door(site).exists() {
        return None;
    }
    let out = cli(site).ok()?.args(["get", "url"]).output().ok()?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && url.starts_with("http")).then_some(url)
}

/// The last site browsed, if any.
pub fn last_site() -> Option<String> {
    LAST.lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_request_carrying_what_was_typed_is_one_that_landed() {
        let line = |u: &str, body: &str| format!(r#"{{"type":"exchange","entry":{{"request":{{"url":"{u}","postData":{{"text":{body}}}}}}}}}"#);
        let typed = vec!["rust async".to_string()];
        assert!(super::carries_typed(&line("https://api.search.example/q?query=rust%20async", "\"\""), &typed));
        assert!(super::carries_typed(&line("https://api.search.example/q?query=rust+async", "\"\""), &typed));
        assert!(super::carries_typed(&line("https://api.search.example/q", r#""{\"params\":\"rust async\"}""#), &typed));
        assert!(!super::carries_typed(&line("https://ads.tracker.example/pixel", "\"\""), &typed));
        assert!(!super::carries_typed(&line("https://api.search.example/q?query=rust%20async", "\"\""), &[]));
    }

    #[test]
    fn only_the_sites_own_calls_keep_a_click_waiting() {
        let line = |u: &str| format!(r#"{{"type":"exchange","entry":{{"request":{{"url":"{u}"}}}}}}"#);
        assert!(super::own_exchange(&line("https://www.shop.example/api/send"), "shop.example"));
        assert!(super::own_exchange(&line("https://shop.example/"), "shop.example"));
        assert!(!super::own_exchange(&line("https://ads.tracker.example/pixel"), "shop.example"));
        assert!(!super::own_exchange(&line("https://notshop.example/"), "shop.example"));
        assert!(!super::own_exchange(r#"{"type":"action","kind":"click"}"#, "shop.example"));
    }

    use super::*;

    #[test]
    fn every_command_after_a_page_opens_launches_the_browser_the_same() {
        let sockets = std::env::temp_dir().join(format!("unbrowse-launch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sockets);
        // Before a page opens, a command names no launch of its own.
        assert!(launch(&sockets, "shop.example").is_empty());
        runs_in(&sockets, "shop.example", Path::new("/p/www.shop.example"));
        let first = launch(&sockets, "shop.example");
        assert_eq!(first[..2], ["--profile".to_string(), "/p/www.shop.example".to_string()]);
        // A page of another host of the site opens in the browser that is open, and the next command says the same.
        runs_in(&sockets, "shop.example", Path::new("/p/help.shop.example"));
        assert_eq!(launch(&sockets, "shop.example"), first);
        // Another site's browser is its own.
        assert!(launch(&sockets, "news.example").is_empty());
        closed(&sockets, "shop.example");
        assert!(launch(&sockets, "shop.example").is_empty());
        let _ = std::fs::remove_dir_all(&sockets);
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// What the browser says back never shows a password the node filled from the vault: a field's value or a
    /// script's answer says the login's name.
    /// A page the node typed a one-time code into runs no script while the agent is on it: the code's field is an
    /// ordinary one, so no field count can say the code has gone.
    #[test]
    fn no_script_runs_where_a_code_was_typed() {
        let page = "https://d.example/two-step";
        FILLED.lock().unwrap().push(("d.example".into(), "492039".into(), "vault:code:d.example:me".into(), page.into()));
        assert!(holds_a_secret("d.example", page, || Some("0".into())), "no password field, and still the code");
        assert!(!holds_a_secret("d.example", "https://d.example/home", || Some("0".into())), "another address: the code went with the page");
        assert!(no_script_near_a_login("d.example", &args(&["click", "@e1"])).is_ok(), "only scripts");
        assert_eq!(unsaid("d.example", "code: 492039".into()), "code: vault:code:d.example:me");
        // A password's page lets scripts back once its password field has gone.
        FILLED.lock().unwrap().push(("e.example".into(), "Zq9-pass".into(), "vault:e.example:me".into(), "https://e.example/login".into()));
        assert!(holds_a_secret("e.example", "https://e.example/login", || Some("1".into())));
        assert!(!holds_a_secret("e.example", "https://e.example/login", || Some("0".into())));
    }

    /// What the owner typed by hand into a secret field (`hands`) never comes back to an agent, and no agent script
    /// runs on that page while the agent is on it: like a code, it may sit in a field no count can tell apart.
    #[test]
    fn what_the_owner_typed_by_hand_never_comes_back() {
        let page = "https://h.example/login";
        owner_typed("h.example", "Owner-Pass-77", page);
        assert_eq!(unsaid("h.example", "value: Owner-Pass-77".into()), format!("value: {}", crate::hands::BY_OWNER));
        assert!(holds_a_secret("h.example", page, || Some("0".into())), "on its page, even once the field has gone");
        assert!(!holds_a_secret("h.example", "https://h.example/feed", || Some("0".into())), "signed in and moved on: scripts run again");
        // A password the node filled from the vault, still in its field when the owner clicks on, keeps its name.
        FILLED.lock().unwrap().push(("h.example".into(), "Vault-Pass-12".into(), "vault:h.example:me".into(), page.into()));
        owner_typed("h.example", "Vault-Pass-12", page);
        assert_eq!(unsaid("h.example", "Vault-Pass-12".into()), "vault:h.example:me");
        owner_typed("h.example", "", page);
        assert_eq!(FILLED.lock().unwrap().iter().filter(|(s, ..)| s == "h.example").count(), 2, "nothing typed, nothing kept");
    }

    /// While the owner holds a site's page, or an agent's ask waits on them, agents' commands on that site wait.
    #[test]
    fn an_agent_waits_while_the_owner_has_the_page() {
        let held = tokio::runtime::Runtime::new().unwrap();
        let waiting = held.spawn(crate::hands::ask("busy.example", "sign in", "agent", std::time::Duration::from_secs(30), |_| {}));
        while !crate::hands::asks().iter().any(|a| a.site == "busy.example") {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let refused = act(&args(&["snapshot", "-i"]), Some("busy.example"), "agent").unwrap_err();
        assert!(refused.contains("waiting on the owner"), "{refused}");
        crate::hands::answer("busy.example", crate::hands::Answer::Done);
        assert_eq!(held.block_on(waiting).unwrap(), crate::hands::Answer::Done);
    }

    #[test]
    fn a_filled_password_never_comes_back() {
        FILLED.lock().unwrap().push(("b.example".into(), "Zq9-long-pass".into(), "vault:b.example:me".into(), "https://b.example/login".into()));
        assert_eq!(unsaid("b.example", "value: Zq9-long-pass".into()), "value: vault:b.example:me");
        assert_eq!(unsaid("c.example", "Zq9-long-pass".into()), "Zq9-long-pass", "only the site it was filled on");
    }

    /// A vault login goes into one field by fill, never as text anywhere else, where the page would get its name.
    #[test]
    fn a_vault_login_goes_in_only_by_fill() {
        let refused = |a: &[&str]| site_for(&args(a), Some("a.example")).is_err();
        assert!(!refused(&["fill", "@e3", "vault:a.example:me"]));
        assert!(vault_fill(&args(&["fill", "@e3", "vault:a.example:me"])).is_some());
        assert!(refused(&["type", "@e3", "vault:a.example:me"]));
        assert!(refused(&["find", "label", "Password", "fill", "vault:a.example:me"]));
        assert!(refused(&["fill", "@e3", "vault:a.example:me", "extra"]));
        assert!(vault_fill(&args(&["fill", "@e3", "hunter22"])).is_none());
    }

    /// An agent drives pages; the browser, its profile and its session are the node's.
    #[test]
    fn an_agent_drives_the_page_never_the_browser() {
        let (site, opened) = site_for(&args(&["open", "https://www.shop.co.uk/item/1"]), None).unwrap();
        assert_eq!(site, "shop.co.uk");
        assert!(opened.is_some());
        assert_eq!(site_for(&args(&["snapshot", "-i"]), Some("www.shop.co.uk")).unwrap().0, "shop.co.uk");
        assert!(site_for(&args(&["open", "https://a.example", "--profile", "/tmp/x"]), None).is_err());
        assert!(site_for(&args(&["click", "@e1", "--cdp", "9222"]), Some("a.example")).is_err());
        assert!(site_for(&args(&["auth", "login", "x"]), Some("a.example")).is_err());
        assert!(site_for(&args(&["open", "file:///etc/passwd"]), None).is_err());
        assert!(site_for(&args(&["scroll", "down", "-500"]), Some("a.example")).is_ok(), "a negative number is no flag");
        // Flags that narrow what a command finds act on the page, not the browser.
        assert!(site_for(&args(&["find", "role", "button", "click", "--name", "Submit", "--exact"]), Some("a.example")).is_ok());
        // `--state` reads like wait's, but the browser takes it as a saved session to load: it picks the session.
        assert!(site_for(&args(&["wait", "#spinner", "--state", "/tmp/other-session.json"]), Some("a.example")).is_err());
    }

    /// What was typed never reaches the activity log.
    #[test]
    fn the_log_never_holds_what_was_typed() {
        assert_eq!(described(&args(&["fill", "@e4", "hunter2"])), "Typed into @e4");
        assert_eq!(described(&args(&["eval", "document.cookie"])), "Ran a script on the page");
        assert_eq!(described(&args(&["open", "https://a.example/s?q=secret"])), "Opened https://a.example/s");
    }
}
