//! Importing a site's session from the owner's browser. The owner asks for one site at a time; the node copies that
//! browser's cookie store into a throwaway profile, opens it headless, and asks the browser (over DevTools) for the
//! cookies it would send to that host. The browser decrypts them, as it does for the owner; the node never reads the
//! cookie store itself, never reads another site's cookies, and keeps only the one host's, as the session for that
//! host (`jars/<host>.json`). The first call to the site is then already signed in, instead of walking the login page.
//!
//! Only the chosen host's cookies are kept, and only when the owner asks. This is not a sweep of every cookie from
//! every browser: it is one site, read once, on the owner's word.

use std::collections::BTreeSet;
use std::path::Path;

use crate::{browse, browsers, store};

/// The files a Chromium profile keeps its cookies and their key in, under the user-data-dir. Copying these alone (not
/// the whole profile, which holds history, the cache and everything else) is enough for the browser to read the
/// cookies from the copy.
const COOKIE_FILES: &[&str] = &["Local State", "Default/Cookies", "Default/Network/Cookies"];

/// Imports the owner's browser session for `host`: the cookies that browser would send to it, kept as the node's
/// session for that host. Returns how many cookies were kept.
pub fn session(host: &str) -> Result<usize, String> {
    if !is_host(host) {
        return Err(format!("not a host: {host}"));
    }
    let exe = browsers::current().ok_or_else(browsers::missing)?;
    let name = browsers::name_of(&exe).unwrap_or_else(|| "your browser".into());
    let profile = browsers::profile_dir(&exe).ok_or_else(|| format!("the node doesn't know where {name} keeps its cookies on this machine"))?;

    let work = store::home().join("import").join(format!("{}-{}", session_name(host), std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let copied = copy_cookie_store(&profile, &work.join("profile"))?;
    if !copied {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("{name} has no cookies here yet: open {host} in it and sign in, then try again"));
    }

    let held = read_cookies(&exe, &work);
    let _ = std::fs::remove_dir_all(&work);
    let held = held?;

    let jar = jar_for(host, &held);
    if jar.is_empty() {
        return Err(format!(
            "no cookies for {host} in {name}. Sign in to {host} there first; if you already are, {name} may lock its cookies to itself (app-bound encryption), and you can sign in through Unbrowse once instead"
        ));
    }
    let n = jar.len();
    store::write_json(&store::home().join("jars").join(format!("{host}.json")), &jar)?;
    Ok(n)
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

/// Opens the copied profile headless and reads the cookies the browser holds, each with the domain it was set for.
/// The browser decrypts them; the node runs it in `work` so this never touches the browser the owner is using or the
/// node's own sessions.
fn read_cookies(exe: &str, work: &Path) -> Result<Vec<(String, String, String)>, String> {
    let sockets = work.join("run");
    std::fs::create_dir_all(&sockets).map_err(|e| e.to_string())?;
    let run = |args: &[&str]| -> Result<std::process::Output, String> {
        let mut cmd = std::process::Command::new(browse::binary()?);
        cmd.env("AGENT_BROWSER_SOCKET_DIR", &sockets).env("AGENT_BROWSER_EXECUTABLE_PATH", exe);
        cmd.args(["--session", "unbrowse-import", "--profile"]).arg(work.join("profile")).args(args);
        cmd.output().map_err(|e| format!("the node's browser didn't run: {e}"))
    };
    // Headless (the default), so no window opens. getAllCookies needs no page open, so nothing is navigated to.
    let out = run(&["--json", "cookies", "get"]);
    let _ = run(&["close"]);
    let out = out?;
    if !out.status.success() {
        return Err(format!("the node's browser couldn't read the cookies: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(unbrowse_learn::mint::cookies_of(&String::from_utf8_lossy(&out.stdout)))
}

/// Whether a cookie set for `domain` is sent to `host`: a domain cookie (a leading dot) to that domain or a name
/// under it, a host-only cookie to its own host alone. The learner's rule (`unbrowse_learn::mint::sent_to`).
fn sent_to(domain: &str, host: &str) -> bool {
    unbrowse_learn::mint::sent_to(domain, host)
}

/// The cookies in `held` the browser would send to `host`, as a name→value jar. A cookie set for a parent domain is
/// kept, a parent host's own cookie is not, and one for another site is left out, so nothing but this host's session
/// is stored.
fn jar_for(host: &str, held: &[(String, String, String)]) -> std::collections::BTreeMap<String, String> {
    // The newest wins when two cookies share a name (a host cookie over a domain one); the browser lists them in
    // that order, so a later one replacing an earlier is right.
    let mut seen = BTreeSet::new();
    let mut jar = std::collections::BTreeMap::new();
    for (k, v, domain) in held {
        if !k.is_empty() && sent_to(domain, host) && seen.insert(k.clone()) {
            jar.insert(k.clone(), v.clone());
        }
    }
    jar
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
mod tests {
    use super::*;

    #[test]
    fn a_host_is_a_name_not_a_path() {
        assert!(is_host("github.com"));
        assert!(is_host("www.shop.co.uk"));
        assert!(!is_host("notahost"));
        assert!(!is_host("../jars"));
        assert!(!is_host("a/b.com"));
        assert!(!is_host(".leading.dot"));
        assert!(!is_host(""));
    }

    /// Only the host's cookies are kept: a cookie for the host or a parent domain, never another site's, and a name
    /// seen twice keeps the first (the browser lists the host's own cookie before the domain one).
    #[test]
    fn only_this_sites_cookies_are_kept() {
        let held = vec![
            ("sid".into(), "host-value".into(), "app.shop.com".into()),
            ("sid".into(), "domain-value".into(), ".shop.com".into()),
            ("pref".into(), "p".into(), ".shop.com".into()),
            ("other".into(), "x".into(), "tracker.net".into()),
            ("empty".into(), "e".into(), "".into()),
        ];
        let jar = jar_for("app.shop.com", &held);
        assert_eq!(jar.get("sid").map(String::as_str), Some("host-value"));
        assert_eq!(jar.get("pref").map(String::as_str), Some("p"));
        assert!(!jar.contains_key("other"), "another site's cookie is left out");
        assert!(!jar.contains_key("empty"));
        assert_eq!(jar.len(), 2);
    }

    /// A cookie the parent host set for itself alone (no leading dot) is not a subdomain's: a subdomain's jar never
    /// holds it, so it is never sent there.
    #[test]
    fn a_parent_hosts_own_cookie_never_enters_a_subdomains_jar() {
        let held = vec![("sid".into(), "dummy".into(), "shop.test".into()), ("pref".into(), "p".into(), ".shop.test".into())];
        let jar = jar_for("help.shop.test", &held);
        assert!(!jar.contains_key("sid"));
        assert_eq!(jar.get("pref").map(String::as_str), Some("p"));
        assert_eq!(jar_for("shop.test", &held).len(), 2);
    }

    /// Copying takes the cookie files, not the rest of the profile, and only when a cookie store is there.
    #[test]
    fn copying_takes_the_cookie_files_only() {
        let dir = std::env::temp_dir().join(format!("unbrowse-import-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = dir.join("profile");
        std::fs::create_dir_all(profile.join("Default")).unwrap();
        // An empty profile: nothing to copy.
        assert!(!copy_cookie_store(&profile, &dir.join("empty")).unwrap());
        std::fs::write(profile.join("Local State"), "{}").unwrap();
        std::fs::write(profile.join("Default/Cookies"), "sqlite").unwrap();
        std::fs::write(profile.join("Default/History"), "big history db").unwrap();
        let into = dir.join("copy");
        assert!(copy_cookie_store(&profile, &into).unwrap());
        assert!(into.join("Local State").is_file());
        assert!(into.join("Default/Cookies").is_file());
        assert!(!into.join("Default/History").exists(), "only the cookie files are copied, not history");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
