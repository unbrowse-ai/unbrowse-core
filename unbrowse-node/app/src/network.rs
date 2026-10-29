//! Network route discovery and remote calls (Phase 3).
//!
//! Alongside its own routes, a search asks the peer network for the site the agent named (`peers`),
//! and otherwise queries the chain for entries other nodes listed, ranked by how well they match
//! the agent's words and by price, cheapest first: the role an index node plays.
//! A call to a network route goes through the holder node's HTTP API, paid by a signed voucher the
//! serving node verifies before running the route.
//!
//! Node ads live in a shared folder on devnet, standing in for each identity's ERC-8004 metadata
//! (`unbrowse.peerId`, `unbrowse.addrs`); on Arc they move on chain (`setMetadata`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use alloy::primitives::{keccak256, Address, FixedBytes, Signature as PrimitiveSig, U256};
use alloy::signers::SignerSync;
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;

use crate::{chain, rank, store};

// ---- node discovery ----

/// Where nodes on this machine advertise their endpoints, so other nodes can find them.
pub fn network_dir() -> PathBuf {
    std::env::var_os("UNBROWSE_NETWORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            store::user_home().join(".unbrowse-network")
        })
}

/// What a node writes when it starts, so other nodes can reach it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NodeAd {
    pub address: String,
    pub endpoint: String,
    pub name: String,
    pub at: u64,
    /// The node's peer ID in the peer network, once it has joined.
    #[serde(default)]
    pub peer_id: String,
    /// Where the node listens in the peer network.
    #[serde(default)]
    pub addrs: Vec<String>,
}

fn ad_path(address: &str) -> PathBuf {
    network_dir().join(format!("{}.json", address.to_lowercase().trim_start_matches("0x")))
}

/// Every node ad on this machine.
pub fn ads() -> Vec<NodeAd> {
    let Ok(dir) = std::fs::read_dir(network_dir()) else { return vec![] };
    dir.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| store::read_json::<NodeAd>(&e.path()))
        .filter(|ad| !ad.address.is_empty())
        .collect()
}

/// The ad of the node run by this address, if it has one.
pub fn ad_of(address: &str) -> Option<NodeAd> {
    let ad: NodeAd = store::read_json(&ad_path(address));
    Some(ad).filter(|a| !a.address.is_empty())
}

/// Announces this node's endpoint so other nodes on this machine can find it.
pub fn advertise(address: &str, port: u16, name: &str) -> Result<(), String> {
    std::fs::create_dir_all(network_dir()).map_err(|e| e.to_string())?;
    let addr = address.to_lowercase();
    let ad = NodeAd {
        address: addr.clone(),
        endpoint: format!("http://127.0.0.1:{port}"),
        name: name.into(),
        at: store::now(),
        ..Default::default()
    };
    store::write_json(&ad_path(&addr), &ad)
}

/// Adds the node's peer ID and listen addresses to its ad: on Arc, `setMetadata` with `unbrowse.peerId` and
/// `unbrowse.addrs` (R1.15).
pub fn advertise_peer(address: &str, peer_id: &str, addrs: &[String]) -> Result<(), String> {
    let mut ad = ad_of(address).ok_or("advertise the node first")?;
    ad.peer_id = peer_id.into();
    ad.addrs = addrs.to_vec();
    store::write_json(&ad_path(address), &ad)
}

/// Finds a node's HTTP endpoint by its on-chain address. An ad is only a file in a shared folder and an endpoint
/// only whatever holds that port now, so nothing is sent there until `proven` says it is that address's node.
pub fn find_endpoint(address: &str) -> Option<String> {
    ad_of(address).map(|ad| ad.endpoint).filter(|e| !e.is_empty())
}

/// What a node signs with its owner's key to show it is the node on `port`: a challenge the asker chose, so an old
/// answer is no answer, and the port, so a node can't be made to vouch for a listener on another.
pub fn endpoint_digest(port: u16, challenge: &FixedBytes<32>) -> FixedBytes<32> {
    keccak256([b"unbrowse/endpoint\n".as_slice(), &port.to_be_bytes(), challenge.as_slice()].concat())
}

/// Asks the node at `endpoint` to sign a fresh challenge, and checks the owner's key that signed it is `owner`'s.
pub async fn proven(endpoint: &str, owner: Address) -> Result<(), String> {
    let port = url::Url::parse(endpoint).ok().and_then(|u| u.port_or_known_default()).ok_or_else(|| format!("{endpoint} isn't an address"))?;
    let mut c = [0u8; 32];
    getrandom::fill(&mut c).map_err(|e| e.to_string())?;
    let challenge = FixedBytes::from(c);
    let answer: serde_json::Value = reqwest::Client::new()
        .get(format!("{endpoint}/v1/node/proof"))
        .query(&[("challenge", format!("{challenge:#x}"))])
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("the node at {endpoint} didn't prove who it is: {e}"))?
        .json()
        .await
        .map_err(|e| format!("the node at {endpoint} didn't prove who it is: {e}"))?;
    let sig = answer.get("signature").and_then(|v| v.as_str()).unwrap_or_default();
    match recover_signer(&endpoint_digest(port, &challenge), sig) {
        Ok(a) if a == owner => Ok(()),
        _ => Err(format!("what answers at {endpoint} isn't the node of {owner:#x}")),
    }
}

// ---- network route search ----

/// A route available on the network from another node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkRoute {
    /// The entry's id on the chain (hex, `0x` prefix).
    pub entry_id: String,
    /// The domain the route serves.
    pub domain: String,
    /// What the route does, in the contributor's words.
    pub description: String,
    /// The contributor node's on-chain address (hex, `0x` prefix).
    pub contributor: String,
    /// The fee in UNB for one call.
    pub fee: f64,
}

/// What a network route is found by: its site and what it does. Its answer's fields aren't listed, so they don't count.
pub fn doc_of(r: &NetworkRoute) -> rank::Doc {
    rank::Doc::plain(&format!("{} {}", r.domain, r.description))
}

/// Searches the chain for live entries that match the query, excluding this node's own: best match first
/// (`rank`), the cheapest first among equals.
pub async fn search_network(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), query: &str) -> Result<Vec<NetworkRoute>, String> {
    let me = chain::owner_address(keys)?;
    let mut routes: Vec<NetworkRoute> = chain::listed_entries(chain)
        .await?
        .into_iter()
        .filter(|e| e.live && e.contributor != me)
        .map(|e| NetworkRoute {
            entry_id: format!("{:#x}", e.entry_id),
            domain: e.domain,
            description: e.description,
            contributor: format!("{:#x}", e.contributor),
            fee: e.fee,
        })
        .collect();
    routes.sort_by(|a, b| a.fee.total_cmp(&b.fee));
    Ok(rank::ranked(query, routes, doc_of))
}

// ---- voucher signing and verification ----

alloy::sol! {
    /// One remote call an agent pays for, as EIP-712 typed data under Settlement's domain (`chain::domain`). It is
    /// its own type, so its signature can never be redeemed as a running voucher, nor a running voucher's passed off
    /// as one of these.
    struct RemoteCall {
        address payer;
        address agent;
        bytes32 entryId;
        uint256 amount;
        uint64 epoch;
        bytes32 nonce;
    }
}

/// A signed authorization for one remote call: the calling node's agent proves it authorized the
/// payment for one entry at one fee.  The serving node verifies the signature and the agent's
/// authorization on chain before running the route.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Voucher {
    pub payer: Address,
    pub agent: Address,
    pub entry_id: FixedBytes<32>,
    /// UNB in its smallest unit, as the contract counts it.
    pub amount: U256,
    pub epoch: u64,
    /// Unique per voucher, so the serving node can refuse one it has already run a call for.
    pub nonce: FixedBytes<32>,
    pub signature: String,
}

impl Voucher {
    fn signing_hash(&self, domain: &Eip712Domain) -> FixedBytes<32> {
        RemoteCall {
            payer: self.payer,
            agent: self.agent,
            entryId: self.entry_id,
            amount: self.amount,
            epoch: self.epoch,
            nonce: self.nonce,
        }
        .eip712_signing_hash(domain)
    }
}

/// A nonce no other voucher from this node carries: the clock in nanoseconds, the process and a counter, hashed.
fn fresh_nonce() -> FixedBytes<32> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    keccak256([&nanos.to_be_bytes()[..], &std::process::id().to_be_bytes(), &n.to_be_bytes()].concat())
}

/// Signs a voucher for a remote call using the agent's key, under `domain`.
pub fn sign_voucher(
    keys: &(dyn KeyStore + Sync),
    agent_index: u32,
    domain: &Eip712Domain,
    payer: Address,
    entry_id: FixedBytes<32>,
    amount: U256,
    epoch: u64,
) -> Result<Voucher, String> {
    let agent_key = chain::agent_signer(keys, agent_index)?;
    let mut v = Voucher {
        payer,
        agent: agent_key.address(),
        entry_id,
        amount,
        epoch,
        nonce: fresh_nonce(),
        signature: String::new(),
    };
    let sig = agent_key.sign_hash_sync(&v.signing_hash(domain)).map_err(|e| e.to_string())?;
    v.signature = format!("0x{}", hex::encode(sig.as_bytes()));
    Ok(v)
}

/// Recovers the signer's address from a message hash and a hex-encoded 65-byte signature.
fn recover_signer(hash: &FixedBytes<32>, sig_hex: &str) -> Result<Address, String> {
    let bytes = hex::decode(sig_hex.strip_prefix("0x").unwrap_or(sig_hex)).map_err(|e| format!("bad signature hex: {e}"))?;
    if bytes.len() != 65 {
        return Err(format!("signature must be 65 bytes, got {}", bytes.len()));
    }
    let v = bytes[64];
    let parity = if v >= 27 { (v - 27) != 0 } else { v != 0 };
    let sig = PrimitiveSig::from_bytes_and_parity(&bytes[..64], parity);
    sig.recover_address_from_prehash(hash).map_err(|e| format!("signature recovery: {e}"))
}

/// Verifies a voucher's signature under `domain` and returns the recovered agent address. A voucher signed for
/// another chain or another Settlement deployment recovers a different key, so it is refused.
pub fn verify_voucher(v: &Voucher, domain: &Eip712Domain) -> Result<Address, String> {
    let recovered = recover_signer(&v.signing_hash(domain), &v.signature)?;
    if recovered != v.agent {
        return Err("voucher signature doesn't match the claimed agent".into());
    }
    Ok(recovered)
}

/// The vouchers this node has run a call for, by agent and nonce, with the epoch each was for. Kept while the epoch
/// is still accepted, so a voucher pays for one call, not for every call it is resent with.
static SPENT: Mutex<Vec<(Address, FixedBytes<32>, u64)>> = Mutex::new(Vec::new());

/// Marks a voucher spent, unless it already was. Entries for epochs no longer accepted are dropped.
fn spend(v: &Voucher, epoch: u64) -> Result<(), String> {
    let mut spent = SPENT.lock().unwrap();
    spent.retain(|(_, _, e)| e + 1 >= epoch);
    if spent.iter().any(|(a, n, _)| *a == v.agent && *n == v.nonce) {
        return Err("this voucher has already paid for a call".into());
    }
    spent.push((v.agent, v.nonce, v.epoch));
    Ok(())
}

/// Verifies the voucher's signature, that it pays for `entry_id` at its fee, the agent's authorization on chain and
/// that the payer's deposit covers the fee, then marks it spent.
pub async fn verify_voucher_on_chain(chain: &chain::Chain, v: &Voucher, entry_id: FixedBytes<32>, entry_fee: f64) -> Result<(), String> {
    let d = chain.deployed()?;
    verify_voucher(v, &chain::domain(&d))?;

    if v.entry_id != entry_id {
        return Err("the voucher pays for another entry".into());
    }
    if v.amount < chain::unb(entry_fee) {
        return Err(format!("voucher amount {} doesn't cover the fee {}", chain::to_f(v.amount), entry_fee));
    }

    chain::check_agent(chain, v.payer, v.agent).await?;
    if chain::spendable(chain, v.payer).await? < v.amount {
        return Err("the payer's deposit doesn't cover the fee".into());
    }

    let epoch = chain::current_epoch(chain).await.unwrap_or(0);
    if !claimable(v.epoch, epoch) {
        return Err("voucher epoch is too old".into());
    }

    spend(v, epoch)
}

/// The calls this node ran for a payer's agent and that passed, by entry, with the epoch each voucher was for. A
/// line the agent sends is kept only against one of these, so the lines a node keeps to claim never outnumber the
/// calls it served, and each comes from a voucher already checked against the payer's deposit.
static SERVED: Mutex<Vec<(Address, Address, FixedBytes<32>, u64)>> = Mutex::new(Vec::new());

/// Notes a passed call this node served under `v`. Notes for epochs no longer claimable are dropped.
pub fn served(v: &Voucher, epoch: u64) {
    let mut all = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(_, _, _, e)| e + 1 >= epoch);
    all.push((v.payer, v.agent, v.entry_id, v.epoch));
}

/// Takes one served call's note for a line paying `entry` from `payer`'s `agent`, if one is waiting.
fn take_served(payer: Address, agent: Address, entry: FixedBytes<32>) -> bool {
    let mut all = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    match all.iter().position(|(p, a, e, _)| *p == payer && *a == agent && *e == entry) {
        Some(i) => {
            all.remove(i);
            true
        }
        None => false,
    }
}

// ---- receipts for served calls ----

/// Checks a line a payer's agent sent for a call this node served, and keeps it to claim: the running voucher's
/// signature under Settlement's domain, that its epoch can still be claimed, the agent's authorization, the line's
/// proof, that it passed, that the voucher's total covers it, that it pays one of this node's live entries and at
/// least that entry's fee, and that it pays for a call this node served and has no line for yet.
pub async fn accept_receipt(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), paid: &chain::PaidLine) -> Result<(), String> {
    let d = chain.deployed()?;
    let (v, l) = (paid.voucher(), paid.line());
    let signer = recover_signer(&chain::voucher_digest(&d, &v), &format!("0x{}", hex::encode(&paid.signature)))?;
    if signer != v.agent {
        return Err("the voucher isn't signed by its agent".into());
    }
    let epoch = chain::current_epoch(chain).await?;
    if !claimable(v.epoch, epoch) {
        return Err("the voucher's epoch can't be claimed now".into());
    }
    if l.amount > v.cumulative {
        return Err("the line pays more than its voucher's total".into());
    }
    chain::check_agent(chain, v.payer, v.agent).await?;
    if !chain::proves(v.receiptsRoot, chain::line_leaf(&l), &paid.proof) {
        return Err("the line isn't in the voucher".into());
    }
    if !l.passed {
        return Err("only a passed line pays".into());
    }
    let me = chain::owner_address(keys)?;
    match chain::entry_by_hash(chain, l.entryId).await? {
        Some((contributor, e)) if contributor == me && e.live => {
            if l.amount < chain::unb(e.fee) {
                return Err(format!("the line pays {} UNB, under the fee of {}", chain::to_f(l.amount), e.fee));
            }
        }
        _ => return Err("the line pays no live entry of this node".into()),
    }
    chain::owe(paid.clone(), || take_served(v.payer, v.agent, l.entryId))
}

/// Whether a voucher for epoch `voucher` can be claimed in epoch `now`: in its own epoch or the one after.
fn claimable(voucher: u64, now: u64) -> bool {
    voucher == now || voucher.checked_add(1) == Some(now)
}

/// Sends the node that served a call the line paying for it, under the agent's latest running voucher.
pub async fn send_receipt(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), agent_index: u32, epoch: u64, line: u64, server: &str) -> Result<(), String> {
    let endpoint = find_endpoint(server).ok_or_else(|| format!("can't reach the node at {server}"))?;
    proven(&endpoint, server.parse().map_err(|_| format!("bad address {server}"))?).await?;
    let run = chain::running_voucher(chain, keys, agent_index, epoch).await?.ok_or("no receipt lines to send")?;
    let paid = chain::PaidLine::of(&run, line as usize).ok_or("no such receipt line")?;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{endpoint}/v1/remote/receipt"))
        .json(&paid)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("sending the receipt: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("the serving node refused the receipt: {}", resp.text().await.unwrap_or_default()));
    }
    Ok(())
}

// ---- remote call (calling side) ----

/// Why a remote call has no answer.
#[derive(Debug)]
pub enum RemoteFailure {
    /// Nothing ran: the serving node couldn't be reached or proven, or it refused the call before running it.
    Refused(String),
    /// The call went to the serving node and no answer came back from it (it timed out, failed on its side, or
    /// answered with something that isn't an answer): the route may have run, and a write it sent may have landed.
    Unknown(String),
}

/// What a reply that isn't a success says about the call: the serving node refuses a call it won't run with a
/// status under 500, or 503 while its owner has paused it; anything else may have come after the route ran.
fn failed_reply(status: u16, msg: String) -> RemoteFailure {
    if status < 500 || status == 503 {
        RemoteFailure::Refused(msg)
    } else {
        RemoteFailure::Unknown(msg)
    }
}

/// Calls a route on a remote node, paid by the agent's voucher.
pub async fn call_remote(
    chain: &chain::Chain,
    keys: &(dyn KeyStore + Sync),
    agent_index: u32,
    entry_id_hex: &str,
    contributor: &str,
    inputs: HashMap<String, String>,
) -> Result<serde_json::Value, RemoteFailure> {
    use RemoteFailure::*;
    let endpoint = find_endpoint(contributor).ok_or_else(|| Refused(format!("can't reach the node at {contributor}")))?;
    let owner: Address = contributor.parse().map_err(|_| Refused(format!("bad address {contributor}")))?;
    // The inputs and a voucher go only to the contributor's own node.
    proven(&endpoint, owner).await.map_err(Refused)?;

    let epoch = chain::current_epoch(chain).await.unwrap_or(0);
    let me = chain::owner_address(keys).map_err(Refused)?;

    let entry_id: FixedBytes<32> = entry_id_hex.parse().map_err(|e| Refused(format!("bad entry id: {e}")))?;
    let (_, ev) = chain::entry_by_hash(chain, entry_id).await.map_err(Refused)?.ok_or(Refused("the entry isn't on the chain".into()))?;

    let domain = chain::domain(&chain.deployed().map_err(Refused)?);
    let voucher = sign_voucher(keys, agent_index, &domain, me, entry_id, chain::unb(ev.fee), epoch).map_err(Refused)?;

    let body = serde_json::json!({ "inputs": inputs, "voucher": voucher });

    let client = unbrowse_learn::tls::client().build().map_err(|e| Refused(e.to_string()))?;
    let resp = client
        .post(format!("{endpoint}/v1/remote/call/{entry_id_hex}"))
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        // A request that never connected sent nothing; any other failure may have come after the call arrived.
        .map_err(|e| if e.is_connect() { Refused(format!("remote call: {e}")) } else { Unknown(format!("remote call: {e}")) })?;

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
            .unwrap_or(text);
        return Err(failed_reply(status.as_u16(), msg));
    }

    resp.json().await.map_err(|e| Unknown(format!("bad response from remote node: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(chain_id: u64, settlement: Address) -> Eip712Domain {
        chain::domain(&chain::Deployment { settlement, chain_id, ..Default::default() })
    }

    fn signed(d: &Eip712Domain) -> Voucher {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let payer = chain::owner_address(&keys).unwrap();
        sign_voucher(&keys, 0, d, payer, FixedBytes::repeat_byte(7), chain::unb(0.5), 3).unwrap()
    }

    #[test]
    fn a_voucher_verifies_under_the_domain_it_was_signed_for() {
        let d = domain(5042, Address::repeat_byte(1));
        let v = signed(&d);
        assert_eq!(verify_voucher(&v, &d).unwrap(), v.agent);
    }

    #[test]
    fn a_voucher_signed_for_another_chain_is_refused() {
        let v = signed(&domain(5042002, Address::repeat_byte(1)));
        assert!(verify_voucher(&v, &domain(5042, Address::repeat_byte(1))).is_err());
    }

    #[test]
    fn a_voucher_signed_for_another_settlement_is_refused() {
        let v = signed(&domain(5042, Address::repeat_byte(1)));
        assert!(verify_voucher(&v, &domain(5042, Address::repeat_byte(2))).is_err());
    }

    #[test]
    fn a_voucher_whose_terms_were_changed_is_refused() {
        let d = domain(5042, Address::repeat_byte(1));
        let mut v = signed(&d);
        v.amount = chain::unb(5.0);
        assert!(verify_voucher(&v, &d).is_err(), "a raised amount");
        let mut v = signed(&d);
        v.entry_id = FixedBytes::repeat_byte(8);
        assert!(verify_voucher(&v, &d).is_err(), "another entry");
    }

    #[test]
    fn a_voucher_pays_for_one_call() {
        let d = domain(5042, Address::repeat_byte(1));
        let v = signed(&d);
        spend(&v, 3).unwrap();
        assert!(spend(&v, 3).is_err(), "resent");
        assert!(spend(&signed(&d), 3).is_ok(), "a fresh voucher from the same agent");
    }

    #[test]
    fn a_line_is_kept_only_for_a_call_this_node_served() {
        let d = domain(5042, Address::repeat_byte(1));
        let v = signed(&d);
        assert!(!take_served(v.payer, v.agent, v.entry_id), "nothing served yet");
        served(&v, 3);
        assert!(!take_served(v.payer, v.agent, FixedBytes::repeat_byte(9)), "another entry");
        assert!(!take_served(Address::repeat_byte(5), v.agent, v.entry_id), "another payer");
        assert!(take_served(v.payer, v.agent, v.entry_id));
        assert!(!take_served(v.payer, v.agent, v.entry_id), "one line per served call");
    }

    #[test]
    fn a_voucher_outside_its_claim_window_is_never_kept() {
        assert!(claimable(5, 5) && claimable(5, 6));
        assert!(!claimable(5, 7), "too old");
        assert!(!claimable(9, 5), "not yet");
        assert!(!claimable(u64::MAX, 5));
    }

    #[test]
    fn a_remote_call_that_may_have_run_is_never_reported_as_refused() {
        assert!(matches!(failed_reply(402, "voucher".into()), RemoteFailure::Refused(_)));
        assert!(matches!(failed_reply(404, "no entry".into()), RemoteFailure::Refused(_)));
        assert!(matches!(failed_reply(503, "paused".into()), RemoteFailure::Refused(_)));
        assert!(matches!(failed_reply(500, "panicked".into()), RemoteFailure::Unknown(_)));
        assert!(matches!(failed_reply(502, "gateway".into()), RemoteFailure::Unknown(_)));
    }

    #[test]
    fn an_endpoint_proof_holds_for_its_port_and_challenge_only() {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let owner = chain::owner_signer(&keys).unwrap();
        let c = FixedBytes::repeat_byte(3);
        let sig = |port, c| format!("0x{}", hex::encode(owner.sign_hash_sync(&endpoint_digest(port, &c)).unwrap().as_bytes()));
        assert_eq!(recover_signer(&endpoint_digest(7788, &c), &sig(7788, c)).unwrap(), owner.address());
        assert_ne!(recover_signer(&endpoint_digest(7789, &c), &sig(7788, c)).unwrap(), owner.address(), "another port");
        assert_ne!(recover_signer(&endpoint_digest(7788, &FixedBytes::repeat_byte(4)), &sig(7788, c)).unwrap(), owner.address(), "an old challenge");
    }

    #[test]
    fn two_vouchers_signed_at_once_differ() {
        assert_ne!(fresh_nonce(), fresh_nonce());
    }
}
