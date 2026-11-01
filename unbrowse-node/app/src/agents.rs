//! Agent keys (PRD US-004, FR-2).
//!
//! Each agent gets its own key, derived from the root key by index, so nothing secret is stored: `agents.json` keeps
//! only the name, the limits and the index. The agent receives a setup string once (the node's address and its API
//! token, itself derived from the agent key) and authenticates every request with it.
//!
//! No call waits for the owner: what a key may spend is bounded by its cap, and what the node pays for one fetch by
//! the owner's maximum (`Settings::max_fetch_usdc`), both checked before anything is paid.

use serde::{Deserialize, Serialize};
use unbrowse_core::{KeyStore, RootKey};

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
    pub created: u64,
    pub revoked: bool,
    /// The authorisation transaction on the chain, once made.
    #[serde(default)]
    pub tx: Option<String>,
    /// Drawn fresh for this key and part of its token: a key made again under the same index never shares a token
    /// with one made before it. None for a key made before salts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salt: Option<String>,
    /// Made by the node itself (`ensure_first`), not by the owner: the node renews its expiry (`keep_granted`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

/// The first agent key's name, made by the node itself on its first run (`ensure_first`).
pub const FIRST: &str = "Your agents";
/// What a key the node makes for itself may spend, in USDC a voucher epoch, and how long it lasts before the node renews
/// it: the window's own defaults for a new key. What the node pays for one fetch is still bounded by `max_fetch_usdc`.
pub const AUTO_CAP_USDC: f64 = 100.0;
pub const AUTO_DAYS: u64 = 30;
/// A key's grant is renewed when it has less than this left.
pub const RENEW_BEFORE_SECS: u64 = 7 * 86_400;

fn path() -> std::path::PathBuf {
    store::home().join("agents.json")
}

/// The agents, for checking a token: a file that doesn't read lets no one in.
pub fn list() -> Vec<Agent> {
    store::read_json(&path(), &unbrowse_files::AGENTS)
}

/// The agents, for changing them: a file that is there and doesn't read is an error, never an empty list a new key
/// would be numbered from and saved over.
fn list_strict() -> Result<Vec<Agent>, String> {
    store::read_json_strict(&path(), &unbrowse_files::AGENTS)
}

fn save(all: &[Agent]) -> Result<(), String> {
    store::write_json(&path(), &unbrowse_files::AGENTS, all)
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
pub fn create(keys: &dyn KeyStore, name: &str, cap_unb: f64, days: u64, port: u16) -> Result<(Agent, String), String> {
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
        created: store::now(),
        revoked: false,
        tx: None,
        salt: Some(hex::encode(salt)),
        auto: false,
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
        note: Some(format!("cap {cap_unb} USDC a day")),
    });
    let token = token_of(&root, &agent);
    let setup = format!(
        "# Claude Code (MCP):\nclaude mcp add --transport http unbrowse http://127.0.0.1:{port}/mcp --header \"Authorization: Bearer {token}\"\n\n# Any other agent, or the unb CLI:\nexport UNBROWSE_NODE=http://127.0.0.1:{port}\nexport UNBROWSE_AGENT_TOKEN={token}"
    );
    Ok((agent, setup))
}

/// On the node's first run, its first agent key, so `unb connect`, the MCP server and the SDK work at once, with no key
/// for the owner to make (R1.20, R1.35). It is local: nothing is written to the chain, and a node that never signs in
/// never grants it there. Made only when no key was ever made: a node whose owner revoked every key gets none back.
pub fn ensure_first(keys: &dyn KeyStore, port: u16) -> Result<Option<Agent>, String> {
    if !list_strict()?.is_empty() {
        return Ok(None);
    }
    let (agent, _) = create(keys, FIRST, AUTO_CAP_USDC, AUTO_DAYS, port)?;
    let _held = Held::take()?;
    let mut all = list_strict()?;
    if let Some(a) = all.iter_mut().find(|a| a.index == agent.index) {
        a.auto = true;
    }
    save(&all)?;
    Ok(Some(Agent { auto: true, ..agent }))
}

/// What `keep_granted` does for each live key, given its grant as the chain has it (`chain`, `(cap, expiry)` in USDC and
/// unix seconds, `None` where it has none): the key, the expiry it now has (a key the node made itself is renewed
/// before it runs out), and whether that grant must be written to the chain (it has none, or a lower cap or an
/// earlier expiry). A key past its expiry that the node didn't make is left to lapse.
pub fn to_grant(all: &[Agent], chain: &dyn Fn(&Agent) -> Option<(f64, u64)>, now: u64) -> Vec<(Agent, u64, bool)> {
    let mut out = Vec::new();
    for a in all.iter().filter(|a| !a.revoked) {
        let expires = if a.auto && a.expires < now + RENEW_BEFORE_SECS { now + AUTO_DAYS * 86_400 } else { a.expires };
        if expires <= now {
            continue;
        }
        let write = match chain(a) {
            None => true,
            Some((cap, exp)) => cap + 1e-9 < a.cap_unb || (exp != 0 && exp < expires),
        };
        if write || expires != a.expires {
            out.push((a.clone(), expires, write));
        }
    }
    out
}

/// Keeps the agents' spending keys current (R1.20), never shown and never asked about: a key the node made itself is
/// renewed here before it runs out, and once the owner has signed in, every live key's cap and expiry are granted on
/// the chain (`authorizeAgent`) where the chain has none or an older one. A local node writes nothing to the chain.
pub async fn keep_granted(node: &std::sync::Arc<crate::Node>) {
    let Ok(keys) = node.key() else { return };
    let online = crate::link::signed_in(node).is_some() && node.chain.deployed().is_ok();
    let all = list();
    let mut grants = std::collections::HashMap::new();
    if online {
        for a in all.iter().filter(|a| !a.revoked) {
            match crate::chain::agent_grant(&node.chain, keys, a.index).await {
                Ok(g) => {
                    grants.insert(a.index, g);
                }
                // A chain that didn't answer: this key is looked at again on the next pass.
                Err(_) => {
                    grants.insert(a.index, Some((f64::MAX, 0)));
                }
            }
        }
    }
    let chain = |a: &Agent| if online { grants.get(&a.index).copied().flatten() } else { Some((a.cap_unb, 0)) };
    for (a, expires, write) in to_grant(&all, &chain, store::now()) {
        if expires != a.expires {
            set_expiry(a.index, expires);
        }
        if online && write {
            match crate::chain::authorize(&node.chain, keys, a.index, a.cap_unb, expires).await {
                Ok(tx) => set_tx(a.index, &tx),
                Err(e) => eprintln!("agent keys: granting {}'s on the chain: {e}", a.name),
            }
        }
    }
}

fn set_expiry(index: u32, expires: u64) {
    let Ok(_held) = Held::take() else { return };
    let Ok(mut all) = list_strict() else { return };
    for a in all.iter_mut().filter(|a| a.index == index && !a.revoked) {
        a.expires = expires;
    }
    let _ = save(&all);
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

    /// A node's first run makes its first agent key itself, with no chain write, and never again once any key was made:
    /// a node whose owner revoked every key gets none back.
    #[test]
    fn the_first_run_makes_the_first_agent_key_once() {
        let _home = store::scratch_home("agents-first");
        let keys = keys();
        let a = ensure_first(&keys, 7788).unwrap().expect("the first key");
        assert_eq!((a.index, a.auto, a.tx.clone(), a.name.as_str()), (0, true, None, FIRST), "agent 0, the node's own, nothing on the chain");
        assert!(by_token(&keys, &token(&keys, &a)).is_some(), "its token opens the API at once");
        assert!(ensure_first(&keys, 7788).unwrap().is_none(), "made once");
        revoke(0).unwrap();
        assert!(ensure_first(&keys, 7788).unwrap().is_none(), "a revoked first key isn't made again");
    }

    /// Which grants are written: a local node renews its own key's expiry and writes nothing; signed in, every live
    /// key the chain has no grant for, or an older one, is granted, and one the owner let lapse is left.
    #[test]
    fn grants_are_written_where_the_chain_lacks_them_and_the_nodes_own_key_is_renewed() {
        let now = 1_000_000;
        let day = 86_400;
        let mine = Agent { index: 0, name: "mine".into(), address: String::new(), cap_unb: 100.0, expires: now + 2 * day, created: 0, revoked: false, tx: None, salt: None, auto: true };
        let theirs = Agent { index: 1, name: "theirs".into(), expires: now + 20 * day, auto: false, ..mine.clone() };
        let lapsed = Agent { index: 2, name: "lapsed".into(), expires: now - 1, auto: false, ..mine.clone() };
        let gone = Agent { index: 3, name: "gone".into(), revoked: true, ..theirs.clone() };
        let all = [mine.clone(), theirs.clone(), lapsed, gone];

        // Local: the chain is the record itself, so nothing is written; the node's own key is renewed.
        let local = |a: &Agent| Some((a.cap_unb, 0));
        let out = to_grant(&all, &local, now);
        assert_eq!(out.iter().map(|(a, e, w)| (a.index, *e, *w)).collect::<Vec<_>>(), [(0, now + AUTO_DAYS * day, false)]);

        // Signed in, the chain holding no grant: both live keys are granted, at the expiry each has here.
        let none = |_: &Agent| None;
        let out = to_grant(&all, &none, now);
        assert_eq!(out.iter().map(|(a, e, w)| (a.index, *e, *w)).collect::<Vec<_>>(), [(0, now + AUTO_DAYS * day, true), (1, now + 20 * day, true)]);

        // The chain current: nothing to write but the renewal, which the chain then lacks.
        let current = |a: &Agent| Some((a.cap_unb, a.expires));
        let out = to_grant(&[theirs.clone()], &current, now);
        assert!(out.is_empty(), "the owner's key is current");
        let lower = |a: &Agent| Some((a.cap_unb / 2.0, a.expires));
        assert_eq!(to_grant(&[theirs], &lower, now).len(), 1, "a lower cap on the chain is raised");
    }

    /// A revoked key's token never passes again, even once its index is handed out a second time (its record lost).
    #[test]
    fn a_revoked_token_never_comes_back_when_its_index_is_reused() {
        let home = store::scratch_home("agents-reuse");
        let keys = keys();
        let (a, setup) = create(&keys, "first", 1.0, 30, 7788).unwrap();
        let old = token(&keys, &a);
        assert!(setup.contains(&old));
        assert_eq!(by_token(&keys, &old).map(|x| x.index), Some(a.index));
        revoke(a.index).unwrap();
        assert!(by_token(&keys, &old).is_none());
        std::fs::remove_file(home.join("agents.json")).unwrap();
        let (b, _) = create(&keys, "second", 1.0, 30, 7788).unwrap();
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
        let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
        std::fs::write(home.join("agents.json"), "{").unwrap();
        assert!(by_token(&keys, &token(&keys, &a)).is_none());
        assert!(create(&keys, "second", 1.0, 30, 7788).is_err(), "never numbered from an empty list and saved over it");
        assert!(revoke(a.index).is_err());
    }

    #[test]
    fn a_revoke_reaches_every_key_made_under_its_index() {
        let home = store::scratch_home("agents-dup");
        let keys = keys();
        let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
        let twin = Agent { name: "twin".into(), salt: Some("00".into()), ..a.clone() };
        store::write_json(&home.join("agents.json"), &unbrowse_files::AGENTS, &vec![a.clone(), twin.clone()]).unwrap();
        revoke(a.index).unwrap();
        assert!(by_token(&keys, &token(&keys, &a)).is_none() && by_token(&keys, &token(&keys, &twin)).is_none());
    }

    /// A key made when keys carried an approval threshold still opens the node: the threshold is read past, and the
    /// key's cap, expiry and revocation hold as before.
    #[test]
    fn an_agents_file_from_before_still_reads() {
        let home = store::scratch_home("agents-old");
        let keys = keys();
        let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
        let mut old = serde_json::to_value(vec![a.clone()]).unwrap();
        old[0]["approval_usd"] = serde_json::json!(5.0);
        std::fs::write(home.join("agents.json"), old.to_string()).unwrap();
        let read = by_token(&keys, &token(&keys, &a)).expect("the old key still opens the node");
        assert_eq!((read.index, read.cap_unb, read.expires), (a.index, a.cap_unb, a.expires));
        let (b, _) = create(&keys, "second", 1.0, 30, 7788).unwrap();
        assert_eq!(b.index, a.index + 1, "a new key is numbered after the old one");
        assert!(!std::fs::read_to_string(home.join("agents.json")).unwrap().contains("approval_usd"), "the threshold is no longer written");
        revoke(a.index).unwrap();
        assert!(by_token(&keys, &token(&keys, &a)).is_none());
    }
}
