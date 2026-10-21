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
    /// The owner's identity, once the Keychain has handed over the root key. `None` while macOS is still asking
    /// whether this build may read it: the window and the agent API run meanwhile and say what they're waiting on.
    identity: std::sync::RwLock<Option<Result<IdentityView, String>>>,
    info: NodeInfo,
    approvals: agents::Approvals,
    walks: learn::Walks,
    chain: chain::Chain,
    /// Why the chain isn't up, if it isn't.
    chain_error: std::sync::Mutex<Option<String>>,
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
    node.identity.read().unwrap().clone().unwrap_or_else(|| Err(WAITING_FOR_KEY.into()))
}

pub const WAITING_FOR_KEY: &str = "Waiting for Keychain access: allow Unbrowse in the macOS dialog.";

impl Node {
    /// Whether the root key can be read without a prompt. Everything that signs or checks a token waits for this.
    pub fn unlocked(&self) -> bool {
        matches!(*self.identity.read().unwrap(), Some(Ok(_)))
    }

    /// The key store, once reading it can't stop on a dialog.
    pub fn key(&self) -> Result<&(dyn KeyStore + Send + Sync), String> {
        if self.unlocked() { Ok(self.keys.as_ref()) } else { Err(WAITING_FOR_KEY.into()) }
    }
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
    let route = store::load_route(&id).ok_or("no such route")?;
    let _ = node.app.emit("call", run::CallEvent::start(&route, "You", None));
    let r = tauri::async_runtime::spawn_blocking(move || run::call(&id, &inputs, "You")).await.map_err(|e| e.to_string())?;
    if let Ok(res) = &r {
        let _ = node.app.emit("call", run::CallEvent::end(&route, "You", None, res, None));
    }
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

/// Creates the key and sets its cap and expiry on the chain (authorizeAgent), so the contract enforces them too.
#[tauri::command]
async fn agent_create(node: St<'_>, name: String, cap_unb: f64, days: u64, approval_usd: f64) -> Result<NewAgent, String> {
    let (mut agent, setup) = agents::create(node.key()?, &name, cap_unb, days, approval_usd, node.info.api_port)?;
    match chain::authorize(&node.chain, node.key()?, agent.index, cap_unb, agent.expires).await {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("authorising {}: {e}", agent.name),
    }
    let _ = node.app.emit("activity", ());
    Ok(NewAgent { agent, setup })
}

/// Revokes on the chain first: vouchers signed before still pay, nothing signed after does (US-004).
#[tauri::command]
async fn agent_revoke(node: St<'_>, index: u32) -> Result<agents::Agent, String> {
    if agents::list().iter().any(|a| a.index == index && a.tx.is_some()) {
        chain::revoke(&node.chain, node.key()?, index).await?;
    }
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
    vault::reveal(DEV, node.key()?, &site, &account)
}

#[tauri::command]
fn vault_rotate(site: String, account: String) -> Result<vault::Login, String> {
    vault::rotate(&site, &account)
}

// ---- the chain ----

#[derive(Serialize)]
struct ChainStatus {
    up: bool,
    error: Option<String>,
    rpc: String,
    deployment: Option<chain::Deployment>,
}

#[tauri::command]
fn chain_status(node: St) -> ChainStatus {
    let d = node.chain.deployment.lock().unwrap().clone();
    ChainStatus { up: d.is_some(), error: node.chain_error.lock().unwrap().clone(), rpc: "Local devnet (Anvil)".into(), deployment: d }
}

#[tauri::command]
async fn wallet(node: St<'_>) -> Result<chain::WalletView, String> {
    chain::wallet(&node.chain, node.key()?).await
}

async fn done(node: &Node, r: Result<String, String>) -> Result<String, String> {
    let _ = node.app.emit("activity", ());
    r
}

#[tauri::command]
async fn faucet(node: St<'_>, amount: f64) -> Result<String, String> {
    done(&node, chain::faucet(&node.chain, node.key()?, amount).await).await
}

#[tauri::command]
async fn deposit(node: St<'_>, amount: f64) -> Result<String, String> {
    done(&node, chain::deposit(&node.chain, node.key()?, amount).await).await
}

#[tauri::command]
async fn request_withdraw(node: St<'_>, amount: f64) -> Result<String, String> {
    done(&node, chain::request_withdraw(&node.chain, node.key()?, amount).await).await
}

#[tauri::command]
async fn withdraw(node: St<'_>) -> Result<String, String> {
    done(&node, chain::withdraw(&node.chain, node.key()?).await).await
}

#[tauri::command]
async fn pledge(node: St<'_>, amount: f64) -> Result<String, String> {
    done(&node, chain::pledge(&node.chain, node.key()?, amount).await).await
}

#[tauri::command]
async fn request_unpledge(node: St<'_>, amount: f64) -> Result<String, String> {
    done(&node, chain::request_unpledge(&node.chain, node.key()?, amount).await).await
}

#[tauri::command]
async fn unpledge(node: St<'_>) -> Result<String, String> {
    done(&node, chain::unpledge(&node.chain, node.key()?).await).await
}

#[tauri::command]
async fn advance_day(node: St<'_>) -> Result<(), String> {
    chain::advance_day(&node.chain).await
}

#[tauri::command]
async fn list_route(node: St<'_>, id: String, fee: f64) -> Result<store::Route, String> {
    let mut route = store::load_route(&id).ok_or("no such route")?;
    if fee <= 0.0 {
        return Err("set a fee above zero".into());
    }
    let tx = chain::list_entry(&node.chain, node.key()?, &id, &route.site, fee, &route.what).await?;
    route.listing = Some(store::Listing { entry_id: format!("{:#x}", chain::entry_id(&id)), fee_unb: fee, tx, listed_at: store::now(), live: true });
    store::save_route(&route)?;
    let _ = node.app.emit("activity", ());
    Ok(route)
}

#[tauri::command]
async fn set_route_fee(node: St<'_>, id: String, fee: f64) -> Result<store::Route, String> {
    let mut route = store::load_route(&id).ok_or("no such route")?;
    let tx = chain::set_fee(&node.chain, node.key()?, &id, fee).await?;
    if let Some(l) = route.listing.as_mut() {
        l.fee_unb = fee;
        l.tx = tx;
    }
    store::save_route(&route)?;
    let _ = node.app.emit("activity", ());
    Ok(route)
}

#[tauri::command]
async fn delist_route(node: St<'_>, id: String) -> Result<store::Route, String> {
    let mut route = store::load_route(&id).ok_or("no such route")?;
    let tx = chain::delist_entry(&node.chain, node.key()?, &id, &route.what).await?;
    if let Some(l) = route.listing.as_mut() {
        l.live = false;
        l.tx = tx;
    }
    store::save_route(&route)?;
    let _ = node.app.emit("activity", ());
    Ok(route)
}

#[tauri::command]
async fn hold_route(node: St<'_>, id: String, on: bool) -> Result<(), String> {
    chain::hold(&node.chain, node.key()?, &id, on).await?;
    let _ = node.app.emit("activity", ());
    Ok(())
}

#[derive(Serialize)]
struct RouteChain {
    id: String,
    listed: bool,
    live: bool,
    fee: f64,
    held: bool,
}

/// What the chain says about each route: listed, its fee, held by this node.
#[tauri::command]
async fn routes_on_chain(node: St<'_>) -> Result<Vec<RouteChain>, String> {
    let mut out = Vec::new();
    for r in store::load_routes() {
        let e = chain::entry(&node.chain, &r.id).await?;
        let held = chain::holding(&node.chain, node.key()?, &r.id).await?;
        out.push(RouteChain { id: r.id, listed: e.is_some(), live: e.as_ref().is_some_and(|e| e.live), fee: e.map(|e| e.fee).unwrap_or(0.0), held });
    }
    Ok(out)
}

#[derive(Serialize)]
struct AgentSpend {
    index: u32,
    spent: f64,
    cap: f64,
}

#[tauri::command]
async fn agents_spend(node: St<'_>) -> Result<Vec<AgentSpend>, String> {
    let mut out = Vec::new();
    for a in agents::list() {
        if let Ok((spent, cap)) = chain::agent_spend(&node.chain, node.key()?, a.index).await {
            out.push(AgentSpend { index: a.index, spent, cap });
        }
    }
    Ok(out)
}

/// Claims every agent's passed lines for this epoch and the last (the claim window is one epoch).
async fn claim_all(node: &Node) -> Result<u32, String> {
    let epoch = chain::current_epoch(&node.chain).await?;
    let mut n = 0;
    for a in agents::list() {
        for e in [epoch.saturating_sub(1), epoch] {
            if chain::claim(&node.chain, node.key()?, a.index, e).await?.is_some() {
                n += 1;
            }
        }
    }
    if n > 0 {
        let _ = node.app.emit("activity", ());
    }
    Ok(n)
}

#[tauri::command]
async fn claim_now(node: St<'_>) -> Result<u32, String> {
    claim_all(&node).await
}

#[tauri::command]
async fn board(node: St<'_>) -> Result<Vec<chain::BoardRow>, String> {
    chain::board(&node.chain).await
}

/// `unbrowse-node-app agent new <name> [cap_unb] [days] [approval_usd]`: a key for an agent on a machine where no
/// one clicks Wallet, made from the same root key and authorised on the chain the same way. Prints the setup once.
fn agent_new(args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        eprintln!("usage: unbrowse-node-app agent new <name> [cap_unb] [days] [approval_usd]");
        return 2;
    };
    let num = |i: usize, d: f64| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (cap, days, approval) = (num(1, 10.0), num(2, 30.0) as u64, num(3, 5.0));
    let keys = match KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let _ = open_identity(&keys);
    let (mut agent, setup) = match agents::create(&keys, name, cap, days, approval, store::load_settings().api_port) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let chain = chain::Chain::default();
    let authorised = tauri::async_runtime::block_on(async {
        chain.start().await?;
        chain::authorize(&chain, &keys, agent.index, cap, agent.expires).await
    });
    match authorised {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("the key works for free routes; authorising it to pay failed: {e}"),
    }
    println!("{setup}");
    0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("agent") && args.get(2).map(String::as_str) == Some("new") {
        std::process::exit(agent_new(&args[3..]));
    }
    tauri::Builder::default()
        .setup(|app| {
            let keys = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
            let port = store::load_settings().api_port;
            let node = Arc::new(Node {
                keys: Box::new(keys),
                identity: std::sync::RwLock::new(None),
                info: NodeInfo { name: host_name(), version: env!("CARGO_PKG_VERSION").into(), api_port: port, dev: DEV },
                approvals: agents::Approvals::default(),
                walks: learn::Walks::default(),
                chain: chain::Chain::default(),
                chain_error: std::sync::Mutex::new(None),
                app: app.handle().clone(),
            });
            app.manage(node.clone());
            // The first Keychain read can wait on a macOS dialog for as long as the owner takes, so it runs on its own
            // thread and nothing else holds for it.
            let n = node.clone();
            std::thread::spawn(move || {
                let id = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string()).and_then(|k| open_identity(&k));
                *n.identity.write().unwrap() = Some(id);
                let _ = n.app.emit("identity", ());
            });
            // The chain: start it, then claim what agents paid for, once a minute (FR-6b: claimed automatically,
            // batched, always inside the payer's window).
            let n = node.clone();
            tauri::async_runtime::spawn(async move {
                match n.chain.start().await {
                    Ok(_) => {
                        let _ = n.app.emit("chain", ());
                    }
                    Err(e) => {
                        *n.chain_error.lock().unwrap() = Some(e);
                        let _ = n.app.emit("chain", ());
                        return;
                    }
                }
                loop {
                    if !n.unlocked() {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                    if let Err(e) = claim_all(&n).await {
                        eprintln!("claims: {e}");
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
            });
            tauri::async_runtime::spawn(async move {
                if let Err(e) = api::serve(node, port).await {
                    eprintln!("agent API: {e}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            identity, node_info, sites, sessions, forget_session, settings, save_settings, routes, delete_route,
            call_route, activity, agents_list, agent_create, agent_revoke, approvals, decide,
            vault_list, vault_add, vault_remove, vault_reveal, vault_rotate, chain_status, wallet, faucet, deposit,
            request_withdraw, withdraw, pledge, request_unpledge, unpledge, advance_day, list_route, set_route_fee,
            delist_route, hold_route, routes_on_chain, agents_spend, claim_now, board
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

    /// The agent's path, no human choosing: walk a page with a goal, the node picks the call, keeps it, calls it.
    #[test]
    #[ignore]
    fn learns_the_goal_without_a_human() {
        let walks = learn::Walks::default();
        let (route, by) = learn::learn_goal(&walks, "https://hn.algolia.com/?q=rust", "search Hacker News stories").expect("learn");
        println!("hn: picked {} {} {} by {by}", route.method, route.site, route.path);
        assert!(route.site.contains("algolia.net") && route.inputs.iter().any(|i| i.name == "q"));
        let r = run::call(&route.id, &HashMap::from([("q".to_string(), "tauri".to_string())]), "test").unwrap();
        assert!(r.ok);
        store::delete_route(&route.id).unwrap();

        let (route, by) = learn::learn_goal(&walks, "https://unbrowse.ai", "list the sites unbrowse supports").expect("learn");
        println!("unbrowse.ai: picked {} {} {} by {by}", route.method, route.site, route.path);
        assert!(route.path.starts_with("/api/v1/sites"), "picked {}", route.path);
        store::delete_route(&route.id).unwrap();
    }
}
