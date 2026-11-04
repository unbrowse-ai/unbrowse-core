//! What the node keeps on disk, beside the learner's own profiles and jars in `~/.unbrowse`:
//!
//! - `routes/<id>.json`: each route this node learned: the dependency graph and what the window shows about it;
//! - `activity.jsonl`: one line per thing the node did for an agent or the owner, newest last;
//! - `agents.json`, `vault.json`, `settings.json`: small indexes with no secret in them (keys are derived from the
//!   root key, passwords live in the Keychain or are derived on demand).
//!
//! Here: where the home is and how every file is read and written (versioned, readable by the owner alone). The
//! files themselves: `routes`, `activity`, `settings`, and `pricing` (the fee and the stakes).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{de::DeserializeOwned, Serialize};

use crate::sync::Locked;

mod routes;
mod activity;
mod settings;
mod pricing;

pub use routes::{body_bound, changes_state, delete_route, excluded_host, keep_learned, load_held, load_route, load_routes, over_bound, page_key, retire_route, route_bytes, route_writes, save_held, save_route, update_route, walked_hosts, Fetched, HeldRoute, Listing, Piece, Route, RouteInput, SocketRoute, Stored, WrongPage};
pub use activity::{log_activity, log_activity_in, read_activity, Activity};
pub use settings::{api_port, check_auto_stake, check_check_budget, check_claim_gas_share, check_max_fetch, load_settings, save_settings, settings_readable, Settings, ShareMode};
#[cfg(test)]
pub use routes::{Judged, RouteStats};
#[cfg(test)]
pub use settings::{DEPOSIT_FLOOR_USDC, GAS_RESERVE_USDC};
pub use pricing::{load_pricing, load_stakes, remember_stake, save_pricing, Pricing};

/// `~/.unbrowse`, or `UNBROWSE_HOME` when set (tests use a scratch folder so they never touch the owner's data).
pub fn home() -> PathBuf {
    #[cfg(test)]
    if let Some(h) = TEST_HOME.with(|h| h.borrow().clone()) {
        return h;
    }
    if let Some(h) = std::env::var_os("UNBROWSE_HOME") {
        return PathBuf::from(h);
    }
    user_home().join(".unbrowse")
}

#[cfg(test)]
thread_local! {
    static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// A fresh scratch folder as this test thread's home: the owner's data and other tests' are never touched.
#[cfg(test)]
pub fn scratch_home(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("unbrowse-test-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch home");
    use_home(&dir);
    dir
}

/// Makes `dir` this test thread's home (a thread a test starts takes the test's home this way).
#[cfg(test)]
pub fn use_home(dir: &Path) {
    TEST_HOME.with(|h| *h.borrow_mut() = Some(dir.to_path_buf()));
}

/// The user's home folder: `HOME`, else Windows' `USERPROFILE`.
pub fn user_home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Milliseconds since the Unix epoch, for timing a call or a passkey's counter.
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)).unwrap_or(0)
}

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub use unbrowse_files::Format;

/// The file at `path` in `format`, or the default when it is missing or doesn't read. One a newer node wrote reads as
/// the default too, and the owner is told once (it is never written over: [`write_json`]).
pub fn read_json<T: DeserializeOwned + Default>(path: &Path, format: &Format) -> T {
    match format.read_at(path) {
        Ok(v) => v.unwrap_or_default(),
        Err(r) => {
            if r.is_newer() {
                refused(path, &r);
            }
            T::default()
        }
    }
}

/// The same, for a file whose contents decide who may do what: a file that is missing is empty, but one that is
/// there and doesn't read, or that a newer node wrote, is an error, never read as empty.
pub fn read_json_strict<T: DeserializeOwned + Default>(path: &Path, format: &Format) -> Result<T, String> {
    match format.read_at(path) {
        Ok(v) => Ok(v.unwrap_or_default()),
        Err(r @ unbrowse_files::Refusal::Newer { .. }) => Err(r.message(path)),
        Err(r) => Err(format!("{}; fix or restore it first", r.message(path))),
    }
}

/// The file at `path` in `format`, if there is one that reads: none when it is missing, doesn't read or a newer node
/// wrote it (the owner is told once).
pub fn read_json_opt<T: DeserializeOwned>(path: &Path, format: &Format) -> Option<T> {
    format.read_at(path).map_err(|r| if r.is_newer() { refused(path, &r) }).ok().flatten()
}

/// Tells the owner, once a run, that a file a newer node wrote was left unread.
fn refused(path: &Path, r: &unbrowse_files::Refusal) {
    static TOLD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let mut told = TOLD.locked();
    if !told.iter().any(|p| p == path) {
        told.push(path.to_path_buf());
        eprintln!("{}", r.message(path));
    }
}

/// Writes `value` as JSON in `format`, carrying its version, readable by the owner alone: the node's files hold its
/// sessions (jars), its routes and what it did, so each is 0600, and every folder of the node's own under its home is
/// 0700, a folder kept from before included. A file a newer node wrote is never written over: that is an error.
pub fn write_json<T: Serialize + ?Sized>(path: &Path, format: &Format, value: &T) -> Result<(), String> {
    format.writable(path).map_err(|r| r.message(path))?;
    let bytes = format.to_vec_pretty(value)?;
    unbrowse_learn::client::write_private(path, &bytes).map_err(|e| e.to_string())?;
    narrow_to(path);
    Ok(())
}

/// Writes a file the node keeps for itself (a queue, a pass's state, a cache) where a failed write must not stop what
/// it was doing: the failure is said in the log, so a full disk or a permission error shows rather than the node
/// quietly reading stale state back.
pub fn keep_json<T: Serialize + ?Sized>(path: &Path, format: &Format, value: &T) {
    if let Err(e) = write_json(path, format, value) {
        eprintln!("store: couldn't write {}: {e}", path.display());
    }
}

/// The same for any write the node carries on past: `what` names it in the log when it fails.
pub fn log_failed<T>(what: &str, done: Result<T, String>) {
    if let Err(e) = done {
        eprintln!("store: couldn't {what}: {e}");
    }
}

/// Narrows every folder from the node's home down to `path`'s to the owner alone. A path outside the home is left as
/// it is: those folders are not the node's.
fn narrow_to(path: &Path) {
    let home = home();
    let Some(dir) = path.parent() else { return };
    let Ok(rel) = dir.strip_prefix(&home) else { return };
    let mut at = home.clone();
    let _ = unbrowse_learn::client::narrow(&at);
    for part in rel.components() {
        at.push(part);
        let _ = unbrowse_learn::client::narrow(&at);
    }
}

#[cfg(test)]
mod private_tests {
    use super::*;

    fn route(site: &str, root: &str, steps: &[&str]) -> Route {
        let steps: Vec<serde_json::Value> = steps
            .iter()
            .enumerate()
            .map(|(i, u)| serde_json::json!({ "exchange": i, "method": "GET", "status": 200, "url": u, "fields": [], "needs_browser": false }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "r1", "site": site, "what": "x", "method": "GET", "path": "/", "root": root, "inputs": [], "steps": steps.len(),
            "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "graph": { "steps": steps, "provisional": false }
        }))
        .expect("a route")
    }

    /// A route that reaches a host the owner excluded is caught by that host, whichever host the walk began on:
    /// its target, the page it starts from, or any step between.
    #[test]
    fn a_route_whose_target_is_excluded_is_refused_at_keep_and_call() {
        let excluded = vec!["private.example".to_string()];
        let cross = route("api.private.example", "https://public.example/", &["https://public.example/api/a", "https://api.private.example/v1/{path[1]}"]);
        assert_eq!(excluded_host(&cross, &excluded).as_deref(), Some("api.private.example"));
        let rooted = route("public.example", "https://www.private.example/", &["https://public.example/api/a"]);
        assert_eq!(excluded_host(&rooted, &excluded).as_deref(), Some("www.private.example"));
        let ported = route("public.example", "https://public.example/", &["https://private.example:8443/x", "https://public.example/api/a"]);
        assert_eq!(excluded_host(&ported, &excluded).as_deref(), Some("private.example"));
        let clean = route("public.example", "https://public.example/", &["https://public.example/api/a"]);
        assert_eq!(excluded_host(&clean, &excluded), None);
    }

    /// What the node writes is readable by its owner alone.
    #[cfg(unix)]
    #[test]
    fn a_written_file_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("unbrowse-store-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("jars").join("127.0.0.1.json");
        write_json(&path, &unbrowse_files::JAR, &serde_json::json!({ "sid": "dummy_cookie_123" })).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.join("jars")), 0o700);
        // Written again over a file kept before with a wider mode, it is narrowed.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_json(&path, &unbrowse_files::JAR, &serde_json::json!({ "sid": "dummy_cookie_456" })).unwrap();
        assert_eq!(mode(&path), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
