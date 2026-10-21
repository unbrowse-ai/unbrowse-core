#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod api;
mod chain;
mod learn;
mod run;
mod store;
mod vault;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use tauri::{Emitter, Manager};
use unbrowse_core::{load_or_create, KeyStore, KeychainStore};

/// Dev builds keep their key under a separate Keychain item, so testing never touches a
/// real identity.
const DEV: bool = cfg!(debug_assertions);
const KEYCHAIN_SERVICE: &str = if DEV { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };
const KEYCHAIN_ACCOUNT: &str = "root-key";

/// What the window may know about the identity: public values only.
#[derive(Clone, Serialize)]
struct IdentityView {
    address: String,
    created: bool,
}

#[derive(Clone, Serialize)]
struct NodeInfo {
    name: String,
    version: String,
    api_port: u16,
    dev: bool,
}

/// The node: everything the core holds for the window and for agents. Key material stays behind `keys`.
pub struct Node {
    keys: Box<dyn KeyStore + Send + Sync>,
    identity: Result<IdentityView, String>,
    info: NodeInfo,
    approvals: agents::Approvals,
    walks: learn::Walks,
    app: tauri::AppHandle,
}

type St<'a> = tauri::State<'a, Arc<Node>>;

fn open_identity(store: &KeychainStore) -> Result<IdentityView, String> {
    let id = load_or_create(store).map_err(|e| e.to_string())?;
    Ok(IdentityView { address: id.address.to_checksum(), created: id.created })
}

fn host_name() -> String {
    std::process::Command::new("scutil")
        .args(["--get", "LocalHostName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "this-node".into())
        .to_lowercase()
}

#[tauri::command]
fn identity(node: St) -> Result<IdentityView, String> {
    node.identity.clone()
}

#[tauri::command]
fn node_info(node: St) -> NodeInfo {
    node.info.clone()
}

fn modified_secs(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// A profile or jar is named for its host; anything else in those folders is a scratch walk.
fn is_host(name: &str) -> bool {
    name.contains('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// A site the node's browser has walked: it keeps a persistent profile per host.
#[derive(Serialize)]
struct SiteView {
    host: String,
    walked: Option<u64>,
}

#[tauri::command]
fn sites() -> Vec<SiteView> {
    let Ok(dir) = std::fs::read_dir(store::home().join("profiles")) else { return Vec::new() };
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
/// never a value: agents and the UI see references, the jar stays in the core.
#[derive(Serialize)]
struct SessionView {
    host: String,
    cookies: usize,
    updated: Option<u64>,
}

#[tauri::command]
fn sessions() -> Vec<SessionView> {
    let Ok(dir) = std::fs::read_dir(store::home().join("jars")) else { return Vec::new() };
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
    std::fs::remove_file(store::home().join("jars").join(format!("{host}.json"))).map_err(|e| e.to_string())
}

// ---- settings ----

#[tauri::command]
fn settings() -> store::Settings {
    store::load_settings()
}

#[tauri::command]
fn save_settings(settings: store::Settings) -> Result<store::Settings, String> {
    store::save_settings(&settings)?;
    Ok(settings)
}

// ---- routes ----

#[tauri::command]
fn routes() -> Vec<store::Route> {
    store::load_routes()
}

#[tauri::command]
fn delete_route(id: String) -> Result<(), String> {
    store::delete_route(&id)
}

#[tauri::command]
async fn call_route(node: St<'_>, id: String, inputs: HashMap<String, String>) -> Result<run::CallResult, String> {
    let r = tauri::async_runtime::spawn_blocking(move || run::call(&id, &inputs, "You")).await.map_err(|e| e.to_string())?;
    let _ = node.app.emit("activity", ());
    r
}

#[tauri::command]
async fn learn_walk(node: St<'_>, url: String) -> Result<learn::WalkView, String> {
    let n = node.inner().clone();
    tauri::async_runtime::spawn_blocking(move || learn::walk(&n.walks, &url)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn learn_keep(node: St, walk: String, index: usize, what: String, inputs: Option<Vec<(String, String)>>) -> Result<store::Route, String> {
    let r = learn::keep(&node.walks, &walk, index, &what, &inputs.unwrap_or_default());
    let _ = node.app.emit("activity", ());
    r
}

#[tauri::command]
fn activity(limit: Option<usize>) -> Vec<store::Activity> {
    store::read_activity(limit.unwrap_or(200))
}

// ---- agents and approvals ----

#[tauri::command]
fn agents_list() -> Vec<agents::Agent> {
    agents::list()
}

#[derive(Serialize)]
struct NewAgent {
    agent: agents::Agent,
    /// Shown once: the agent's address on this node and its token.
    setup: String,
}

#[tauri::command]
fn agent_create(node: St, name: String, cap_unb: f64, days: u64, approval_usd: f64) -> Result<NewAgent, String> {
    let (agent, setup) = agents::create(node.keys.as_ref(), &name, cap_unb, days, approval_usd, node.info.api_port)?;
    let _ = node.app.emit("activity", ());
    Ok(NewAgent { agent, setup })
}

#[tauri::command]
fn agent_revoke(node: St, index: u32) -> Result<agents::Agent, String> {
    let a = agents::revoke(index);
    let _ = node.app.emit("activity", ());
    a
}

#[tauri::command]
fn approvals(node: St) -> Vec<agents::Pending> {
    node.approvals.list()
}

#[tauri::command]
fn decide(node: St, id: String, approve: bool) -> Result<(), String> {
    node.approvals.decide(&id, approve)
}

// ---- vault ----

#[tauri::command]
fn vault_list() -> Vec<vault::Login> {
    vault::list()
}

#[tauri::command]
fn vault_add(site: String, account: String, kind: String, password: Option<String>) -> Result<vault::Login, String> {
    vault::add(DEV, &site, &account, &kind, password.as_deref())
}

#[tauri::command]
fn vault_remove(site: String, account: String) -> Result<(), String> {
    vault::remove(DEV, &site, &account)
}

#[tauri::command]
fn vault_reveal(node: St, site: String, account: String) -> Result<String, String> {
    vault::reveal(DEV, node.keys.as_ref(), &site, &account)
}

#[tauri::command]
fn vault_rotate(site: String, account: String) -> Result<vault::Login, String> {
    vault::rotate(&site, &account)
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let keys = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
            let identity = open_identity(&keys);
            let port = store::load_settings().api_port;
            let node = Arc::new(Node {
                keys: Box::new(keys),
                identity,
                info: NodeInfo { name: host_name(), version: env!("CARGO_PKG_VERSION").into(), api_port: port, dev: DEV },
                approvals: agents::Approvals::default(),
                walks: learn::Walks::default(),
                app: app.handle().clone(),
            });
            app.manage(node.clone());
            tauri::async_runtime::spawn(async move {
                if let Err(e) = api::serve(node, port).await {
                    eprintln!("agent API: {e}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            identity, node_info, sites, sessions, forget_session, settings, save_settings, routes, delete_route,
            call_route, learn_walk, learn_keep, activity, agents_list, agent_create, agent_revoke, approvals, decide,
            vault_list, vault_add, vault_remove, vault_reveal, vault_rotate
        ])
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
        assert!(store::load_route("../x").is_none());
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

    /// End to end on a real site: walk HN search in the node's browser, keep its API call, call it browserless
    /// with a new query. Needs network and Chrome: `cargo test -p unbrowse-node-app -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn learns_and_calls_a_real_route() {
        let walks = learn::Walks::default();
        let view = learn::walk(&walks, "https://hn.algolia.com/?q=rust").expect("walk");
        println!("walked: {} exchanges, {} candidates", view.exchanges, view.candidates.len());
        for c in &view.candidates {
            println!("  #{} {} {}{} {} {}b {:?}", c.index, c.method, c.host, c.path, c.status, c.bytes, c.keys);
        }
        let pick = view.candidates.iter().find(|c| c.keys.iter().any(|k| k == "hits" || k == "results")).expect("the search call");
        let route = learn::keep(&walks, &view.walk, pick.index, "Search stories", &[]).expect("keep");
        println!("route {} {} {} inputs {:?}", route.id, route.method, route.path, route.inputs.iter().map(|i| (&i.name, &i.default)).collect::<Vec<_>>());
        let mut inputs = HashMap::new();
        if let Some(q) = route.inputs.iter().find(|i| i.default.as_deref() == Some("rust")) {
            inputs.insert(q.name.clone(), "tauri".to_string());
        }
        let r = run::call(&route.id, &inputs, "test").expect("call");
        println!("call ok={} {}ms error={:?}", r.ok, r.ms, r.error);
        assert!(r.ok);
        assert_eq!(route.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["q"], "the page's query is the input");
        let hits = r.data.as_ref().and_then(|d| d.get("hits")).and_then(|h| h.as_array()).expect("hits");
        let first = hits.first().and_then(|h| h.get("title")).and_then(|t| t.as_str()).unwrap_or_default().to_string();
        println!("first hit for \"tauri\": {first}");
        assert!(hits.iter().any(|h| h.to_string().to_lowercase().contains("tauri")), "the new query was used");
        store::delete_route(&route.id).unwrap();
    }
}
