//! Agent keys (PRD US-004, FR-2) and approvals (US-016, FR-17).
//!
//! Each agent gets its own key, derived from the root key by index, so nothing secret is stored: `agents.json` keeps
//! only the name, the limits and the index. The agent receives a setup string once (the node's address and its API
//! token, itself derived from the agent key) and authenticates every request with it.
//!
//! A request that pays more than the key's threshold, or whose amount the node can't read, waits here for the
//! owner, at most five minutes; no answer declines it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use unbrowse_core::{Action, ApprovalPolicy, KeyStore, RootKey, UsdCents};

use crate::store::{self, Activity};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub index: u32,
    pub name: String,
    pub address: String,
    /// The most this key may spend in one epoch, in UNB.
    pub cap_unb: f64,
    /// Seconds since the epoch after which the key is refused.
    pub expires: u64,
    /// Payments above this many dollars ask the owner first.
    pub approval_usd: f64,
    pub created: u64,
    pub revoked: bool,
    /// The authorisation transaction on the chain, once made.
    #[serde(default)]
    pub tx: Option<String>,
    /// Drawn fresh for this key and part of its token: a key made again under the same index never shares a token
    /// with one made before it. None for a key made before salts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salt: Option<String>,
}

fn path() -> std::path::PathBuf {
    store::home().join("agents.json")
}

/// The agents, for checking a token: a file that doesn't read lets no one in.
pub fn list() -> Vec<Agent> {
    store::read_json(&path())
}

/// The agents, for changing them: a file that is there and doesn't read is an error, never an empty list a new key
/// would be numbered from and saved over.
fn list_strict() -> Result<Vec<Agent>, String> {
    store::read_json_strict(&path())
}

fn save(all: &[Agent]) -> Result<(), String> {
    store::write_json(&path(), &all)
}

/// Held while `agents.json` is read and written back, across processes (the window's node and `agent new` in a
/// shell): two keys made at once never take one index, and a revoke is never lost under a create.
struct Held(std::fs::File);

impl Held {
    fn take() -> Result<Self, String> {
        let _ = std::fs::create_dir_all(store::home());
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(store::home().join("agents.lock")).map_err(|e| e.to_string())?;
        f.lock().map_err(|e| e.to_string())?;
        Ok(Held(f))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Agent `a`'s bearer token.
pub fn token_of(root: &RootKey, a: &Agent) -> String {
    root.agent(a.index).api_token_with(a.salt.as_deref())
}

/// Creates the next agent key and returns it with its one-time setup string.
pub fn create(keys: &dyn KeyStore, name: &str, cap_unb: f64, days: u64, approval_usd: f64, port: u16) -> Result<(Agent, String), String> {
    if name.trim().is_empty() {
        return Err("give the agent a name".into());
    }
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let held = Held::take()?;
    let mut all = list_strict()?;
    let index = all.iter().map(|a| a.index + 1).max().unwrap_or(0);
    let key = root.agent(index);
    let agent = Agent {
        index,
        name: name.trim().to_string(),
        address: key.address.to_checksum(),
        cap_unb,
        expires: store::now() + days.max(1) * 86_400,
        approval_usd,
        created: store::now(),
        revoked: false,
        tx: None,
        salt: Some(hex::encode(salt)),
    };
    all.push(agent.clone());
    save(&all)?;
    drop(held);
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: "This node".into(),
        what: format!("Created a key for {}", agent.name),
        kind: "key".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("cap {cap_unb} UNB a day, asks above ${approval_usd}")),
    });
    let token = token_of(&root, &agent);
    let setup = format!(
        "# Claude Code (MCP):\nclaude mcp add --transport http unbrowse http://127.0.0.1:{port}/mcp --header \"Authorization: Bearer {token}\"\n\n# Any other agent, or the unb CLI:\nexport UNBROWSE_NODE=http://127.0.0.1:{port}\nexport UNBROWSE_AGENT_TOKEN={token}"
    );
    Ok((agent, setup))
}

pub fn set_tx(index: u32, tx: &str) {
    let Ok(_held) = Held::take() else { return };
    let Ok(mut all) = list_strict() else { return };
    if let Some(a) = all.iter_mut().find(|a| a.index == index) {
        a.tx = Some(tx.to_string());
        let _ = save(&all);
    }
}

/// Revokes every key made under `index`: from here no token of it passes.
pub fn revoke(index: u32) -> Result<Agent, String> {
    let held = Held::take()?;
    let mut all = list_strict()?;
    let mut out = None;
    for a in all.iter_mut().filter(|a| a.index == index) {
        a.revoked = true;
        out.get_or_insert_with(|| a.clone());
    }
    let out = out.ok_or("no such agent")?;
    save(&all)?;
    drop(held);
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: "This node".into(),
        what: format!("Revoked {}'s key", out.name),
        kind: "key".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    Ok(out)
}

/// Which agent a bearer token belongs to, if any live one.
pub fn by_token(keys: &dyn KeyStore, token: &str) -> Option<Agent> {
    let root = RootKey::load(keys).ok()?;
    list()
        .into_iter()
        .filter(|a| !a.revoked && a.expires > store::now())
        .find(|a| token_of(&root, a) == token)
}

/// Whether the key `a` was read as is still live now: not revoked or expired since (a call that waited for the owner
/// is checked again before it runs).
pub fn still_live(a: &Agent) -> bool {
    list().iter().any(|k| k.index == a.index && k.salt == a.salt && !k.revoked && k.expires > store::now())
}

/// Whether a call needs the owner's approval. An amount that isn't a sum of money (negative, not a number) is one
/// the node can't read, and asks like an unknown one.
pub fn needs_approval(agent: &Agent, amount_usd: Option<f64>, pays: bool) -> bool {
    let policy = ApprovalPolicy { threshold: UsdCents((agent.approval_usd * 100.0).round() as u64) };
    let amount = amount_usd.filter(|d| d.is_finite() && *d >= 0.0).map(|d| UsdCents((d * 100.0).round() as u64));
    let action = if pays || amount_usd.is_some() { Action::Payment { amount } } else { Action::NoPayment };
    policy.needs_approval(action)
}

#[derive(Clone, Debug, Serialize)]
pub struct Pending {
    pub id: String,
    pub agent: String,
    /// Which key asked: a revoked key's waiting calls are declined with it.
    pub agent_index: u32,
    pub site: String,
    pub what: String,
    pub amount_usd: Option<f64>,
    pub threshold_usd: f64,
    pub asked_at: u64,
    pub expires_at: u64,
    /// The route the call runs, as it was when the owner was asked: the record that runs if they approve.
    pub route_id: String,
    /// The request it makes: its method and address, with the caller's values as their names.
    pub call: String,
    /// The values the agent gave, a secret's as `(secret)` unless it names a vault login.
    pub inputs: std::collections::BTreeMap<String, String>,
    pub write: bool,
}

impl Pending {
    fn shown(a: &Agent, route_id: &str, inputs: &HashMap<String, String>, secret: impl Fn(&str) -> bool, amount_usd: Option<f64>) -> Self {
        let inputs = inputs
            .iter()
            .map(|(k, v)| (k.clone(), if secret(k) && crate::vault::Ref::parse(v).is_none() { "(secret)".to_string() } else { v.clone() }))
            .collect();
        Pending {
            id: format!("{}-{}-{}", a.index, store::now(), route_id.chars().take(8).collect::<String>()),
            agent: a.name.clone(),
            agent_index: a.index,
            site: String::new(),
            what: String::new(),
            amount_usd,
            threshold_usd: a.approval_usd,
            asked_at: store::now(),
            expires_at: 0,
            route_id: route_id.to_string(),
            call: String::new(),
            inputs,
            write: false,
        }
    }

    /// A call of this node's route `r`.
    pub fn of_route(a: &Agent, r: &store::Route, inputs: &HashMap<String, String>, amount_usd: Option<f64>) -> Self {
        let secret = |k: &str| r.inputs.iter().any(|i| i.name == k && i.secret);
        let call = format!("{} {}{}", r.method, r.site, r.path);
        Pending { site: r.site.clone(), what: r.what.clone(), call, write: r.write, ..Self::shown(a, &r.id, inputs, secret, amount_usd) }
    }

    /// A call of another contributor's route, by its entry: its body is fetched and paid for, then run on this node.
    /// What its lister wrote about it isn't the node's word, so the owner is shown the entry.
    pub fn of_entry(a: &Agent, entry: &str, inputs: &HashMap<String, String>, amount_usd: Option<f64>) -> Self {
        let what = format!("another contributor's route (entry {})", entry.chars().take(12).collect::<String>());
        Pending { site: "another contributor".into(), what, call: format!("fetch entry {entry}'s route, pay its fee and run it here"), write: true, ..Self::shown(a, entry, inputs, |_| true, amount_usd) }
    }
}

#[derive(Default)]
pub struct Approvals {
    waiting: Mutex<HashMap<String, (Pending, oneshot::Sender<bool>)>>,
}

impl Approvals {
    pub fn list(&self) -> Vec<Pending> {
        let mut v: Vec<Pending> = self.waiting.lock().unwrap().values().map(|(p, _)| p.clone()).collect();
        v.sort_by_key(|p| p.asked_at);
        v
    }

    /// Waits for the owner's answer; five minutes without one declines.
    pub async fn ask(&self, mut p: Pending) -> bool {
        let (tx, rx) = oneshot::channel();
        p.expires_at = store::now() + 300;
        let id = p.id.clone();
        self.waiting.lock().unwrap().insert(id.clone(), (p.clone(), tx));
        let answer = tokio::time::timeout(Duration::from_secs(300), rx).await.ok().and_then(Result::ok).unwrap_or(false);
        self.waiting.lock().unwrap().remove(&id);
        store::log_activity(&Activity {
            at: store::now(),
            who: p.agent.clone(),
            site: p.site.clone(),
            what: p.what.clone(),
            kind: "approval".into(),
            result: if answer { "done" } else { "declined" }.into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(match p.amount_usd {
                Some(a) => format!("${a:.2} against a ${:.2} threshold", p.threshold_usd),
                None => "amount unknown".into(),
            }),
        });
        answer
    }

    pub fn decide(&self, id: &str, approve: bool) -> Result<(), String> {
        let (_, tx) = self.waiting.lock().unwrap().remove(id).ok_or("that request is no longer waiting")?;
        let _ = tx.send(approve);
        Ok(())
    }

    /// Declines every call key `index` has waiting: a revoked key's calls never run.
    pub fn decline_for(&self, index: u32) {
        let mut waiting = self.waiting.lock().unwrap();
        let ids: Vec<String> = waiting.iter().filter(|(_, (p, _))| p.agent_index == index).map(|(id, _)| id.clone()).collect();
        for id in ids {
            if let Some((_, tx)) = waiting.remove(&id) {
                let _ = tx.send(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> unbrowse_core::MemoryStore {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        keys
    }

    fn token(keys: &dyn KeyStore, a: &Agent) -> String {
        token_of(&RootKey::load(keys).unwrap(), a)
    }

    /// A revoked key's token never passes again, even once its index is handed out a second time (its record lost).
    #[test]
    fn a_revoked_token_never_comes_back_when_its_index_is_reused() {
        let home = store::scratch_home("agents-reuse");
        let keys = keys();
        let (a, setup) = create(&keys, "first", 1.0, 30, 5.0, 7788).unwrap();
        let old = token(&keys, &a);
        assert!(setup.contains(&old));
        assert_eq!(by_token(&keys, &old).map(|x| x.index), Some(a.index));
        revoke(a.index).unwrap();
        assert!(by_token(&keys, &old).is_none());
        std::fs::remove_file(home.join("agents.json")).unwrap();
        let (b, _) = create(&keys, "second", 1.0, 30, 5.0, 7788).unwrap();
        assert_eq!(b.index, a.index, "the index is handed out again");
        assert!(by_token(&keys, &old).is_none(), "the revoked token still opens nothing");
        assert_eq!(by_token(&keys, &token(&keys, &b)).map(|x| x.name), Some("second".into()));
        // A key from before salts keeps its token.
        let legacy = Agent { salt: None, ..b.clone() };
        assert_eq!(token(&keys, &legacy), RootKey::load(&keys).unwrap().agent(b.index).api_token());
    }

    #[test]
    fn an_agents_file_that_doesnt_read_lets_no_one_in_and_takes_no_new_key() {
        let home = store::scratch_home("agents-unreadable");
        let keys = keys();
        let (a, _) = create(&keys, "first", 1.0, 30, 5.0, 7788).unwrap();
        std::fs::write(home.join("agents.json"), "{").unwrap();
        assert!(by_token(&keys, &token(&keys, &a)).is_none());
        assert!(create(&keys, "second", 1.0, 30, 5.0, 7788).is_err(), "never numbered from an empty list and saved over it");
        assert!(revoke(a.index).is_err());
    }

    #[test]
    fn a_revoke_reaches_every_key_made_under_its_index() {
        let home = store::scratch_home("agents-dup");
        let keys = keys();
        let (a, _) = create(&keys, "first", 1.0, 30, 5.0, 7788).unwrap();
        let twin = Agent { name: "twin".into(), salt: Some("00".into()), ..a.clone() };
        store::write_json(&home.join("agents.json"), &vec![a.clone(), twin.clone()]).unwrap();
        revoke(a.index).unwrap();
        assert!(by_token(&keys, &token(&keys, &a)).is_none() && by_token(&keys, &token(&keys, &twin)).is_none());
        assert!(!still_live(&a));
    }

    /// An amount that isn't a sum of money is one the node can't read: it asks, like an unknown one.
    #[test]
    fn an_amount_that_isnt_money_asks_the_owner() {
        let a = Agent { index: 0, name: "a".into(), address: String::new(), cap_unb: 1.0, expires: u64::MAX, approval_usd: 25.0, created: 0, revoked: false, tx: None, salt: None };
        assert!(needs_approval(&a, Some(-1.0), true));
        assert!(needs_approval(&a, Some(f64::NAN), false));
        assert!(needs_approval(&a, Some(1000.0), true));
        assert!(!needs_approval(&a, Some(0.0), true));
        assert!(needs_approval(&a, None, true));
        assert!(!needs_approval(&a, None, false));
    }

    #[tokio::test]
    async fn a_revoked_keys_waiting_calls_are_declined() {
        store::scratch_home("agents-approvals");
        let approvals = std::sync::Arc::new(Approvals::default());
        let a = Agent { index: 3, name: "a".into(), address: String::new(), cap_unb: 1.0, expires: u64::MAX, approval_usd: 1.0, created: 0, revoked: false, tx: None, salt: None };
        let route: store::Route = serde_json::from_value(serde_json::json!({
            "id": "r1", "site": "shop.example", "what": "buy", "method": "POST", "path": "/api/cart", "root": "https://shop.example/",
            "inputs": [{ "name": "qty", "secret": false, "default": null }, { "name": "pw", "secret": true, "default": null }],
            "steps": 1, "browser_assisted": false, "write": true, "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
        }))
        .unwrap();
        let given = HashMap::from([("qty".to_string(), "3".to_string()), ("pw".to_string(), "hunter2".to_string())]);
        let p = Pending::of_route(&a, &route, &given, Some(50.0));
        assert_eq!((p.route_id.as_str(), p.call.as_str(), p.write), ("r1", "POST shop.example/api/cart", true));
        assert_eq!(p.inputs["qty"], "3");
        assert_eq!(p.inputs["pw"], "(secret)", "the owner sees a secret's name, never its value");
        let asked = {
            let approvals = approvals.clone();
            tokio::spawn(async move { approvals.ask(p).await })
        };
        while approvals.list().is_empty() {
            tokio::task::yield_now().await;
        }
        approvals.decline_for(3);
        assert!(!asked.await.unwrap());
    }
}
