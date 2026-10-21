#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use tauri::Manager;
use unbrowse_core::{load_or_create, KeychainStore};

/// Dev builds keep their key under a separate Keychain item, so testing never touches a
/// real identity.
const KEYCHAIN_SERVICE: &str =
    if cfg!(debug_assertions) { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };
const KEYCHAIN_ACCOUNT: &str = "root-key";

/// What the window may know about the identity: public values only.
#[derive(Clone, Serialize)]
struct IdentityView {
    address: String,
    created: bool,
}

struct Core {
    identity: Result<IdentityView, String>,
}

fn open_identity() -> Result<IdentityView, String> {
    let store = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
    let id = load_or_create(&store).map_err(|e| e.to_string())?;
    Ok(IdentityView { address: id.address.to_checksum(), created: id.created })
}

#[tauri::command]
fn identity(core: tauri::State<'_, Core>) -> Result<IdentityView, String> {
    core.identity.clone()
}

/// Where the learner keeps its per-site state: the same folders `unbrowse_learn::site::Site` uses.
fn unbrowse_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(".unbrowse")
}

fn modified_secs(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// A profile or jar is named for its host; anything else in those folders is a scratch walk.
fn is_host(name: &str) -> bool {
    name.contains('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[derive(Serialize)]
struct NodeInfo {
    name: String,
    version: String,
}

#[tauri::command]
fn node_info() -> NodeInfo {
    let name = std::process::Command::new("scutil")
        .args(["--get", "LocalHostName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "this-node".into());
    NodeInfo { name: name.to_lowercase(), version: env!("CARGO_PKG_VERSION").into() }
}

/// A site the node's browser has walked: it keeps a persistent profile per host.
#[derive(Serialize)]
struct SiteView {
    host: String,
    walked: Option<u64>,
}

#[tauri::command]
fn sites() -> Vec<SiteView> {
    let Ok(dir) = std::fs::read_dir(unbrowse_home().join("profiles")) else { return Vec::new() };
    let mut out: Vec<SiteView> = dir
        .flatten()
        .filter_map(|e| {
            let host = e.file_name().into_string().ok()?;
            is_host(&host).then(|| SiteView { walked: modified_secs(&e.path()), host })
        })
        .collect();
    out.sort_by(|a, b| b.walked.cmp(&a.walked));
    out
}

/// A live session the node holds for a site. Only the count of cookies crosses into the window,
/// never a name's value: agents and the UI see references, the jar stays in the core.
#[derive(Serialize)]
struct SessionView {
    host: String,
    cookies: usize,
    updated: Option<u64>,
}

#[tauri::command]
fn sessions() -> Vec<SessionView> {
    let Ok(dir) = std::fs::read_dir(unbrowse_home().join("jars")) else { return Vec::new() };
    let mut out: Vec<SessionView> = dir
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let host = file.strip_suffix(".json")?.to_string();
            if !is_host(&host) {
                return None;
            }
            let jar: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            Some(SessionView { host, cookies: jar.len(), updated: modified_secs(&e.path()) })
        })
        .collect();
    out.sort_by(|a, b| b.updated.cmp(&a.updated));
    out
}

/// Signs the node out of a site by dropping its jar; the next call to that site walks it again.
#[tauri::command]
fn forget_session(host: String) -> Result<(), String> {
    if !is_host(&host) {
        return Err(format!("not a host: {host}"));
    }
    std::fs::remove_file(unbrowse_home().join("jars").join(format!("{host}.json"))).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            app.manage(Core { identity: open_identity() });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![identity, node_info, sites, sessions, forget_session])
        .run(tauri::generate_context!())
        .expect("error while running Unbrowse");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_only() {
        assert!(is_host("www.carousell.sg"));
        assert!(is_host("queue.sistic.com.sg"));
        assert!(!is_host("hook-door"));
        assert!(!is_host("../jars"));
        assert!(!is_host("a/b.com"));
        assert!(forget_session("../../etc/passwd".into()).is_err());
    }

    /// Reads this machine's real profiles and jars; prints what the window would get.
    #[test]
    fn reads_the_node_state() {
        let sites = sites();
        let sessions = sessions();
        println!("{} sites walked: {:?}", sites.len(), sites.iter().map(|s| &s.host).collect::<Vec<_>>());
        println!("{} live sessions: {:?}", sessions.len(), sessions.iter().map(|s| (&s.host, s.cookies)).collect::<Vec<_>>());
        assert!(sites.iter().all(|s| is_host(&s.host)));
    }
}
