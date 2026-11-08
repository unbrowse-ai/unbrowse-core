//! The owner's wallet, linked to this node, if they link one. Linking is optional: the node's own root key is an Arc
//! wallet (secp256k1, the same kind of key as any EVM wallet's), and a node joins the network on it (spec §86).
//!
//! A node is on the network from the first time it runs with the peer network on (`on_network_since`), with no
//! sign-in: it registers its ERC-8004 identity from its own wallet as it joins (`peers::start_serving`), grants its
//! agents' capped spending keys on the chain and keeps them renewed (`agents::keep_granted`), and lists the routes it
//! learns from then on by default, after showing which (`autolist`). A node the owner keeps off the network is local:
//! it learns and calls its owner's routes and nothing leaves the machine, whenever it went off: having joined once
//! is a date, not a standing, and what sends goes by `on_network` (on now), never `on_network_since`. It still claims
//! what its agents already paid for (docs/NETWORK.md §10). A route learned while the node was local stays on the node
//! for good (R2.8).
//!
//! Linking a wallet adds that wallet; it is never needed to join. The owner signs one message naming this node's key
//! and a nonce only this node made, with Privy on the website (email or Google, an embedded wallet; the window's page
//! is served from a scheme Privy can't trust) or with any wallet of their own (`link_message`, `link_wallet`): the
//! message is EIP-191, so any wallet on any chain signs it. The node keeps the signature, never a key. A linked wallet
//! is where withdrawals go, and its deposit can pay for several nodes (`owner_nodes`).
//!
//! There is no sponsor and no faucet (spec §76): every write is paid by the node's own key, in USDC on Arc, which is
//! also Arc's gas. A node that only earns needs a few cents of USDC once, for its identity registration (`funding`
//! says how much and where to send it). Its listings need no gas: they are signed and travel between nodes, and a
//! payer's claim shows them on chain.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use alloy::primitives::{Address, Signature};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{store};
use crate::node::St;
use crate::sync::{Locked, Shared};

/// How long a sign-in in the browser is waited for.
const WAIT: Duration = Duration::from_secs(15 * 60);
/// Woken when the owner signs in, so what waits for a sign-in (joining the peer network) goes on at once.
pub static SIGNED_IN: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The websites, in the order tried: each serves the sign-in page and the short-lived relay it hands the signature back
/// through, and takes the node's events. UNBROWSE_SITE at run time puts one first, then the one the build names
/// (`build_config::site`), then the public sites.
pub fn sites() -> Vec<String> {
    sites_from(std::env::var("UNBROWSE_SITE").ok().as_deref(), crate::build_config::site())
}

fn sites_from(env: Option<&str>, built: Option<&str>) -> Vec<String> {
    let mut all: Vec<String> = env.into_iter().chain(built).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    all.extend(["https://unbrowse.ai".to_string(), "https://unbrowse.si".to_string()]);
    all.iter_mut().for_each(|s| *s = s.trim_end_matches('/').to_string());
    let mut seen = std::collections::HashSet::new();
    all.retain(|s| seen.insert(s.clone()));
    all
}

/// The sign-in page for this node and nonce, and with `fund`, the chain on which the node's key can't pay its gas yet:
/// the page then offers the owner one USDC transfer from their own wallet for it (spec §76). All in the fragment: the
/// page reads it, and it never reaches a server's log.
#[cfg(test)]
pub fn page(site: &str, node: &str, nonce: &str, fund: Option<u64>) -> String {
    page_with(site, node, nonce, fund, &[], false)
}

/// One agent grant the page asks the owner's wallet to send (spec §76.2 item 4): `authorizeAgent(agent, cap, expiry)`
/// to `settlement` on `chain_id`, the cap in the chain's USDC units. Written into the fragment as
/// `<chain id>:<settlement>:<agent>:<cap units>:<expiry>`, comma-separated, which the page reads back
/// (`unbrowse-landing` `src/link/grants.ts`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PageGrant {
    pub chain_id: u64,
    pub settlement: String,
    pub agent: String,
    pub cap_units: String,
    pub expiry: u64,
}

impl PageGrant {
    fn fragment(&self) -> String {
        format!("{}:{}:{}:{}:{}", self.chain_id, self.settlement.to_lowercase(), self.agent.to_lowercase(), self.cap_units, self.expiry)
    }
}

/// The sign-in page, and with `grants`, the agent grants the owner's wallet sends in the same flow as its signature, so
/// the node's agents pay from the wallet's deposit at once (§76.2 item 4). With `renew`, the page only sends the
/// grants: the node is linked already, and the owner renews its keys' grants in one step (§76.2 item 3).
pub fn page_with(site: &str, node: &str, nonce: &str, fund: Option<u64>, grants: &[PageGrant], renew: bool) -> String {
    let fund = fund.map(|id| format!("&fund={id}")).unwrap_or_default();
    let grants = if grants.is_empty() { String::new() } else { format!("&grants={}", grants.iter().map(PageGrant::fragment).collect::<Vec<_>>().join(",")) };
    let renew = if renew { "&renew=1" } else { "" };
    format!("{site}/link/#node={}&nonce={nonce}{fund}{grants}{renew}", node.to_lowercase())
}

/// The page that adds funds to this node (the landing's `/fund`, which mounts Circle's Arc Onramp Kit): the node's
/// address, the chain the USDC lands on, the smallest top-up that starts the node (`min`, USDC as a decimal) and a
/// nonce, all in the fragment like the sign-in page's, so none of it reaches a server's log. Card-bought USDC lands at
/// the node's address and the node's own top-up deposits it, keeping its gas (`crate::boot::top_up`).
pub fn fund_page(site: &str, node: &str, chain_id: u64, min: &str, nonce: &str) -> String {
    format!("{site}/fund/#node={}&chain={chain_id}&min={min}&nonce={nonce}", node.to_lowercase())
}

/// A fresh nonce for a page the node opens.
pub fn nonce() -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    Ok(hex::encode(raw))
}

/// `add_funds`: the page that adds funds (`fund_page`), opened in the owner's browser, at the smallest top-up that
/// starts the node. Answers the page and whether it opened.
pub async fn add_funds(node: St<'_>) -> Result<Value, String> {
    let m = crate::money::of(node).await?;
    let url = m.add_funds_url.ok_or("payments aren't open on this network yet: there's nothing to add funds to")?;
    let opened = open(&url).is_ok();
    Ok(json!({ "url": url, "opened": opened }))
}

/// The first site whose sign-in page answers; the first site when none does, so the owner sees why in the browser.
async fn reachable_site() -> String {
    let client = reqwest::Client::new();
    let all = sites();
    for site in &all {
        let got = client.get(format!("{site}/link/")).timeout(Duration::from_secs(5)).send().await;
        if got.is_ok_and(|r| r.status().is_success()) {
            return site.clone();
        }
    }
    all[0].clone()
}

/// A link the owner's wallet signed: the proof, kept so anything the node sends can carry it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Link {
    pub owner: String,
    pub nonce: String,
    pub signature: String,
    pub linked: u64,
    /// The node's seal over the link (`seal`), made when the owner confirmed it: a link file another program wrote,
    /// which the owner never confirmed, has none, and its wallet gets no withdrawal until the owner confirms it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seal: Option<String>,
}

/// What a link's seal is over: the node, the wallet and the wallet's signature.
fn sealed_words(node: &str, l: &Link) -> String {
    format!("unbrowse owner link v1 {} {} {} {}", node.to_lowercase(), l.owner.to_lowercase(), l.nonce, l.signature)
}

const SEAL_LABEL: &str = "owner-link";

/// `l`, sealed by the node whose root key is in `keys`: the owner confirmed it.
pub fn seal(keys: &dyn unbrowse_core::KeyStore, mut l: Link) -> Result<Link, String> {
    let root = unbrowse_core::RootKey::load(keys).map_err(|e| e.to_string())?;
    let node = unbrowse_core::identity::load_or_create(keys).map_err(|e| e.to_string())?.address.to_checksum();
    l.seal = Some(unbrowse_core::owner_pass::seal_text(&root, SEAL_LABEL, &sealed_words(&node, &l)));
    Ok(l)
}

/// Whether the node whose root key is in `keys` sealed `l`.
pub fn is_sealed(keys: &dyn unbrowse_core::KeyStore, l: &Link) -> bool {
    let (Ok(root), Ok(id)) = (unbrowse_core::RootKey::load(keys), unbrowse_core::identity::load_or_create(keys)) else {
        return false;
    };
    l.seal.as_deref().is_some_and(|mac| unbrowse_core::owner_pass::sealed_text(&root, SEAL_LABEL, &sealed_words(&id.address.to_checksum(), l), mac))
}

/// The wallet the owner confirmed for the node whose root key is in `keys`: the only one the node pays out to, lists
/// under or takes a payer from without asking. A link file is this user's to write, and the signature in it is only
/// that wallet's own say: a program that signs with a wallet of its own can make one that checks, so every use that
/// moves money reads the seal, which takes the root key to make. None for no link, or one the node didn't seal.
pub fn confirmed(keys: &dyn unbrowse_core::KeyStore) -> Option<Address> {
    let me = unbrowse_core::identity::load_or_create(keys).ok()?.address.to_checksum();
    let l = load(&me).filter(|l| is_sealed(keys, l))?;
    l.owner.parse().ok()
}

/// The wallet withdrawals go to: the linked one, once the owner confirmed it. A link the node didn't seal (its file was
/// written by something other than the node, or before links were sealed) is the wallet's signature alone, which
/// whoever holds that wallet can make: the owner is asked, showing the address, and only a yes seals it and pays out
/// there. A no withdraws nothing. No link: `None`, and the node keeps what it withdraws.
pub async fn payout(node: St<'_>) -> Result<Option<Address>, String> {
    let Some(l) = signed_in(node) else {
        return Ok(None);
    };
    let wallet: Address = l.owner.parse().map_err(|_| format!("the linked wallet {} isn't an address", l.owner))?;
    let keys = node.key()?;
    if is_sealed(keys, &l) {
        return Ok(Some(wallet));
    }
    let question = format!(
        "Send this Unbrowse node's withdrawals to this wallet?\n\n{}\n\nThe node has no record of you confirming it: its link was written by something other than the node, or before the node kept such a record. Check it is your own wallet's address, as your wallet shows it, and allow it only then.",
        l.owner
    );
    crate::owner_dialog::ask(Some(keys), question).await.map_err(|e| format!("the linked wallet {} isn't one you confirmed, so nothing was withdrawn ({e})", l.owner))?;
    store::write_json(&path(), &unbrowse_files::LINK, &seal(keys, l)?)?;
    Ok(Some(wallet))
}

/// What the owner's wallet signs. Addresses are lowercase, so the page, the node and the site's check write the same
/// bytes whatever casing each was handed.
pub fn message(node: &str, owner: &str, nonce: &str) -> String {
    format!("Unbrowse: link this node to my wallet.\n\nNode: {}\nOwner: {}\nNonce: {nonce}", node.to_lowercase(), owner.to_lowercase())
}

fn address(s: &str) -> Result<Address, String> {
    s.parse().map_err(|_| format!("not a wallet address: {s}"))
}

/// The address a 65-byte personal_sign signature over `msg` recovers to.
pub fn signer_of(msg: &str, sig_hex: &str) -> Result<Address, String> {
    let bytes = hex::decode(sig_hex.strip_prefix("0x").unwrap_or(sig_hex)).map_err(|_| "the signature isn't hex")?;
    if bytes.len() != 65 {
        return Err(format!("a signature is 65 bytes, this one {}", bytes.len()));
    }
    let v = bytes[64];
    let sig = Signature::from_bytes_and_parity(&bytes[..64], if v >= 27 { v - 27 != 0 } else { v != 0 });
    sig.recover_address_from_msg(msg).map_err(|e| format!("the signature recovers no key: {e}"))
}

/// Checks that `owner` signed the link of `node` under `nonce`.
pub fn verify(node: &str, owner: &str, nonce: &str, signature: &str) -> Result<(), String> {
    let owner_addr = address(owner)?;
    address(node)?;
    if signer_of(&message(node, owner, nonce), signature)? != owner_addr {
        return Err("the signature isn't the owner's".into());
    }
    Ok(())
}

fn path() -> std::path::PathBuf {
    store::home().join("owner.json")
}

/// The link this node keeps, if the owner has signed one for the key it runs under now: a restored or replaced root
/// key is another node, and the link names the old one.
pub fn load(node: &str) -> Option<Link> {
    let l: Link = store::read_json(&path(), &unbrowse_files::LINK);
    (!l.owner.is_empty() && verify(node, &l.owner, &l.nonce, &l.signature).is_ok()).then_some(l)
}

/// The owner's link, when they linked a wallet to this node. Joining needs none (`on_network`).
pub fn signed_in(node: St) -> Option<Link> {
    load(&crate::node::identity(node).ok()?.address)
}

/// When this node went on the network on its own wallet: the first run with the peer network on under this key.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Joined {
    pub node: String,
    pub since: u64,
}

fn joined_path() -> std::path::PathBuf {
    store::home().join("joined.json")
}

/// When the node whose address is `node` went on the network (spec §86): the earlier of when it first ran with the peer
/// network on under this key and when its owner linked a wallet. A node that has done neither and runs with the peer
/// network on now counts from now, until `note_joined` keeps that time. `None` while the owner keeps a node that never
/// joined off the network: it is local, and what it learns stays on it. Only a read: a window asking, or a command in
/// another process, starts no clock.
pub fn on_network_since(node: &str) -> Option<u64> {
    let linked = load(node).map(|l| l.linked);
    let joined = store::read_json_opt::<Joined>(&joined_path(), &unbrowse_files::JOINED)
        .filter(|j| j.node.eq_ignore_ascii_case(node))
        .map(|j| j.since);
    if let Some(t) = [linked, joined].into_iter().flatten().min() {
        return Some(t);
    }
    crate::terms::network_on().then(store::now)
}

#[cfg(test)]
mod joined_tests {
    use super::*;

    /// A read of when the node went on the network starts no clock: asked before it ever ran with the network on, by a
    /// window or a command in another process, it says now and keeps nothing. The running node keeps the time, once.
    #[test]
    fn asking_when_the_node_joined_writes_nothing() {
        let home = store::scratch_home("joined-read");
        store::save_settings(&crate::terms::acknowledged(store::Settings::default(), false)).unwrap();
        let _ = on_network_since("0xabc");
        assert!(!joined_path().exists(), "a read wrote the clock");
        note_joined("0xabc");
        let kept = std::fs::read_to_string(joined_path()).unwrap();
        note_joined("0xabc");
        assert_eq!(std::fs::read_to_string(joined_path()).unwrap(), kept, "kept once");
        let _ = std::fs::remove_dir_all(home);
    }
}

/// The running node, with the peer network on under key `node`: the first time it is, that time is kept.
/// What it keeps is the earliest day it knows, a linked wallet's included, so a wallet unlinked later can't move it.
pub fn note_joined(node: &str) {
    if !crate::terms::network_on() {
        return;
    }
    let Some(since) = on_network_since(node) else { return };
    let kept = store::read_json_opt::<Joined>(&joined_path(), &unbrowse_files::JOINED)
        .filter(|j| j.node.eq_ignore_ascii_case(node))
        .map(|j| j.since);
    if kept == Some(since) {
        return;
    }
    if let Err(e) = store::write_json(&joined_path(), &unbrowse_files::JOINED, &Joined { node: node.to_string(), since }) {
        eprintln!("network: couldn't keep when this node joined: {e}");
    }
}

/// When a node that joined at `since` joined, while it is on the network now. Joining once is no standing: an owner
/// who has since turned the peer network off, or not yet answered new terms, has a local node (R1.35), and a linked
/// wallet doesn't change that.
fn on_now(since: Option<u64>, network_on: bool) -> Option<u64> {
    since.filter(|_| network_on)
}

/// When this node joined, while it is on the network now: what anything that sends or writes goes by.
pub fn on_network(node: St) -> Option<u64> {
    on_now(on_network_since(&crate::node::identity(node).ok()?.address), crate::terms::network_on())
}

/// `on_network`, for code with no node at hand: none before the node's key is read.
pub fn on_network_now() -> Option<u64> {
    on_now(joined_since(), crate::terms::network_on())
}

/// `on_network_since` for this node, on or off now: for reading a route's record, whose `local` mark says the rest.
pub fn joined_since() -> Option<u64> {
    let me = NODE.reading().clone()?;
    on_network_since(&me)
}

/// This node's address, kept when its key is read (`set_node`), for code with no node at hand (a route's record as it
/// is learned, the listing plan).
pub(crate) static NODE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

pub fn set_node(address: &str) {
    *NODE.writing() = Some(address.to_string());
}

pub fn forget() -> Result<(), String> {
    match std::fs::remove_file(path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// The sign-in under way: its nonce, when it started, and why the last one failed.
#[derive(Default)]
struct Waiting {
    nonce: Option<String>,
    since: Option<Instant>,
    error: Option<String>,
    /// A bring-your-own-wallet sign-in under way (`link_message`): the wallet named, and the nonce the node drew.
    wallet: Option<(Address, String)>,
}

static WAITING: Mutex<Waiting> = Mutex::new(Waiting { nonce: None, since: None, error: None, wallet: None });

impl Waiting {
    /// A sign-in at the website began under `nonce`, in place of any earlier one. A wallet of the owner's own being
    /// signed with is another sign-in, and waits on: the signature it brings back still has its nonce to meet.
    fn began(&mut self, nonce: &str) {
        *self = Waiting { nonce: Some(nonce.into()), since: Some(Instant::now()), error: None, wallet: self.wallet.take() };
    }

    /// The sign-in under `nonce` ended, with `error` when it failed. Whether it was still the current one: a newer one
    /// that took over keeps its wait.
    fn ended(&mut self, nonce: &str, error: Option<&String>) -> bool {
        if self.nonce.as_deref() != Some(nonce) {
            return false;
        }
        *self = Waiting { error: error.cloned(), wallet: self.wallet.take(), ..Waiting::default() };
        true
    }
}

fn waiting() -> std::sync::MutexGuard<'static, Waiting> {
    WAITING.locked()
}

/// `link_status`: the linked owner, and whether a sign-in is waited on.
pub fn status(node: St) -> Result<Value, String> {
    let me = crate::node::identity(node)?.address;
    let w = waiting();
    let on = w.nonce.is_some() && w.since.is_some_and(|t| t.elapsed() < WAIT);
    Ok(json!({ "owner": load(&me).map(|l| l.owner), "waiting": on, "error": w.error }))
}

/// About what a node registering its identity needs for gas, in USDC: its registration and the metadata saying where
/// it is, two writes, at Arc's 20 Gwei floor with room. A few cents, once (spec §76).
pub const IDENTITY_USDC: f64 = 0.05;

/// `funding`: what this node's own key needs, in USDC on Arc, which is also its gas (spec §76: every write is its
/// writer's). On a live chain: the gas it has and about what a write needs, when it has less (`short`); what its
/// identity registration needs once (`identity_usdc`, a few cents: all a node that only earns ever needs); its deposit
/// against the floor it keeps, and about how much to send for the rest (`fund_usdc`). Null off a live chain, where the
/// devnet pays its own gas. `address` is where to send it.
pub async fn funding(node: St<'_>) -> Result<Value, String> {
    let short = needs_funds(node).await?;
    let live = node.chain.network().map(|n| n.name);
    let address = crate::node::identity(node)?.address;
    let floor = store::load_settings().deposit_floor_usdc;
    let (mut deposited, mut fund) = (None, None);
    if let (Some(_), Ok(keys)) = (live, node.key()) {
        if let Ok(me) = crate::chain::owner_address(keys) {
            deposited = crate::chain::spendable_usdc(&node.chain, me).await.ok();
            fund = match deposited {
                Some(have) if have + 1e-9 < floor => crate::chain::to_fund(&node.chain, me, floor - have).await,
                Some(_) => Some(0.0),
                None => None,
            };
        }
    }
    // USDC held on another chain reaches this address through Arc's own CCTP v2 or Gateway, minted here: no bridge of
    // the node's own (spec §75.4).
    let other_chains = node.chain.network().map(|n| json!({ "cctp_domain": crate::arc::CCTP_DOMAIN, "cctp_messenger": format!("{:#x}", n.cctp_messenger), "gateway_minter": format!("{:#x}", n.gateway_minter) }));
    Ok(json!({
        "live": live, "short": short, "site": sites()[0], "address": address,
        "identity_usdc": live.map(|_| IDENTITY_USDC), "deposit_floor_usdc": floor, "deposited_usdc": deposited, "fund_usdc": fund,
        "other_chains": other_chains,
    }))
}

/// On a live chain, what the node's key lacks for gas; `None` on the devnet or when it can pay.
async fn needs_funds(node: St<'_>) -> Result<Option<crate::chain::GasShort>, String> {
    if node.chain.network().is_none() {
        return Ok(None);
    }
    crate::chain::gas_short(node.key()?).await
}

/// `link_start`: a fresh nonce, the sign-in page opened in the owner's browser, and the node waiting for what the
/// owner signs there. Starting again drops the earlier wait.
pub async fn start(node: St<'_>) -> Result<Value, String> {
    let me = crate::node::identity(node)?.address;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let nonce = hex::encode(raw);
    // A node that can't pay its gas on a live chain asks the page to offer the owner one transfer for it.
    let fund = needs_funds(node).await.ok().flatten().map(|g| g.chain_id);
    // The relay is the page's own site, so the node waits on the site it opened.
    let site = reachable_site().await;
    // No agent grants ride on the sign-in: agents pay from the node's own balance by default. Paying from the owner's
    // account instead is an Advanced choice, which sends its grants from the same page on its own (`renew`).
    let url = page_with(&site, &me, &nonce, fund, &[], false);
    waiting().began(&nonce);
    let opened = open(&url).is_ok();
    let n = node.clone();
    tokio::spawn(async move {
        let outcome = match collect(&site, &me, &nonce).await {
            Ok(link) => keep_once_confirmed(n.key().ok(), link).await,
            Err(e) => Err(e),
        };
        let current = waiting().ended(&nonce, outcome.as_ref().err());
        match outcome {
            // Kept, so it is said and acted on even when a newer sign-in began while the owner was asked about it.
            Ok(link) => linked(&n, &link),
            Err(_) if current => n.events.emit("identity", ()),
            Err(_) => {}
        }
    });
    Ok(json!({ "url": url, "opened": opened }))
}

/// `wallet_renew`: renews, in one step, the owner's wallet's grants to this node's agent keys before they run out
/// (§76.2 item 3): the sign-in page opened in the owner's browser in its renewal mode, which sends every grant the
/// node asks for from the wallet in one go, and the same calls for a wallet of the owner's own (`nodes renew`). The
/// grants keep their expiry: each runs until the key's own, 30 days on, and none is ever made without one.
pub async fn renew(node: St<'_>) -> Result<Value, String> {
    let me = crate::node::identity(node)?.address;
    let owner = payout(node).await?.ok_or("no linked wallet, so no wallet grant to renew: this node pays from its own wallet")?;
    let grants = crate::owner_nodes::page_grants(node, Some(owner)).await;
    let calls = crate::owner_nodes::grant(node).await?.calls;
    if grants.is_empty() {
        return Ok(json!({ "url": null, "opened": false, "calls": calls }));
    }
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let site = reachable_site().await;
    let url = page_with(&site, &me, &hex::encode(raw), None, &grants, true);
    let opened = open(&url).is_ok();
    Ok(json!({ "url": url, "opened": opened, "calls": calls }))
}

/// What follows a link, by the site or by the owner's own wallet: the node is on the network from now on, if it wasn't (R1.35).
/// It tells the site (with telemetry on), says once what signing in does, and wakes what waited on it: joining the peer
/// network, which registers the identity; the agents' spending keys, granted on the chain; and listing.
pub fn linked(node: St, link: &Link) {
    tell(node, "owner_linked");
    let s = store::load_settings();
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "You".into(),
        site: String::new(),
        what: "Linked a wallet".into(),
        kind: "key".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("Wallet {}. {}", short(&link.owner), signed_in_note(s.share_routes))),
    });
    SIGNED_IN.notify_waiters();
    crate::autolist::retry_now();
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        let n = node.clone();
        rt.spawn(async move { crate::agents::keep_granted(&n).await });
    }
    node.events.emit("identity", ());
    node.events.emit("activity", ());
}

fn short(a: &str) -> String {
    if a.len() > 10 {
        format!("{}…{}", &a[..6], &a[a.len() - 4..])
    } else {
        a.to_string()
    }
}

/// What signing in does, as the owner is told it once (R1.35, R2.8, R2.14a, R6.8).
pub fn signed_in_note(mode: store::ShareMode) -> String {
    let listing = match mode {
        store::ShareMode::Off => "Sharing is off, so nothing is listed until you turn it on.".to_string(),
        _ => "Withdrawals now go to the linked wallet. Joining needed no link: the node is on the network with its own wallet, and lists the routes it learns there by default once they have proved themselves; other agents pay for them, and routes learned while the node was off the network stay on it. Before the first listing the node shows which routes it will share (`unbrowse-node share`), and you can keep any of them private.".to_string(),
    };
    format!("{listing} {}", crate::autolist::EARN_NOTE)
}

/// `link_message`: the message the owner's own wallet signs to sign in without the website (R1.13), with a nonce the
/// node draws now. Any wallet signs it as a plain message (EIP-191, `personal_sign`), on any chain.
pub fn link_message(node: St, owner: &str) -> Result<Value, String> {
    let me = crate::node::identity(node)?.address;
    let owner = address(owner)?;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let nonce = hex::encode(raw);
    waiting().wallet = Some((owner, nonce.clone()));
    Ok(json!({ "message": message(&me, &owner.to_checksum(None), &nonce), "nonce": nonce, "owner": owner.to_checksum(None) }))
}

/// `link_wallet`: signs the owner in with what their own wallet signed of `link_message`'s message: the wallet and
/// nonce must be the ones the node drew, and the signature the wallet's.
pub fn link_wallet(node: St, owner: &str, nonce: &str, signature: &str) -> Result<Value, String> {
    let me = crate::node::identity(node)?.address;
    let owner = address(owner)?;
    let drawn = waiting().wallet.clone();
    if drawn.as_ref() != Some(&(owner, nonce.to_string())) {
        return Err("that isn't the sign-in this node started: ask for the message again (`link_message`) and sign that".into());
    }
    verify(&me, &owner.to_checksum(None), nonce, signature)?;
    // `owner()` ran this only on the owner's yes to this wallet (`commands::asks_the_owner`), so the node seals it.
    let link = seal(node.key()?, Link { owner: owner.to_checksum(None), nonce: nonce.into(), signature: signature.into(), linked: store::now(), seal: None })?;
    store::write_json(&path(), &unbrowse_files::LINK, &link)?;
    waiting().wallet = None;
    linked(node, &link);
    status(node)
}

/// `unlink`: forgets the owner's signature. The owner's wallet is untouched; signing in again links it again.
pub fn unlink(node: St) -> Result<Value, String> {
    tell(node, "owner_unlinked");
    forget()?;
    node.events.emit("identity", ());
    Ok(json!({}))
}

/// Whether a linked node may tell the site anything: with its telemetry on, and on the network now. An event names the
/// owner's wallet, and off the network nothing leaves the machine, whatever the node did before (R1.35).
fn may_tell(telemetry: bool, on_network: Option<u64>) -> bool {
    telemetry && on_network.is_some()
}

/// Tells the site an event of a linked owner's node (`node_started`, `owner_linked`, `owner_unlinked`), signed by the
/// node's key and carrying the owner's link, so the site counts only what a node really sent and reads whose it is.
/// Only for a node whose owner linked it, since the owner told the site who they are by signing in, and only while
/// the node is on the network with its telemetry on (`may_tell`; `telemetry.rs`, whose own events stay anonymous). Never a site, route or input. Sent in
/// the background: nothing waits on it and nothing fails because of it.
pub fn tell(node: St, ev: &str) {
    if !may_tell(crate::telemetry::on(), on_network(node)) {
        return;
    }
    let body = match signed(node, ev) {
        Ok(Some(b)) => b,
        Ok(None) => return,
        Err(e) => return eprintln!("link: {e}"),
    };
    // To the first site that answers at all; one that answers and refuses isn't asked again elsewhere.
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        for site in sites() {
            if client.post(format!("{site}/t")).json(&body).timeout(Duration::from_secs(10)).send().await.is_ok() {
                return;
            }
        }
    });
}

/// The event as the site reads it, `e` the exact text the node's key signed; `None` for a node no owner linked.
fn signed(node: St, ev: &str) -> Result<Option<Value>, String> {
    use alloy::signers::SignerSync;
    let me = crate::node::identity(node)?.address;
    let Some(l) = load(&me) else { return Ok(None) };
    let e = json!({ "ev": ev, "node": me.to_lowercase(), "ts": store::now(), "v": node.info.version, "os": std::env::consts::OS, "p": {} }).to_string();
    let sig = crate::chain::owner_signer(node.key()?)?.sign_message_sync(e.as_bytes()).map_err(|e| e.to_string())?;
    let link = json!({ "owner": l.owner.to_lowercase(), "nonce": l.nonce, "sig": l.signature });
    Ok(Some(json!({ "e": e, "sig": format!("0x{}", hex::encode(sig.as_bytes())), "link": link })))
}

#[derive(Deserialize)]
struct Signed {
    owner: String,
    signature: String,
}

/// Asks the site for what the owner signed under `nonce` until it's there, the wait runs out, or a newer sign-in
/// takes over, and checks it.
async fn collect(site: &str, me: &str, nonce: &str) -> Result<Link, String> {
    collect_for(site, me, nonce, WAIT).await
}

/// `collect`, waiting at most `wait`. An answer that never checks is refused: it is said when the wait ends.
async fn collect_for(site: &str, me: &str, nonce: &str, wait: Duration) -> Result<Link, String> {
    let client = reqwest::Client::new();
    let started = Instant::now();
    let mut last = None;
    while started.elapsed() < wait {
        if waiting().nonce.as_deref() != Some(nonce) {
            return Err("a newer sign-in took over".into());
        }
        let got = client.get(format!("{site}/relay/{nonce}")).timeout(Duration::from_secs(10)).send().await;
        if let Some(r) = got.ok().filter(|r| r.status().is_success()) {
            // An answer that doesn't read or doesn't check is one bad answer from the relay, which the owner can't see:
            // their wait goes on, and it is said if nothing better comes.
            match r.json::<Signed>().await.map_err(|e| format!("the site's answer: {e}")).and_then(|s| relayed(me, nonce, s)) {
                Ok(link) => return Ok(link),
                Err(e) => last = Some(e),
            }
        }
        tokio::time::sleep(Duration::from_secs(2).min(wait)).await;
    }
    Err(last.unwrap_or_else(|| "the sign-in wasn't finished in 15 minutes; start it again".into()))
}

/// The link a relay's answer makes, when what it carries is `me`'s link under `nonce`.
fn relayed(me: &str, nonce: &str, s: Signed) -> Result<Link, String> {
    verify(me, &s.owner, nonce, &s.signature)?;
    Ok(Link { owner: address(&s.owner)?.to_checksum(None), nonce: nonce.into(), signature: s.signature, linked: store::now(), seal: None })
}

/// Keeps the link a sign-in page answered with, once the owner confirmed the wallet it names in a dialog the node opens
/// itself, showing that address. The signature alone can't say the wallet is the owner's: whoever serves the sign-in
/// page reads the nonce from it, so a site that isn't ours (`UNBROWSE_SITE`, or one that took the page over) can sign
/// with its own wallet, and the node would pay its withdrawals out to that. A link the owner didn't confirm is never
/// kept; a wallet the owner names themselves (`link_message`, `link_wallet`) needs no dialog.
async fn keep_once_confirmed(keys: Option<&(dyn unbrowse_core::KeyStore + Send + Sync)>, link: Link) -> Result<Link, String> {
    let question = format!(
        "Link this wallet to this Unbrowse node?\n\n{}\n\nThe node's withdrawals will go to it. Check it is your own wallet's address, as your wallet shows it, and allow it only then.",
        link.owner
    );
    crate::owner_dialog::ask(keys, question).await.map_err(|e| format!("the sign-in page answered with the wallet {}, which you didn't confirm, so it isn't linked ({e})", link.owner))?;
    let link = match keys {
        Some(k) => seal(k, link)?,
        None => link,
    };
    store::write_json(&path(), &unbrowse_files::LINK, &link)?;
    Ok(link)
}

/// Opens `url` in the owner's default browser. A test's node opens nothing: the test is the browser.
fn open(url: &str) -> std::io::Result<()> {
    if cfg!(test) {
        return Err(std::io::Error::other("a test opens no browser"));
    }
    let mut c = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    c.arg(url).spawn().map(|_| ())
}

#[cfg(test)]
mod tests;
