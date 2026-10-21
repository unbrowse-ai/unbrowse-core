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
}

fn path() -> std::path::PathBuf {
    store::home().join("agents.json")
}

pub fn list() -> Vec<Agent> {
    store::read_json(&path())
}

fn save(all: &[Agent]) -> Result<(), String> {
    store::write_json(&path(), &all)
}

/// Creates the next agent key and returns it with its one-time setup string.
pub fn create(keys: &dyn KeyStore, name: &str, cap_unb: f64, days: u64, approval_usd: f64, port: u16) -> Result<(Agent, String), String> {
    if name.trim().is_empty() {
        return Err("give the agent a name".into());
    }
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    let mut all = list();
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
    };
    all.push(agent.clone());
    save(&all)?;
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
    let token = key.api_token();
    let setup = format!(
        "# Claude Code (MCP):\nclaude mcp add --transport http unbrowse http://127.0.0.1:{port}/mcp --header \"Authorization: Bearer {token}\"\n\n# Any other agent, or the unb CLI:\nexport UNBROWSE_NODE=http://127.0.0.1:{port}\nexport UNBROWSE_AGENT_TOKEN={token}"
    );
    Ok((agent, setup))
}

pub fn set_tx(index: u32, tx: &str) {
    let mut all = list();
    if let Some(a) = all.iter_mut().find(|a| a.index == index) {
        a.tx = Some(tx.to_string());
        let _ = save(&all);
    }
}

pub fn revoke(index: u32) -> Result<Agent, String> {
    let mut all = list();
    let a = all.iter_mut().find(|a| a.index == index).ok_or("no such agent")?;
    a.revoked = true;
    let out = a.clone();
    save(&all)?;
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
        .find(|a| root.agent(a.index).api_token() == token)
}

pub fn needs_approval(agent: &Agent, amount_usd: Option<f64>, pays: bool) -> bool {
    let policy = ApprovalPolicy { threshold: UsdCents((agent.approval_usd * 100.0).round() as u64) };
    let action = if pays { Action::Payment { amount: amount_usd.map(|d| UsdCents((d * 100.0).round() as u64)) } } else { Action::NoPayment };
    policy.needs_approval(action)
}

#[derive(Clone, Debug, Serialize)]
pub struct Pending {
    pub id: String,
    pub agent: String,
    pub site: String,
    pub what: String,
    pub amount_usd: Option<f64>,
    pub threshold_usd: f64,
    pub asked_at: u64,
    pub expires_at: u64,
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
}
