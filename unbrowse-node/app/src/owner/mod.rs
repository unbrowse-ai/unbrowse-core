//! What the owner's window asks of the node: `owner()` runs a command by name from `commands::OWNER_COMMANDS`, and
//! the handlers it runs live here (the node's state), in `keys` (the vault and the root key) and in `onchain` (the
//! wallet, bond and stakes). The node's market moves (`node::market`) are commands too.

pub(crate) mod commands;
pub(crate) mod keys;
pub(crate) mod onchain;

use std::collections::HashMap;
use std::sync::Arc;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::node::{vault_keep, Node, NodeInfo, St};
use crate::{agents, api, autostake, chain, link, run, share, store, vault};

pub enum OwnerError {
    Unknown,
    Failed(String),
}

impl From<String> for OwnerError {
    fn from(m: String) -> Self {
        OwnerError::Failed(m)
    }
}

pub(crate) fn arg<T: serde::de::DeserializeOwned>(a: &serde_json::Value, k: &str) -> Result<T, OwnerError> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| OwnerError::Failed(format!("{k}: {e}")))
}

pub(crate) fn out<T: Serialize>(v: T) -> Result<serde_json::Value, OwnerError> {
    serde_json::to_value(v).map_err(|e| OwnerError::Failed(e.to_string()))
}

/// The window's commands, by name, with their arguments as a JSON object: what `POST /owner/{command}` runs. Each is
/// one entry in `commands::OWNER_COMMANDS`.
pub async fn owner(node: &Arc<Node>, cmd: &str, a: serde_json::Value) -> Result<serde_json::Value, OwnerError> {
    match commands::OWNER_COMMANDS.iter().find(|c| c.name == cmd) {
        Some(c) => c.run(node, &a).await,
        None => Err(OwnerError::Unknown),
    }
}

pub(crate) fn node_info(node: St) -> NodeInfo {
    node.info.clone()
}

pub(crate) fn modified_secs(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// A profile or jar is named for its host; anything else in those folders is a scratch walk.
pub(crate) fn is_host(name: &str) -> bool {
    name.contains('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// A site the node's browser has walked: it keeps a persistent profile per host.
#[derive(Serialize)]
pub(crate) struct SiteView {
    pub(crate) host: String,
    pub(crate) walked: Option<u64>,
}

pub(crate) fn sites() -> Vec<SiteView> {
    let Ok(dir) = std::fs::read_dir(store::home().join("profiles")) else { return Vec::new() };
    let mut out: Vec<SiteView> = dir
        .flatten()
        .filter_map(|e| {
            let host = e.file_name().into_string().ok()?;
            is_host(&host).then(|| SiteView { walked: modified_secs(&e.path()), host })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.walked));
    out
}

/// A live session the node holds for a site. Only the count of cookies crosses into the window,
/// never a value: agents and the UI see references, the jar stays in the core.
#[derive(Serialize)]
pub(crate) struct SessionView {
    pub(crate) host: String,
    pub(crate) cookies: usize,
    pub(crate) updated: Option<u64>,
}

pub(crate) fn sessions() -> Vec<SessionView> {
    let Ok(dir) = std::fs::read_dir(store::home().join("jars")) else { return Vec::new() };
    let mut out: Vec<SessionView> = dir
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let host = file.strip_suffix(".json")?.to_string();
            if !is_host(&host) {
                return None;
            }
            let jar: serde_json::Map<String, serde_json::Value> = store::read_json_opt(&e.path(), &unbrowse_files::JAR)?;
            Some(SessionView { host, cookies: jar.len(), updated: modified_secs(&e.path()) })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.updated));
    out
}

/// Signs the node out of a site by dropping its jar; the next call to that site walks it again.
pub(crate) fn forget_session(host: String) -> Result<(), String> {
    if !is_host(&host) {
        return Err(format!("not a host: {host}"));
    }
    std::fs::remove_file(store::home().join("jars").join(format!("{host}.json"))).map_err(|e| e.to_string())
}


pub(crate) fn settings() -> store::Settings {
    store::load_settings()
}

pub(crate) fn save_settings(settings: store::Settings) -> Result<store::Settings, String> {
    store::check_max_fetch(settings.max_fetch_usdc)?;
    store::check_auto_stake(settings.auto_stake_unb)?;
    store::check_max_fetch(settings.check_budget_usdc).map_err(|_| "the check budget is a sum of USDC, zero or more".to_string())?;
    for (what, v) in [("the deposit to keep", settings.deposit_floor_usdc), ("the gas to keep", settings.gas_reserve_usdc)] {
        if !(v.is_finite() && v >= 0.0) {
            return Err(format!("{what} is a sum of USDC, zero or more"));
        }
    }
    store::check_claim_gas_share(settings.claim_gas_share)?;
    store::save_settings(&settings)?;
    unbrowse_learn::egress::allow_private(settings.private_network);
    Ok(settings)
}


pub(crate) fn routes() -> Vec<store::Route> {
    store::load_routes()
}

pub(crate) fn delete_route(id: String) -> Result<(), String> {
    store::delete_route(&id)
}

pub(crate) async fn call_route(node: St<'_>, id: String, inputs: HashMap<String, String>) -> Result<run::CallResult, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // The owner runs a kept copy of another contributor's route only while it is still listed, as agents do.
    share::still_listed(node, &route).await.map_err(|n| n.why())?;
    // And only while its body keeps the owner's session on the route's own site, the check every agent call makes.
    share::bound(&route)?;
    let inputs = vault::fill_inputs(&vault_keep(node.key().map(|k| k as &dyn KeyStore))?, node.key()?, &route, &inputs, false)?;
    let started = run::CallEvent::start(&route, "You", None);
    node.events.emit("call", &started);
    let frames = api::heal_frames(node, &id);
    let r = tokio::task::spawn_blocking(move || run::call_watched(route, &inputs, "You", Some(frames), &[unbrowse_learn::fields::ALL.to_string()])).await.map_err(|e| e.to_string());
    let r = r.and_then(|r| r);
    node.events.emit("call", match &r {
        Ok(res) => started.end(res, None),
        Err(_) => started.failed(),
    });
    node.events.emit("activity", ());
    r
}

pub(crate) fn activity(limit: Option<usize>) -> Vec<store::Activity> {
    store::read_activity(limit.unwrap_or(200))
}


pub(crate) fn agents_list() -> Vec<agents::Agent> {
    agents::list()
}

#[derive(Serialize)]
pub(crate) struct NewAgent {
    pub(crate) agent: agents::Agent,
    /// Shown once: the agent's address on this node and its token.
    pub(crate) setup: String,
}

/// Creates the key and, once the node is on the network, sets its cap and expiry on the chain (authorizeAgent), so the
/// contract enforces them too. A local node writes nothing to the chain: joining grants it (`agents::keep_granted`).
pub(crate) async fn agent_create(node: St<'_>, name: String, cap_usdc: f64, days: u64) -> Result<NewAgent, String> {
    let (mut agent, setup) = agents::create(node.key()?, &name, cap_usdc, days, node.info.api_port)?;
    if link::on_network(node).is_none() {
        node.events.emit("activity", ());
        return Ok(NewAgent { agent, setup });
    }
    match chain::authorize(&node.chain, node.key()?, agent.index, cap_usdc, agent.expires).await {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("authorising {}: {e}", agent.name),
    }
    node.events.emit("activity", ());
    Ok(NewAgent { agent, setup })
}

/// Sets an agent key's cap (under Advanced), then grants it on the chain at once if the owner has signed in.
pub(crate) fn agent_set_cap(node: &Arc<Node>, index: u32, cap_usdc: f64) -> Result<agents::Agent, String> {
    let a = agents::set_cap(index, cap_usdc)?;
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        let n = node.clone();
        rt.spawn(async move { agents::keep_granted(&n).await });
    }
    node.events.emit("activity", ());
    Ok(a)
}

/// Revokes here first, whatever the chain does: from this moment the key's token opens nothing on this node, and the
/// node signs nothing more for it. Then on the chain (vouchers signed before
/// still pay, nothing signed after does, US-004); a chain that is down or no longer knows the key is said in the
/// log, and never leaves the key live here.
pub(crate) async fn agent_revoke(node: St<'_>, index: u32) -> Result<agents::Agent, String> {
    let a = agents::revoke(index)?;
    if a.tx.is_some() {
        let on_chain = match node.key() {
            Ok(keys) => chain::revoke(&node.chain, keys, index).await,
            Err(e) => Err(e),
        };
        if let Err(e) = on_chain {
            eprintln!("revoking {} on the chain: {e}", a.name);
            store::log_activity(&store::Activity {
                at: store::now(),
                who: "You".into(),
                site: "This node".into(),
                what: format!("Revoked {}'s key here; the chain didn't take the revoke", a.name),
                kind: "key".into(),
                result: "failed".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some(e),
            });
        }
    }
    node.events.emit("activity", ());
    Ok(a)
}


/// What "Earn from routes I use" asks for when it is turned on with no budget (spec §76.1 item 3): the budget is stake at
/// risk (R6.35), so it starts at 0 and the node never picks one.
pub const NEEDS_BUDGET: &str = "Earn from routes I use needs a budget: the most UNB of your bond the node may stake on the routes your agents use (budget_unb, above 0). It starts at 0, and the node never picks one, because that stake is at risk.";

#[derive(Serialize)]
pub(crate) struct Earning {
    /// The most UNB of the bond the node stakes by its agents' use or pick; 0 is off.
    pub(crate) budget_unb: f64,
    /// What the stake risks, said whenever it is turned on.
    pub(crate) risk: &'static str,
}

/// "Earn from routes I use" (spec §74, §75.3, §76.1 item 3): on with the budget the owner gives, or off. On with no
/// budget, or with 0, is refused with `NEEDS_BUDGET`: the node never picks a budget for the owner. Off sets it to 0, and
/// stake by use comes off at the next epoch close, and cools.
pub(crate) fn earn_from_use(on: bool, budget_unb: Option<f64>) -> Result<Earning, String> {
    let budget = match (on, budget_unb) {
        (false, _) => 0.0,
        (true, Some(b)) if b.is_finite() && b > 0.0 => b,
        (true, _) => return Err(NEEDS_BUDGET.into()),
    };
    let mut s = store::load_settings();
    let was = s.auto_stake();
    s.auto_stake_unb = budget;
    store::save_settings(&s)?;
    if was != budget {
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "You".into(),
            site: String::new(),
            what: if budget > 0.0 { "Turned on Earn from routes I use".into() } else { "Turned off Earn from routes I use".into() },
            kind: "wallet".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(if budget > 0.0 { format!("A budget of {budget} UNB, from the next epoch close. {}", autostake::RISK) } else { "Stake by use comes off at the next epoch close, and cools".into() }),
        });
    }
    Ok(Earning { budget_unb: budget, risk: autostake::RISK })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{learn, run};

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

    /// "Earn from routes I use" starts at 0 and turning it on without a budget is refused by name (spec §76.1 item 3);
    /// on takes exactly the budget given, and off sets it back to 0.
    #[test]
    fn earning_from_routes_i_use_needs_a_budget_the_node_never_picks() {
        let _home = store::scratch_home("earn-budget");
        assert_eq!(store::load_settings().auto_stake(), 0.0, "off by default");
        for no in [None, Some(0.0), Some(-5.0), Some(f64::NAN)] {
            let e = earn_from_use(true, no).err().unwrap();
            assert!(e.contains("needs a budget") && e.contains("budget_unb"), "{e}");
        }
        assert_eq!(store::load_settings().auto_stake(), 0.0, "a refused switch stakes nothing");
        assert_eq!(earn_from_use(true, Some(2500.0)).unwrap().budget_unb, 2500.0);
        assert_eq!(store::load_settings().auto_stake(), 2500.0);
        assert_eq!(earn_from_use(false, Some(9.0)).unwrap().budget_unb, 0.0);
        assert_eq!(store::load_settings().auto_stake(), 0.0);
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
