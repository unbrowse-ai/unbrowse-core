//! The node itself: what it holds (`Node`), the root key it signs with and where that key lives, and the owner's
//! standing choices every part reads (the terms, the peer network). Starting it is `serve`; what it does on its own
//! once started is `background`; what it does on the chain for the owner and for itself is `market`.

pub(crate) mod background;
pub(crate) mod market;
pub(crate) mod serve;

use std::sync::Arc;

use serde::Serialize;
use unbrowse_core::{load_or_create, FileStore, KeyStore, KeychainStore};

use crate::sync::Shared;
use crate::{api, chain, learn, link, share, store, vault};

/// Dev builds keep their key under a separate Keychain item, so testing never touches a
/// real identity.
pub(crate) const DEV: bool = cfg!(debug_assertions);

pub(crate) const KEYCHAIN_SERVICE: &str = if DEV { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };

pub(crate) const KEYCHAIN_ACCOUNT: &str = "root-key";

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

pub(crate) fn open_identity(store: &dyn KeyStore) -> Result<IdentityView, String> {
    let id = load_or_create(store).map_err(|e| e.to_string())?;
    link::set_node(&id.address.to_checksum());
    Ok(IdentityView { address: id.address.to_checksum(), created: id.created })
}

/// Where the root key lives: the system's keystore in a release build. A dev build's key is the devnet's test
/// identity, kept in a file only this user can read: the Keychain asks for the login password again after every
/// rebuild of a dev binary, and the first read moves the old Keychain item into the file so the identity stays the
/// same. A Linux machine with no desktop session has no Secret Service to keep the key, so it is kept the same way;
/// once that file exists it is the key, so the identity never moves between the two.
pub(crate) fn root_store() -> Result<Box<dyn KeyStore + Send + Sync>, String> {
    let keychain = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
    if root_in_file() {
        let file = if DEV { store::home().join("devnet").join("root.key") } else { store::home().join("root.key") };
        let migrate = takes_keychain_key(&store::home(), &store::user_home()).then_some(keychain);
        return Ok(Box::new(FileStore::new(file, migrate)));
    }
    Ok(Box::new(keychain))
}

/// Whether a file-kept root key starts from the Keychain's: only in the owner's own data folder. The Keychain item is
/// one per user, not per folder, so a node run in a scratch folder (`UNBROWSE_HOME`) that took it would be the owner's
/// node under a second folder: one identity, two peer keys. It makes a key of its own instead.
pub(crate) fn takes_keychain_key(home: &std::path::Path, user_home: &std::path::Path) -> bool {
    home == user_home.join(".unbrowse")
}

/// Whether the node keeps its root key in a file rather than the system's keystore: a dev build, or a Linux machine
/// with no Secret Service to keep it (and, once that file exists, always there).
pub(crate) fn root_in_file() -> bool {
    // Decided once a run: on Linux the answer reads the keystore, and the vault asks on every sign-in. A file is used
    // when one is already there, or when the keystore can't round-trip a secret (it corrupts the key, or is absent) --
    // otherwise the node would write a root key it can never read back, with no way to notice or recover.
    static IN_FILE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IN_FILE.get_or_init(|| DEV || (cfg!(target_os = "linux") && (store::home().join("root.key").exists() || !KeychainStore::reliable(KEYCHAIN_SERVICE))))
}

/// Where the vault keeps logins' secrets: beside the root key (`vault::Keep`). Sealing needs the root key; the
/// system's keystore doesn't, so a node still waiting on the Keychain can keep a login there.
pub fn vault_keep(keys: Result<&dyn KeyStore, String>) -> Result<vault::Keep, String> {
    if root_in_file() {
        return vault::Keep::sealed(DEV, keys?, &store::home());
    }
    Ok(vault::Keep::keychain(DEV))
}

/// The vault's store for a command run from a shell: the root key read as the node reads it, made if this is the
/// node's first run, so a headless machine can import before the node has ever started.
pub(crate) fn cli_vault_keep() -> Result<vault::Keep, String> {
    let keys = root_store()?;
    if root_in_file() {
        open_identity(keys.as_ref())?;
    }
    vault_keep(Ok(keys.as_ref()))
}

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

impl Node {
    /// Whether the root key can be read without a prompt. Everything that signs or checks a token waits for this.
    pub fn unlocked(&self) -> bool {
        matches!(*self.identity.reading(), Some(Ok(_)))
    }

    /// The key store, once reading it can't stop on a dialog.
    pub fn key(&self) -> Result<&(dyn KeyStore + Send + Sync), String> {
        if self.unlocked() { Ok(self.keys.as_ref()) } else { Err(WAITING_FOR_KEY.into()) }
    }
}

/// The version of the repository's TERMS.md and PRIVACY.md. Raising it asks every owner to accept again.
pub const TERMS_VERSION: &str = "2026-10-29";

/// Whether the owner acknowledged the current terms. It records what the owner was shown; joining the network is
/// decided by `network_on`.
pub fn terms_accepted() -> bool {
    store::load_settings().terms_accepted.as_deref() == Some(TERMS_VERSION)
}

/// Whether the node joins the peer network: on unless the owner opted out.
pub fn network_on() -> bool {
    store::load_settings().peer_network
}

/// Nodes for tests: under `keys`, named `name`, answering on `api_port`, with a chain, events and bodies of their
/// own, as `serve` makes one.
#[cfg(test)]
impl Node {
    /// One whose identity is read from `keys` (made if new), so unlocked.
    pub(crate) fn for_test(keys: unbrowse_core::MemoryStore, name: &str, api_port: u16) -> Node {
        let id = load_or_create(&keys).unwrap();
        let identity = Some(Ok(IdentityView { address: id.address.to_checksum(), created: true }));
        Node { identity: std::sync::RwLock::new(identity), ..Node::locked_for_test(keys, name, api_port) }
    }

    /// One still waiting for its key, as a node is while the Keychain asks.
    pub(crate) fn locked_for_test(keys: unbrowse_core::MemoryStore, name: &str, api_port: u16) -> Node {
        Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(None),
            info: NodeInfo { name: name.into(), version: "test".into(), api_port, dev: true },
            walks: learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: share::Share::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's folder takes over the Keychain's root key, so a dev build keeps the owner's identity; a scratch
    /// folder makes its own, so it never runs as the owner's node.
    #[test]
    fn only_the_owners_folder_takes_the_keychains_key() {
        let user = std::path::Path::new("/Users/someone");
        assert!(takes_keychain_key(&user.join(".unbrowse"), user));
        assert!(!takes_keychain_key(std::path::Path::new("/tmp/scratch-node"), user));
        assert!(!takes_keychain_key(&user.join(".unbrowse-b"), user));
    }
}
