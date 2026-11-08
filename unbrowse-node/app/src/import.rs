//! Importing a site's session: its cookies, kept as the node's session for that host (`jars/<host>.json`, which calls
//! send) and put in the node's browser profile for the site (`profiles/<host>`, which browsing opens), so the first
//! call and the first page are both already signed in, instead of walking the login page. One site at a time, on the
//! owner's word, from one of two sources:
//!
//! - **The owner's browser on this machine** ([`session`]). The node copies that browser's cookie store into a
//!   throwaway profile, opens it headless, and asks the browser (over DevTools) for the cookies it holds. The browser
//!   decrypts them, as it does for the owner; the node never reads the cookie store itself.
//! - **A cookie file the owner exported** ([`session_from`]), for a node with no browser signed in (a server, say): a
//!   cookie extension's JSON export, a Netscape `cookies.txt`, a Playwright or Puppeteer storage state, DevTools'
//!   cookies, or a bare `Cookie:` header.
//!
//! Either way only the cookies the browser would send to the named host are kept: a cookie for another site in the
//! same store or file is dropped before anything is written. This is not a sweep of every cookie from every browser.
//! No cookie value is printed, logged or returned: callers get counts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_browser_core::cdp::client::CdpClient;
use serde::Serialize;
use serde_json::{json, Value};
use unbrowse_learn::identity::site_of;

use crate::store::{self, Activity};
use crate::{browse, browsers};

/// The files a Chromium profile keeps its cookies and their key in, under the user-data-dir. Copying these alone (not
/// the whole profile, which holds history, the cache and everything else) is enough for the browser to read the
/// cookies from the copy.
const COOKIE_FILES: &[&str] = &["Local State", "Default/Cookies", "Default/Network/Cookies"];

/// One cookie, with what a browser needs to send it only where it was set for.
#[derive(Clone, Debug, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// The domain it was set for, without a leading dot.
    pub domain: String,
    /// Sent to `domain` alone, not to names under it.
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// When it expires, in seconds since the epoch; `None` for a session cookie.
    pub expires: Option<f64>,
    /// `Strict`, `Lax` or `None`, when the source said.
    pub same_site: Option<String>,
}

impl Cookie {
    /// Whether a browser sends this cookie to `host`: the host is its domain, or (unless it is host-only) a name
    /// under it. The same rule the browser and the learner hold (`agent_browser_core::session::sent_to`).
    fn sent_to(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        if self.host_only {
            return !self.domain.is_empty() && host == self.domain;
        }
        sent_to(&self.domain, &host)
    }

    /// The cookie as DevTools sets it (`Network.CookieParam`). A host-only cookie is set through a URL on its host,
    /// so the browser keeps it host-only; a domain cookie names its domain.
    fn to_cdp(&self) -> Value {
        let mut c = json!({ "name": self.name, "value": self.value, "path": self.path, "secure": self.secure, "httpOnly": self.http_only });
        if self.host_only {
            c["url"] = json!(format!("https://{}{}", self.domain, self.path));
        } else {
            c["domain"] = json!(format!(".{}", self.domain));
        }
        if let Some(e) = self.expires {
            c["expires"] = json!(e);
        }
        // A browser refuses SameSite=None on a cookie that isn't Secure; left out, it takes its default.
        if let Some(s) = self.same_site.as_deref().filter(|s| *s != "None" || self.secure) {
            c["sameSite"] = json!(s);
        }
        c
    }
}

/// What an import kept: counts, never a value.
#[derive(Debug, Serialize)]
pub struct Kept {
    /// The host the session is for.
    pub host: String,
    /// The cookies kept as the host's session.
    pub cookies: usize,
    /// The node's browser profiles for the site that took them.
    pub profiles: usize,
    /// Why the browser's profile didn't take them, when it didn't: calls still have the session.
    pub profile_error: Option<String>,
}

/// Imports the owner's browser session for `host`: the cookies that browser would send to it.
pub fn session(host: &str) -> Result<Kept, String> {
    let host = host_arg(host)?;
    let exe = browsers::current().ok_or_else(browsers::missing)?;
    let name = browsers::name_of(&exe).unwrap_or_else(|| "your browser".into());
    let profile = browsers::profile_dir(&exe).ok_or_else(|| format!("the node doesn't know where {name} keeps its cookies on this machine"))?;

    let import = store::home().join("import");
    leave_no_copies(&import, std::process::id());
    let work = import.join(format!("{}-{}", session_name(&host), std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let copied = copy_cookie_store(&profile, &work.join("profile"))?;
    if !copied {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("{name} has no cookies here yet: open {host} in it and sign in, then try again"));
    }

    let held = read_cookies(&exe, &work);
    let _ = std::fs::remove_dir_all(&work);
    let mine = for_host(&host, held?, store::now() as f64);
    if mine.is_empty() {
        return Err(format!(
            "no cookies for {host} in {name}. Sign in to {host} there first; if you already are, {name} may lock its cookies to itself (app-bound encryption): export them to a file and import that (`unbrowse-node session import {host} --from cookies.json`), or sign in through Unbrowse once instead"
        ));
    }
    keep(&host, mine, &name)
}

/// Takes away the copies of a cookie store an import that was killed left behind: each is named for the process that made
/// it, and holds the owner's whole cookie database. Only this process's own may still be in use, as far as one node goes.
fn leave_no_copies(import: &Path, pid: u32) {
    let Ok(dirs) = std::fs::read_dir(import) else { return };
    for dir in dirs.flatten() {
        if !dir.file_name().to_string_lossy().ends_with(&format!("-{pid}")) {
            let _ = std::fs::remove_dir_all(dir.path());
        }
    }
}

/// Imports `host`'s session from a cookie file the owner exported: only the cookies a browser would send to `host`
/// are read out of it.
pub fn session_from(host: &str, text: &str) -> Result<Kept, String> {
    let host = host_arg(host)?;
    let mine = for_host(&host, read_cookie_file(text, &host)?, store::now() as f64);
    if mine.is_empty() {
        return Err(format!("the file holds no live cookie for {host}: export the cookies while signed in there, and name the host the site's pages are on"));
    }
    keep(&host, mine, "a cookie file")
}

/// Keeps `host`'s cookies as its session for calls, and puts them in the node's browser profile for the site.
fn keep(host: &str, mine: Vec<Cookie>, from: &str) -> Result<Kept, String> {
    let jar = jar_of(&mine);
    store::write_json(&store::jar_path(host), &unbrowse_files::JAR, &jar)?;
    // The export says how far each cookie went (its domain, and whether it was the host's own): the reach of the
    // cookies the jar kept is rewritten beside the jar, whole, as the jar is, so calls send them where the browser
    // this came from would — down the site for a domain cookie, its host alone for a host-only one, which then has
    // no reach to keep. An import that brings no reach says so rather than leaving the last one standing.
    let scope: BTreeMap<&String, String> = mine
        .iter()
        .filter(|c| !c.host_only && !c.domain.is_empty() && jar.get(&c.name).is_some_and(|v| *v == c.value))
        .map(|c| (&c.name, format!(".{}", c.domain.trim_start_matches('.').to_ascii_lowercase())))
        .collect();
    store::write_json(&store::jar_scope_path(host), &unbrowse_files::JAR, &scope)?;
    let (profiles, profile_error) = match into_profiles(host, &mine) {
        Ok(n) => (n, None),
        Err(e) => (0, Some(e)),
    };
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: host.to_string(),
        what: "Imported a site's session".into(),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("{} cookies from {from}", jar.len())),
    });
    Ok(Kept { host: host.to_string(), cookies: jar.len(), profiles, profile_error })
}

/// The host an owner named, as a session is named for one: `https://www.shop.example/login` is `www.shop.example`.
fn host_arg(given: &str) -> Result<String, String> {
    let given = given.trim();
    let host = match url::Url::parse(given) {
        Ok(u) if u.host_str().is_some() => u.host_str().unwrap_or_default().to_string(),
        _ => given.to_string(),
    }
    .to_ascii_lowercase();
    if !is_host(&host) {
        return Err(format!("not a host: {given} (name the host the site's pages are on, like github.com)"));
    }
    Ok(host)
}

/// Copies a Chromium profile's cookie files into `into` as a user-data-dir of its own. Returns whether a cookie store
/// was there to copy.
fn copy_cookie_store(profile: &Path, into: &Path) -> Result<bool, String> {
    let mut any = false;
    for rel in COOKIE_FILES {
        let from = profile.join(rel);
        if !from.is_file() {
            continue;
        }
        let to = into.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
        if rel.ends_with("Cookies") {
            any = true;
        }
    }
    Ok(any)
}

/// Opens the copied profile headless and reads the cookies the browser holds. The browser decrypts them; the node
/// runs it on `work`'s copy so this never touches the browser the owner is using or the node's own sessions. It asks the
/// browser itself (`Storage.getCookies`): the browser CLI's `cookies get` asks the page, which holds only what the page
/// it shows can send, and nothing is open here.
fn read_cookies(exe: &str, work: &Path) -> Result<Vec<Cookie>, String> {
    let options = agent_browser_core::cdp::chrome::LaunchOptions {
        headless: true,
        executable_path: Some(exe.to_string()),
        profile: Some(work.join("profile").display().to_string()),
        ..Default::default()
    };
    let mut chrome = agent_browser_core::cdp::chrome::launch_chrome(&options).map_err(|e| format!("the node's browser didn't open: {e}"))?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let read = rt.block_on(async {
        let cdp = CdpClient::connect(&chrome.ws_url).await.map_err(|e| format!("couldn't reach the node's browser: {e}"))?;
        let held = cdp.send_command("Storage.getCookies", None, None).await.map_err(|e| format!("the node's browser couldn't read the cookies: {e}"));
        let _ = cdp.send_command("Browser.close", None, None).await;
        held
    });
    chrome.wait_or_kill(Duration::from_secs(10));
    Ok(cookies_in(&read?, ""))
}

// ---- reading cookie files ----

/// The cookies in a file the owner exported. The format is read from the text: JSON (a list of cookies, or an object
/// holding one under `cookies`), a Netscape `cookies.txt`, or a `Cookie:` header. A header's cookies have no domain of
/// their own, so they are `host`'s alone.
pub fn read_cookie_file(text: &str, host: &str) -> Result<Vec<Cookie>, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err("the cookie file is empty".into());
    }
    if text.starts_with('{') || text.starts_with('[') {
        let v: Value = serde_json::from_str(text).map_err(|_| "this cookie file's JSON doesn't read".to_string())?;
        return Ok(cookies_in(&v, host));
    }
    if text.lines().any(|l| l.split('\t').count() >= 6) || text.starts_with("# Netscape HTTP Cookie File") || text.starts_with("# HTTP Cookie File") {
        return Ok(netscape(text));
    }
    let header = text.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("cookie")).map(|(_, v)| v).unwrap_or(text);
    if header.contains('\n') || !header.contains('=') {
        return Err("this isn't a cookie file: give a cookie extension's JSON export, a cookies.txt, a Playwright storage state or a Cookie header".into());
    }
    Ok(header
        .split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| Cookie {
            name: k.trim().to_string(),
            value: v.trim().to_string(),
            domain: host.to_ascii_lowercase(),
            host_only: true,
            path: "/".into(),
            secure: true,
            http_only: false,
            expires: None,
            same_site: None,
        })
        .collect())
}

/// The cookies in a JSON value: a list, or an object holding one under `cookies` (or `data.cookies`, the node
/// browser's own answer). Each is read whoever wrote it: DevTools and Playwright say `expires` (-1 for a session
/// cookie) and mark a domain cookie with a leading dot; cookie extensions say `expirationDate`, `hostOnly` and
/// `no_restriction`. A cookie with no domain is `host`'s.
fn cookies_in(v: &Value, host: &str) -> Vec<Cookie> {
    let list = v.as_array().or_else(|| v.get("cookies").and_then(Value::as_array)).or_else(|| v.pointer("/data/cookies").and_then(Value::as_array));
    list.into_iter().flatten().filter_map(|c| cookie_of(c, host)).collect()
}

fn cookie_of(c: &Value, host: &str) -> Option<Cookie> {
    let name = c.get("name")?.as_str()?.trim().to_string();
    let value = c.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
    let raw = c.get("domain").and_then(Value::as_str).unwrap_or(host).trim().to_ascii_lowercase();
    let domain = raw.trim_start_matches('.').to_string();
    let host_only = c.get("hostOnly").and_then(Value::as_bool).unwrap_or(!raw.starts_with('.'));
    let flag = |k: &[&str]| k.iter().find_map(|k| c.get(*k).and_then(Value::as_bool)).unwrap_or(false);
    let session = flag(&["session"]);
    let expires = ["expires", "expirationDate", "expiry"].iter().find_map(|k| c.get(*k).and_then(Value::as_f64)).filter(|e| *e > 0.0 && !session);
    let same_site = c.get("sameSite").and_then(Value::as_str).and_then(|s| match s.to_ascii_lowercase().as_str() {
        "strict" => Some("Strict"),
        "lax" => Some("Lax"),
        "none" | "no_restriction" => Some("None"),
        _ => None,
    });
    Some(Cookie {
        name,
        value,
        domain,
        host_only,
        path: c.get("path").and_then(Value::as_str).filter(|p| p.starts_with('/')).unwrap_or("/").to_string(),
        secure: flag(&["secure"]),
        http_only: flag(&["httpOnly", "httponly", "http_only"]),
        expires,
        same_site: same_site.map(String::from),
    })
}

/// The cookies in a Netscape `cookies.txt` (curl, wget, yt-dlp and cookie extensions write it): one per line, seven
/// tab-separated fields (domain, whether names under it get it too, path, secure, expiry, name, value). A line that
/// starts `#HttpOnly_` is an HttpOnly cookie; other `#` lines are comments.
fn netscape(text: &str) -> Vec<Cookie> {
    text.lines()
        .filter_map(|line| {
            let (line, http_only) = match line.strip_prefix("#HttpOnly_") {
                Some(rest) => (rest, true),
                None if line.starts_with('#') => return None,
                None => (line, false),
            };
            let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            if f.len() < 6 {
                return None;
            }
            let yes = |s: &str| s.trim().eq_ignore_ascii_case("true");
            let expires = f[4].trim().parse::<f64>().ok().filter(|e| *e > 0.0);
            Some(Cookie {
                name: f[5].trim().to_string(),
                value: f.get(6).copied().unwrap_or_default().to_string(),
                domain: f[0].trim().trim_start_matches('.').to_ascii_lowercase(),
                host_only: !yes(f[1]),
                path: Some(f[2].trim()).filter(|p| p.starts_with('/')).unwrap_or("/").to_string(),
                secure: yes(f[3]),
                http_only,
                expires,
                same_site: None,
            })
        })
        .collect()
}

// ---- keeping them ----

/// The cookies in `all` a browser would send to `host` now: named, unexpired, and set for the host or a domain above
/// it. Another site's cookie is left out here, before anything is kept. The most specific come first (the host's own
/// over a parent domain's, a longer path over a shorter), as a browser orders them.
fn for_host(host: &str, all: Vec<Cookie>, now: f64) -> Vec<Cookie> {
    let mut mine: Vec<Cookie> = all.into_iter().filter(|c| !c.name.is_empty() && c.sent_to(host) && c.expires.is_none_or(|e| e > now)).collect();
    mine.sort_by_key(|c| std::cmp::Reverse((c.domain.len(), c.host_only, c.path.len())));
    mine
}

/// The session a call sends: a name→value jar, the most specific cookie of each name.
fn jar_of(mine: &[Cookie]) -> BTreeMap<String, String> {
    let mut jar = BTreeMap::new();
    for c in mine {
        jar.entry(c.name.clone()).or_insert_with(|| c.value.clone());
    }
    jar
}

/// Whether a cookie set for `domain` is sent to `host`: the host is that domain, or a name under it.
fn sent_to(domain: &str, host: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

/// The node's browser profiles a session for `host` goes into: the host's own (`profiles/<host>`, made if it isn't
/// there yet, the one browsing the host opens), and any other the node already keeps for a host on the same site.
fn profiles_for(root: &Path, host: &str) -> Vec<PathBuf> {
    let site = site_of(host);
    let mut out = vec![root.join(host)];
    if let Ok(dir) = std::fs::read_dir(root) {
        let mut others: Vec<PathBuf> = dir
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|h| h != host && is_host(h) && site_of(h) == site)
            .map(|h| root.join(h))
            .filter(|p| p.is_dir())
            .collect();
        others.sort();
        out.extend(others);
    }
    out
}

/// How long a session cookie (one with no expiry) is kept in the node's browser profile. A browser drops session
/// cookies when it closes, and the node's browser closes between uses, so one kept as a session cookie would be gone
/// by the next browse; the jar keeps it until the site replaces it, and the profile keeps it this long.
const SESSION_KEPT: f64 = 30.0 * 24.0 * 3600.0;

/// Puts the cookies in the node's browser profiles for `host`'s site. A profile the site's browser has open takes
/// them through that browser (a profile is open in one browser at a time); any other is opened headless, given them,
/// and closed, so the browser writes them into the profile. Says how many profiles took them.
fn into_profiles(host: &str, mine: &[Cookie]) -> Result<usize, String> {
    let until = store::now() as f64 + SESSION_KEPT;
    let cookies: Vec<Value> = mine.iter().map(|c| Cookie { expires: c.expires.or(Some(until)), ..c.clone() }.to_cdp()).collect();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let site = site_of(host);
    let open = browse::profile_in_use(&site);
    let ws = open.as_ref().and_then(|_| browse::cdp_of(&site));
    let exe = browsers::current().ok_or_else(browsers::missing)?;
    each_profile(open.as_deref(), ws.is_some(), profiles_for(&store::profiles_dir(), host), |profile| match profile {
        None => rt.block_on(set_cookies(ws.as_deref().unwrap_or_default(), &cookies)),
        Some(p) => into_closed_profile(&rt, &exe, p, &cookies),
    })
}

/// Puts the session into each profile (`put`: `None` for the one a running browser has open, through that browser): one
/// that won't take it doesn't cost the others. A profile open in a browser the node can't reach is said, not skipped:
/// the session isn't in it. How many took it, or what went wrong with all of them when none did.
fn each_profile(open: Option<&Path>, reachable: bool, profiles: Vec<PathBuf>, mut put: impl FnMut(Option<&Path>) -> Result<(), String>) -> Result<usize, String> {
    let (mut done, mut failed) = (0, Vec::new());
    let mut tally = |r: Result<(), String>| match r {
        Ok(()) => done += 1,
        Err(e) => failed.push(e),
    };
    match (open, reachable) {
        (Some(_), true) => tally(put(None)),
        (Some(p), false) => tally(Err(format!("{} is open in a browser the node can't reach", p.display()))),
        (None, _) => {}
    }
    for profile in profiles.iter().filter(|p| open != Some(p.as_path())) {
        tally(put(Some(profile)));
    }
    if done == 0 && !failed.is_empty() {
        return Err(failed.join("; "));
    }
    for e in &failed {
        eprintln!("import: a profile didn't take the session: {e}");
    }
    Ok(done)
}

/// Opens `profile` headless in the browser at `exe`, as the node's browser opens it, sets the cookies, and closes the
/// browser cleanly so it writes them to disk.
fn into_closed_profile(rt: &tokio::runtime::Runtime, exe: &str, profile: &Path, cookies: &[Value]) -> Result<(), String> {
    std::fs::create_dir_all(profile).map_err(|e| format!("{}: {e}", profile.display()))?;
    let options = agent_browser_core::cdp::chrome::LaunchOptions {
        headless: true,
        executable_path: Some(exe.to_string()),
        profile: Some(profile.display().to_string()),
        ..Default::default()
    };
    let mut chrome = agent_browser_core::cdp::chrome::launch_chrome(&options)
        .map_err(|e| format!("the node's browser didn't open the site's profile (is the site's browser open elsewhere?): {e}"))?;
    let set = rt.block_on(async {
        set_cookies(&chrome.ws_url, cookies).await?;
        let cdp = CdpClient::connect(&chrome.ws_url).await.map_err(|e| e.to_string())?;
        let _ = cdp.send_command("Browser.close", None, None).await;
        Ok::<(), String>(())
    });
    chrome.wait_or_kill(Duration::from_secs(10));
    set
}

/// Sets `cookies` in the browser at `ws`, all at once; when the browser refuses the batch, one by one, so one cookie
/// it won't take doesn't cost the rest.
async fn set_cookies(ws: &str, cookies: &[Value]) -> Result<(), String> {
    let cdp = CdpClient::connect(ws).await.map_err(|e| format!("couldn't reach the node's browser: {e}"))?;
    if cdp.send_command("Storage.setCookies", Some(json!({ "cookies": cookies })), None).await.is_err() {
        let mut took = 0;
        for c in cookies {
            if cdp.send_command("Storage.setCookies", Some(json!({ "cookies": [c] })), None).await.is_ok() {
                took += 1;
            }
        }
        if took == 0 {
            cdp.close().await;
            return Err("the node's browser took none of the cookies".into());
        }
    }
    cdp.close().await;
    Ok(())
}

/// A host, as a session jar is named for one: letters, digits, dots and dashes, no path parts. The same rule the
/// rest of the node holds sessions by.
fn is_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('.')
        && !host.starts_with('-')
        && host.contains('.')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// A short, path-safe name for the work directory.
fn session_name(host: &str) -> String {
    host.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

#[cfg(test)]
mod tests;
