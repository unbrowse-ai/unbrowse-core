//! The node itself: what it holds for the window and for agents, and what it says about itself.

use std::sync::Arc;

use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::sync::Shared;
use crate::{api, chain, learn, share, terms};

/// What the window may know about the identity: public values only.
#[derive(Clone, Serialize)]
pub(crate) struct IdentityView {
    pub(crate) address: String,
    pub(crate) created: bool,
}

#[derive(Clone, Serialize)]
pub(crate) struct NodeInfo {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) api_port: u16,
    pub(crate) dev: bool,
}

/// The node: everything the core holds for the window and for agents. Key material stays behind `keys`.
pub struct Node {
    pub(crate) keys: Box<dyn KeyStore + Send + Sync>,
    /// The owner's identity, once the Keychain has handed over the root key. `None` while macOS is still asking
    /// whether this build may read it: the window and the agent API run meanwhile and say what they're waiting on.
    pub(crate) identity: std::sync::RwLock<Option<Result<IdentityView, String>>>,
    pub(crate) info: NodeInfo,
    pub(crate) walks: learn::Walks,
    pub(crate) chain: chain::Chain,
    /// Why the chain isn't up, if it isn't.
    pub(crate) chain_error: std::sync::Mutex<Option<String>>,
    pub(crate) events: api::Events,
    /// The peer network, once the node has joined it.
    pub(crate) net: std::sync::OnceLock<unbrowse_net::Net>,
    /// Other nodes' bodies: which providers and entries this node sets aside, and the listings it checked.
    pub(crate) share: share::Share,
}

pub(crate) type St<'a> = &'a Arc<Node>;

/// The machine's name: the Mac's local host name, else what the system calls it.
pub(crate) fn host_name() -> String {
    let named = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let mac = cfg!(target_os = "macos").then(|| std::process::Command::new("scutil").args(["--get", "LocalHostName"]).output().ok()).flatten();
    mac.and_then(|o| String::from_utf8(o.stdout).ok()).and_then(named)
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().and_then(named))
        .or_else(|| std::env::var("COMPUTERNAME").ok().and_then(named))
        .or_else(|| std::env::var("HOSTNAME").ok().and_then(named))
        .unwrap_or_else(|| "this-node".into())
        .to_lowercase()
}

pub(crate) fn identity(node: St) -> Result<IdentityView, String> {
    node.identity.reading().clone().unwrap_or_else(|| Err(WAITING_FOR_KEY.into()))
}

pub const WAITING_FOR_KEY: &str = "Waiting for Keychain access: allow Unbrowse in the macOS dialog.";

/// Why the root key can't be used, from what reading it came to: only a read still under way is waiting on a dialog. One
/// that failed has none to allow, and says what failed.
fn why_locked(read: &Option<Result<IdentityView, String>>) -> String {
    match read {
        Some(Err(e)) => format!("The root key couldn't be read ({e}); the node tries again by itself."),
        _ => WAITING_FOR_KEY.into(),
    }
}

impl Node {
    /// Whether the root key can be read without a prompt. Everything that signs or checks a token waits for this.
    pub fn unlocked(&self) -> bool {
        matches!(*self.identity.reading(), Some(Ok(_)))
    }

    /// The peer network, while the node is on it. `net` stays set once it has joined, and a restart that couldn't go
    /// through leaves it set and stopped: nothing asked of a stopped network says anything about the peers it reached.
    pub fn peers(&self) -> Option<&unbrowse_net::Net> {
        self.net.get().filter(|n| !n.stopped())
    }

    /// The key store, once reading it can't stop on a dialog.
    pub fn key(&self) -> Result<&(dyn KeyStore + Send + Sync), String> {
        if self.unlocked() { Ok(self.keys.as_ref()) } else { Err(self.locked_because()) }
    }

    /// Why the key can't be used yet.
    pub fn locked_because(&self) -> String {
        why_locked(&self.identity.reading())
    }
}

/// What the node answers about itself. `terms_version` is what the windows compare the owner's acknowledgement with, so
/// neither keeps a copy of it.
#[derive(Serialize)]
pub(crate) struct NodeAnswer {
    #[serde(flatten)]
    pub(crate) info: NodeInfo,
    pub(crate) terms_version: &'static str,
}

pub(crate) fn node_info(node: St) -> NodeAnswer {
    NodeAnswer { info: node.info.clone(), terms_version: terms::TERMS_VERSION }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a read still under way waits on a dialog. One that failed has no dialog to allow, and agents told to allow one
    /// wait for good.
    #[test]
    fn a_key_that_failed_to_open_never_says_to_allow_a_dialog() {
        assert_eq!(why_locked(&None), WAITING_FOR_KEY);
        let failed = why_locked(&Some(Err("the keyring isn't up".into())));
        assert!(failed.contains("the keyring isn't up") && !failed.contains("dialog"), "{failed}");
    }
}
