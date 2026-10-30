//! Sponsored actions: on a live network, the gas of the node's own Unbrowse writes is paid by the site's sponsor, and
//! its first route fees by a fee credit, so a new owner starts with no USDC of their own and is never handed any to
//! spend as they like.
//!
//! The node's key keeps its address. Once the owner signs up (the `/link` page, `sponsor=<chain id>`), the node signs an
//! EIP-7702 authorization pointing its key at `UnbrowseAccount`, the network's delegate, and the sponsor submits it and
//! pays for it (`delegate`). From then on, a write the node's key can't pay for is signed as an `Execute` of
//! `UnbrowseAccount` (the calls, its nonce, a deadline) and handed to the sponsor, which submits it to the key's own
//! address, where the calls run with the key as their sender (`relay`). The sponsor pays only for the calls its terms
//! list (`Terms::allowlist`) and within a budget for each owner; anything else still needs the node's own gas, and the
//! node says so without asking. This happens in the write layer (`rpc::mined!`), so no code that makes a write knows
//! whether it was sponsored.
//!
//! What the node trusts is its own: it signs an authorization only for the delegate the network's file names
//! (`Deployment::delegate`), and terms that name another delegate, Settlement or registry than the network's are
//! refused. A relayed write counts as made only once its receipt shows the batch it signed ran at its own address.
//! The sponsor is the site's (`link::sites`): `{site}/sponsor`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use alloy::eips::eip7702::Authorization;
use alloy::primitives::{Address, Bytes, FixedBytes, B256, U256};
use alloy::providers::{PendingTransactionBuilder, Provider};
use alloy::rpc::types::TransactionReceipt;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use alloy::sol_types::{SolEvent, SolStruct};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unbrowse_core::KeyStore;

use crate::chain::UnbrowseAccount;
use crate::rpc::ProviderBuilder;
use crate::{arc, chain, store};

/// What the node's key signs for a batch the sponsor submits: `UnbrowseAccount`'s EIP-712 `Execute`.
mod typed {
    alloy::sol! {
        struct Call { address to; uint256 value; bytes data; }
        struct Execute { Call[] calls; uint256 nonce; uint256 deadline; }
    }
}

/// How long a signed batch stays good: long enough for the sponsor to simulate it and get it mined, short enough that
/// one it never sent can't be sent much later.
const DEADLINE: u64 = 10 * 60;
/// How long the sponsor's terms are kept before they are read again, and how long a sponsor that couldn't be read or
/// whose terms were refused is left before it is asked again: every write a node short of gas makes asks for them,
/// and a site that is down shouldn't hold each one up.
const TERMS_FOR: Duration = Duration::from_secs(5 * 60);
const NO_TERMS_FOR: Duration = Duration::from_secs(60);
/// How long one request to the sponsor may take.
const REQUEST: Duration = Duration::from_secs(30);

/// A call the sponsor pays for: a contract and one of its functions, by selector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Allowed {
    pub to: Address,
    pub selector: FixedBytes<4>,
    #[serde(default)]
    pub name: String,
}

/// The sponsor's terms (`GET {site}/sponsor/v1/terms`): the chain and contracts it pays on, the credit and gas budget
/// each sign-up gets, and the calls it pays for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terms {
    #[serde(deserialize_with = "number")]
    pub chain_id: u64,
    pub delegate: Address,
    pub settlement: Address,
    pub registry: Address,
    pub credit_usdc: f64,
    pub budget_usdc: f64,
    pub allowlist: Vec<Allowed>,
    pub enabled: bool,
}

/// A whole number written as a JSON number or as a decimal or 0x string.
fn number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().ok_or_else(|| serde::de::Error::custom("not a whole number")),
        Value::String(s) => match s.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16),
            None => s.parse(),
        }
        .map_err(serde::de::Error::custom),
        _ => Err(serde::de::Error::custom("not a number")),
    }
}

impl Terms {
    /// The call the sponsor pays for that this one is, if any: to a contract it lists, with one of its selectors.
    pub fn allows(&self, to: Address, data: &[u8]) -> Option<&Allowed> {
        let selector = data.get(..4)?;
        self.allowlist.iter().find(|a| a.to == to && a.selector.as_slice() == selector)
    }

    /// Terms the node can act on, on `net` with the deployment `d`: the sponsor is on, and names the network's own
    /// chain, delegate, Settlement and registry. The node signs an authorization only for the network's delegate, so
    /// terms naming any other are refused, never followed.
    fn check(self, net: &arc::Network, d: &chain::Deployment) -> Result<Terms, String> {
        if !self.enabled {
            return Err("the sponsor is off".into());
        }
        if self.chain_id != net.chain_id {
            return Err(format!("the sponsor pays on chain {}, not {} ({})", self.chain_id, net.name, net.chain_id));
        }
        if d.delegate.is_zero() {
            return Err(format!("the {} network file names no delegate for sponsored writes; update the node", net.name));
        }
        for (what, theirs, ours) in [("delegate", self.delegate, d.delegate), ("Settlement", self.settlement, d.settlement), ("registry", self.registry, net.identity)] {
            if theirs != ours {
                return Err(format!("the sponsor names {theirs:#x} as {what}, but the {} network's is {ours:#x}", net.name));
            }
        }
        Ok(self)
    }
}

/// What the node keeps about its sponsor on a live network: the site it signed up through, and the gas the sponsor
/// has paid for it, read from the receipts of what it sent.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    site: Option<String>,
    #[serde(default)]
    delegate_tx: Option<String>,
    /// The gas the sponsor paid for this node, in wei of the chain's native coin: each receipt's `gasUsed` times its
    /// `effectiveGasPrice`, as the sponsor charges it.
    #[serde(default)]
    spent: U256,
    #[serde(default)]
    writes: u64,
    /// Why the sponsor last refused a write, as it said it.
    #[serde(default)]
    refused: Option<String>,
}

fn state_path(net: &arc::Network) -> std::path::PathBuf {
    store::home().join(net.name).join("sponsor.json")
}

/// One writer at a time for the state file.
static STATE: Mutex<()> = Mutex::new(());

fn load(net: &arc::Network) -> State {
    let _one = STATE.lock().unwrap_or_else(|e| e.into_inner());
    store::read_json(&state_path(net))
}

fn change(net: &arc::Network, f: impl FnOnce(&mut State)) {
    let _one = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s: State = store::read_json(&state_path(net));
    f(&mut s);
    if let Err(e) = store::write_json(&state_path(net), &s) {
        eprintln!("sponsor: {e}");
    }
}

/// Remembers the site the owner signed up through: its sponsor is the one that pays.
pub fn remember_site(site: &str) {
    if let Some(l) = chain::live() {
        change(l.net, |s| s.site = Some(site.to_string()));
    }
}

/// The sponsor's base URL: the signed-up site's, else the first site's.
fn base(net: &arc::Network) -> String {
    let site = load(net).site.unwrap_or_else(|| crate::link::sites()[0].clone());
    format!("{site}/sponsor/v1")
}

static TERMS: Mutex<Option<(String, Instant, Result<Terms, String>)>> = Mutex::new(None);

/// The sponsor's terms for the live network the node is on, read at most every few minutes and checked against the
/// network's own file (`Terms::check`).
pub async fn terms() -> Result<Terms, String> {
    let l = chain::live().ok_or("sponsored writes are for a live network; the devnet pays its own gas")?;
    let url = format!("{}/terms", base(l.net));
    if let Some((u, at, t)) = TERMS.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if u == url && at.elapsed() < if t.is_ok() { TERMS_FOR } else { NO_TERMS_FOR } {
            return t;
        }
    }
    let read = async {
        let d = chain::network_file(l.net)?.deployment.ok_or_else(|| format!("Settlement isn't deployed on {} yet", l.net.name))?;
        let got = reqwest::Client::new().get(&url).timeout(REQUEST).send().await.map_err(|e| format!("the sponsor at {url} didn't answer: {e}"))?;
        if !got.status().is_success() {
            return Err(format!("the sponsor at {url} answered {}", got.status()));
        }
        let t: Terms = got.json().await.map_err(|e| format!("the sponsor's terms at {url} don't read: {e}"))?;
        t.check(l.net, &d)
    };
    let t = read.await;
    *TERMS.lock().unwrap_or_else(|e| e.into_inner()) = Some((url, Instant::now(), t.clone()));
    t
}

/// The code an account delegated to `delegate` under EIP-7702 carries.
fn delegation_code(delegate: Address) -> Vec<u8> {
    [&[0xef, 0x01, 0x00][..], delegate.as_slice()].concat()
}

/// Whether `who`'s code is a delegation to `delegate`.
pub async fn delegated(p: &impl Provider, who: Address, delegate: Address) -> Result<bool, String> {
    let code = p.get_code_at(who).await.map_err(|e| e.to_string())?;
    Ok(code.as_ref() == delegation_code(delegate).as_slice())
}

/// The sponsor's own word on what is left of this node's budget, in USDC, and when it said it: from
/// `GET /terms?node=` or a 402's `left_usdc`.
static LEFT: Mutex<Option<(Address, Instant, f64)>> = Mutex::new(None);
/// How long the sponsor's word on the budget is kept before it is asked again.
const LEFT_FOR: Duration = Duration::from_secs(30);

fn heard_left(me: Address, usdc: f64) {
    *LEFT.lock().unwrap_or_else(|e| e.into_inner()) = Some((me, Instant::now(), usdc));
}

/// The sponsor's budget left for `me`, in wei of the chain's native coin: what the sponsor says (`left_usdc` on
/// `GET /terms?node=`, kept a few seconds), or, when it doesn't say, what its terms give a sign-up less the gas the
/// node's own receipts show it paid.
async fn left(net: &arc::Network, t: &Terms, me: Address) -> U256 {
    let kept = LEFT.lock().unwrap_or_else(|e| e.into_inner()).filter(|(who, at, _)| *who == me && at.elapsed() < LEFT_FOR).map(|(_, _, l)| l);
    let said = match kept {
        Some(l) => Some(l),
        None => {
            let url = format!("{}/terms?node={me:#x}", base(net));
            let got = reqwest::Client::new().get(&url).timeout(Duration::from_secs(5)).send().await.ok();
            let answer: Option<Value> = match got.filter(|r| r.status().is_success()) {
                Some(r) => r.json().await.ok(),
                None => None,
            };
            let l = answer.and_then(|a| a["left_usdc"].as_f64());
            if let Some(l) = l {
                heard_left(me, l);
            }
            l
        }
    };
    match said {
        Some(l) => chain::gas_units(l),
        None => chain::gas_units(t.budget_usdc).saturating_sub(load(net).spent),
    }
}

/// The budget the sponsor has left for `me`, in wei, when it would pay for a call to `to` with `selector` now: the
/// node is on a live network, delegated, the call is on the sponsor's list, and some budget is left. `None` otherwise,
/// and whenever the sponsor or the chain doesn't answer.
pub async fn budget_for(me: Address, to: Address, selector: FixedBytes<4>) -> Option<U256> {
    let l = chain::live()?;
    let t = terms().await.ok()?;
    t.allows(to, selector.as_slice())?;
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    if !delegated(&p, me, t.delegate).await.ok()? {
        return None;
    }
    Some(left(l.net, &t, me).await).filter(|b| !b.is_zero())
}

/// Whether the sponsor would pay for the write `call`, which `me` can't pay for (`short`, as the owner is told it):
/// the reason it wouldn't when it wouldn't. Asked before a write is sized (a claim's batch), so nothing is sent.
pub async fn would_relay<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address, short: String) -> Result<(), String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let l = chain::live().ok_or_else(|| short.clone())?;
    let t = terms().await.map_err(|e| format!("{short}; and the sponsor can't pay it: {e}"))?;
    let (to, value, data) = target(call)?;
    allowed(&t, &short, to, value, &data)?;
    if !delegated(&call.provider, me, t.delegate).await? {
        return Err(not_set_up(&short));
    }
    let gas = call.clone().from(me).estimate_gas().await.map_err(|e| e.to_string())?;
    let price = call.provider.get_gas_price().await.map_err(|e| e.to_string())?;
    let cost = U256::from(gas) * U256::from(price);
    let left = left(l.net, &t, me).await;
    if cost > left {
        return Err(format!("{short}; the sponsor's budget for this node has {} USDC left for gas and the write needs about {}", chain::gas_f(left), chain::gas_f(cost)));
    }
    Ok(())
}

/// Where a write goes, what it sends with it, and its calldata.
fn target<P, D>(call: &alloy::contract::CallBuilder<P, D>) -> Result<(Address, U256, Bytes), String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let req: &alloy::rpc::types::TransactionRequest = call.as_ref();
    let to = req.to.and_then(|k| k.to().copied()).ok_or("deploying a contract needs the node's own gas: the sponsor pays only for calls")?;
    Ok((to, req.value.unwrap_or_default(), call.calldata().clone()))
}

/// The entry of the sponsor's list this call is, or why it isn't one the sponsor pays for.
fn allowed<'t>(t: &'t Terms, short: &str, to: Address, value: U256, data: &[u8]) -> Result<&'t Allowed, String> {
    let selector = data.get(..4).map(|s| format!("0x{}", hex::encode(s))).unwrap_or_else(|| "no function".into());
    let refused = || format!("{short}: the sponsor pays only for the node's own Unbrowse actions, and this write ({selector} on {to:#x}) isn't one of them, so it needs the node's own gas");
    if !value.is_zero() {
        return Err(refused());
    }
    t.allows(to, data).ok_or_else(refused)
}

fn not_set_up(short: &str) -> String {
    format!("{short}; the sponsor pays for it once this node is set up for sponsored writes (`unbrowse-node start-funds`)")
}

/// The EIP-712 digest `key` signs for `calls` run at its own address `me` on `chain_id`, under `nonce`, good until
/// `deadline`: `UnbrowseAccount`'s `Execute`.
pub fn execute_digest(chain_id: u64, me: Address, calls: &[typed::Call], nonce: U256, deadline: U256) -> B256 {
    let domain = alloy::sol_types::Eip712Domain::new(Some("UnbrowseAccount".into()), Some("1".into()), Some(U256::from(chain_id)), Some(me), None);
    typed::Execute { calls: calls.to_vec(), nonce, deadline }.eip712_signing_hash(&domain)
}

/// Sends the write `call`, which the node's key `key` can't pay for (`short`), through the sponsor, and waits a bounded
/// time for its receipt, as `rpc::mined!` does for a write the node sends itself. Only a call on the sponsor's list,
/// sending no value, from a key already delegated; anything else is refused here, saying it needs the node's own gas,
/// and the sponsor is never asked. Its refusals come back with its own numbers: out of budget, not allowed, or a
/// nonce or deadline it couldn't take (asked once more, at the nonce the chain has then).
pub async fn relay<P, D>(call: &alloy::contract::CallBuilder<P, D>, key: &PrivateKeySigner, short: String) -> Result<TransactionReceipt, String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let me = key.address();
    let l = chain::live().ok_or_else(|| short.clone())?;
    let t = terms().await.map_err(|e| format!("{short}; and the sponsor can't pay it: {e}"))?;
    let (to, value, data) = target(call)?;
    let what = allowed(&t, &short, to, value, &data)?.name.clone();
    let p = &call.provider;
    if !delegated(p, me, t.delegate).await? {
        return Err(not_set_up(&short));
    }
    let calls = vec![typed::Call { to, value, data: data.clone() }];
    let account = UnbrowseAccount::new(me, p);
    let url = format!("{}/relay", base(l.net));
    let mut tried = 0;
    let (tx, nonce) = loop {
        tried += 1;
        let nonce = account.nonce().call().await.map_err(|e| format!("reading the account's nonce: {e}"))?;
        let now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.map(|b| b.header.timestamp).unwrap_or(0);
        let deadline = U256::from(now.max(store::now()) + DEADLINE);
        let sig = key.sign_hash_sync(&execute_digest(l.net.chain_id, me, &calls, nonce, deadline)).map_err(|e| e.to_string())?;
        let body = json!({
            "node": format!("{me:#x}"),
            "calls": calls.iter().map(|c| json!({ "to": format!("{:#x}", c.to), "value": format!("{:#x}", c.value), "data": c.data.to_string() })).collect::<Vec<_>>(),
            "deadline": deadline.to::<u64>(),
            "signature": format!("0x{}", hex::encode(sig.as_bytes())),
        });
        let got = reqwest::Client::new().post(&url).json(&body).timeout(REQUEST).send().await.map_err(|e| format!("{short}; the sponsor at {url} didn't answer: {e}"))?;
        let status = got.status().as_u16();
        let answer: Value = got.json().await.unwrap_or(Value::Null);
        match status {
            200 => {
                let tx: B256 = answer["tx"].as_str().and_then(|h| h.parse().ok()).ok_or_else(|| format!("the sponsor's answer names no transaction: {answer}"))?;
                break (tx, nonce);
            }
            409 if tried < 2 => continue,
            _ => {
                let why = said(&answer);
                change(l.net, |s| s.refused = Some(why.clone()));
                if let Some(left) = answer["left_usdc"].as_f64() {
                    heard_left(me, left);
                }
                let numbers = match (answer["need_usdc"].as_f64(), answer["left_usdc"].as_f64()) {
                    (Some(need), Some(left)) => format!("it needs about {need} USDC of gas and {left} is left"),
                    _ => why.clone(),
                };
                return Err(match status {
                    402 => format!("{short}; the sponsor's budget doesn't cover {what}: {numbers}"),
                    403 => format!("{short}; the sponsor won't pay for {what}: {why}"),
                    409 => format!("{short}; the sponsor couldn't take the signed {what} (nonce or deadline): {why}"),
                    s => format!("{short}; the sponsor answered {s} for {what}: {why}"),
                });
            }
        }
    };
    let receipt = PendingTransactionBuilder::new(p.root().clone(), tx).with_timeout(Some(crate::rpc::RECEIPT_TIMEOUT)).get_receipt().await.map_err(|e| e.to_string())?;
    // The sponsor names a transaction; it counts as this write only if it is the batch the key signed, run at the key's
    // own address. A reverted one has no logs: it reverted, and the caller hears so.
    if receipt.to != Some(me) {
        return Err(format!("the sponsor named a transaction to {:?}, not to this node's address", receipt.to));
    }
    let ran = receipt.inner.logs().iter().any(|log| log.address() == me && UnbrowseAccount::Executed::decode_log(&log.inner).is_ok_and(|e| e.nonce == nonce));
    if receipt.status() && !ran {
        return Err("the sponsor's transaction didn't run the batch this node signed".into());
    }
    let cost = U256::from(receipt.gas_used) * U256::from(receipt.effective_gas_price);
    change(l.net, |s| {
        s.spent = s.spent.saturating_add(cost);
        s.writes += 1;
        s.refused = None;
    });
    // What the sponsor says is left has changed: asked again next time.
    *LEFT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(receipt)
}

/// What the sponsor said, as one line.
fn said(answer: &Value) -> String {
    match answer {
        Value::Null => "no reason given".into(),
        Value::Object(o) => o.get("error").and_then(Value::as_str).map(|e| {
            let rest: serde_json::Map<String, Value> = o.iter().filter(|(k, _)| *k != "error").map(|(k, v)| (k.clone(), v.clone())).collect();
            if rest.is_empty() { e.to_string() } else { format!("{e} ({})", Value::Object(rest)) }
        }).unwrap_or_else(|| answer.to_string()),
        other => other.to_string(),
    }
}

/// The 7702 authorization the sponsor submits, as it reads it.
fn authorization_json(a: &alloy::eips::eip7702::SignedAuthorization) -> Value {
    json!({
        "chain_id": a.chain_id().to::<u64>(),
        "address": format!("{:#x}", a.address()),
        "nonce": a.nonce(),
        "y_parity": a.y_parity(),
        "r": format!("{}", B256::from(a.r())),
        "s": format!("{}", B256::from(a.s())),
    })
}

/// Sets the node's key up for sponsored writes once its owner has signed up: signs an EIP-7702 authorization for the
/// network's delegate at the key's nonce now, has the sponsor submit it, and waits until the chain shows the
/// delegation. The sign-up happens in the owner's browser just after the link, so a sponsor that doesn't take the
/// authorization yet is asked again until `bound` runs out. The transaction, or `None` when the key was already set
/// up.
pub async fn delegate(keys: &(dyn KeyStore + Sync), bound: Duration) -> Result<Option<String>, String> {
    let l = chain::live().ok_or("sponsored writes are for a live network")?;
    let t = terms().await?;
    let key = chain::owner_signer(keys)?;
    let me = key.address();
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    if delegated(&p, me, t.delegate).await? {
        return Ok(None);
    }
    if p.get_code_at(t.delegate).await.map_err(|e| e.to_string())?.is_empty() {
        return Err(format!("there's no delegate contract at {:#x} on {}", t.delegate, l.net.name));
    }
    let url = format!("{}/delegate", base(l.net));
    let started = Instant::now();
    let mut why = String::from("the sponsor didn't take the authorization in time");
    let mut sent: Option<Option<String>> = None;
    while sent.is_none() && started.elapsed() < bound {
        let nonce = p.get_transaction_count(me).await.map_err(|e| e.to_string())?;
        let auth = Authorization { chain_id: U256::from(l.net.chain_id), address: t.delegate, nonce };
        let sig = key.sign_hash_sync(&auth.signature_hash()).map_err(|e| e.to_string())?;
        let body = json!({ "node": format!("{me:#x}"), "authorization": authorization_json(&auth.into_signed(sig)) });
        match reqwest::Client::new().post(&url).json(&body).timeout(REQUEST).send().await {
            Ok(r) if r.status().is_success() => {
                let answer: Value = r.json().await.unwrap_or(Value::Null);
                sent = Some(answer["tx"].as_str().map(String::from));
            }
            Ok(r) => {
                let status = r.status();
                why = format!("the sponsor answered {status}: {}", said(&r.json().await.unwrap_or(Value::Null)));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err(e) => {
                why = format!("the sponsor at {url} didn't answer: {e}");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
    let Some(tx) = sent else { return Err(why) };
    // Taken: the transaction is mined in a block or two.
    let mined = Instant::now();
    while mined.elapsed() < crate::rpc::RECEIPT_TIMEOUT {
        if delegated(&p, me, t.delegate).await? {
            // The authorization's gas is counted against the same budget, as far as the node can tell.
            let receipt = match tx.as_deref().and_then(|h| h.parse::<B256>().ok()) {
                Some(h) => p.get_transaction_receipt(h).await.ok().flatten(),
                None => None,
            };
            let cost = receipt.map(|r| U256::from(r.gas_used) * U256::from(r.effective_gas_price)).unwrap_or_default();
            change(l.net, |s| {
                s.delegate_tx = tx.clone();
                s.spent = s.spent.saturating_add(cost);
            });
            return Ok(tx);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(format!("the sponsor took the authorization ({}) but the chain doesn't show the delegation yet", tx.unwrap_or_default()))
}

/// Where the node stands with its sponsor, for `funding`: whether its key is set up, its fee credit, the gas budget
/// the sponsor gives and what is left of it, and how many writes it paid for. `null` off a live network.
pub async fn status(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Value {
    let Some(l) = chain::live() else { return Value::Null };
    let Ok(me) = chain::owner_address(keys) else { return Value::Null };
    let st = load(l.net);
    let credit = chain::credit_of(chain, me).await.ok();
    let (terms, error) = match terms().await {
        Ok(t) => (Some(t), None),
        Err(e) => (None, Some(e)),
    };
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    let delegated = match &terms {
        Some(t) => delegated(&p, me, t.delegate).await.unwrap_or(false),
        None => false,
    };
    let budget_left = match &terms {
        Some(t) => Some(chain::gas_f(left(l.net, t, me).await)),
        None => None,
    };
    json!({
        "site": base(l.net).trim_end_matches("/v1").to_string(),
        "enabled": terms.is_some(),
        "delegated": delegated,
        "credit_usdc": credit,
        "budget_usdc": terms.as_ref().map(|t| t.budget_usdc),
        "budget_left_usdc": budget_left,
        "writes": st.writes,
        "pays_for": terms.as_ref().map(|t| t.allowlist.iter().map(|a| a.name.clone()).collect::<Vec<_>>()),
        "refused": st.refused,
        "error": error,
    })
}

#[cfg(test)]
pub(crate) fn forget_terms() {
    *TERMS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *LEFT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::sol_types::SolCall;
    use chain::LeanSettlement as S;
    use crate::erc8004::IdentityRegistry as R;

    fn terms(delegate: Address, settlement: Address) -> Terms {
        Terms {
            chain_id: arc::ARC_TESTNET.chain_id,
            delegate,
            settlement,
            registry: arc::ARC_TESTNET.identity,
            credit_usdc: 0.5,
            budget_usdc: 0.25,
            allowlist: vec![Allowed { to: settlement, selector: S::listEntryCall::SELECTOR.into(), name: "listEntry".into() }],
            enabled: true,
        }
    }

    /// The node signs an authorization only for the delegate its network's file names: terms naming another delegate,
    /// another Settlement, another registry or another chain are refused, never followed.
    #[test]
    fn terms_naming_anything_but_the_networks_own_contracts_are_refused() {
        let net = &arc::ARC_TESTNET;
        let (delegate, settlement) = (Address::repeat_byte(0xde), Address::repeat_byte(0x5e));
        let d = chain::Deployment { settlement, delegate, chain_id: net.chain_id, ..Default::default() };
        assert!(terms(delegate, settlement).check(net, &d).is_ok());
        let e = terms(Address::repeat_byte(0xba), settlement).check(net, &d).unwrap_err();
        assert!(e.contains("as delegate"), "{e}");
        assert!(terms(delegate, Address::repeat_byte(1)).check(net, &d).unwrap_err().contains("as Settlement"));
        let mut t = terms(delegate, settlement);
        t.registry = Address::repeat_byte(2);
        assert!(t.check(net, &d).unwrap_err().contains("as registry"));
        let mut t = terms(delegate, settlement);
        t.chain_id = 1;
        assert!(t.check(net, &d).unwrap_err().contains("chain 1"));
        let mut t = terms(delegate, settlement);
        t.enabled = false;
        assert!(t.check(net, &d).is_err());
        let none = chain::Deployment { delegate: Address::ZERO, ..d };
        assert!(terms(delegate, settlement).check(net, &none).unwrap_err().contains("names no delegate"));
    }

    /// A call is the sponsor's to pay only when both its contract and its function are on the list, and it sends no
    /// value: the same function on another contract, or another function on the same one, is not.
    #[test]
    fn a_call_is_sponsored_only_for_a_listed_contract_and_function_with_no_value() {
        let (delegate, settlement) = (Address::repeat_byte(0xde), Address::repeat_byte(0x5e));
        let t = terms(delegate, settlement);
        let list = S::listEntryCall { entryId: FixedBytes::ZERO, domain: "a.example".into(), description: "x".into() }.abi_encode();
        let withdraw = S::requestWithdrawCall { amount: U256::from(1) }.abi_encode();
        assert_eq!(allowed(&t, "short", settlement, U256::ZERO, &list).map(|a| a.name.clone()), Ok("listEntry".into()));
        assert!(allowed(&t, "short", Address::repeat_byte(9), U256::ZERO, &list).unwrap_err().contains("needs the node's own gas"));
        assert!(allowed(&t, "short", settlement, U256::ZERO, &withdraw).unwrap_err().contains(&format!("0x{}", hex::encode(S::requestWithdrawCall::SELECTOR))));
        assert!(allowed(&t, "short", settlement, U256::from(1), &list).is_err(), "a call that sends value");
        assert!(allowed(&t, "short", settlement, U256::ZERO, &[]).is_err(), "no function at all");
    }

    /// Terms the sponsor writes with its chain ID as a string read the same.
    #[test]
    fn terms_read_with_the_chain_id_as_a_number_or_a_string() {
        let t: Terms = serde_json::from_value(json!({ "chain_id": "5042002", "delegate": format!("{:#x}", Address::ZERO), "settlement": format!("{:#x}", Address::ZERO),
            "registry": format!("{:#x}", Address::ZERO), "credit_usdc": 0.5, "budget_usdc": 0.25, "enabled": true,
            "allowlist": [{ "to": format!("{:#x}", Address::ZERO), "selector": "0x12345678", "name": "x" }] })).unwrap();
        assert_eq!((t.chain_id, t.allowlist[0].selector), (5042002, FixedBytes::from([0x12, 0x34, 0x56, 0x78])));
    }

    /// Every call the node makes for itself that the sponsor should pay for: the identity's three writes and the
    /// Settlement writes the node sends on its own key, and none that moves the owner's money in or out.
    fn the_allowlist(settlement: Address) -> Vec<(Address, [u8; 4], &'static str)> {
        let reg = arc::ARC_TESTNET.identity;
        vec![
            (reg, R::registerCall::SELECTOR, "register"),
            (reg, R::setMetadataCall::SELECTOR, "setMetadata"),
            (reg, R::setAgentURICall::SELECTOR, "setAgentURI"),
            (settlement, S::listEntryCall::SELECTOR, "listEntry"),
            (settlement, S::delistEntryCall::SELECTOR, "delistEntry"),
            (settlement, S::postRootCall::SELECTOR, "postRoot"),
            (settlement, S::setFeeCall::SELECTOR, "setFee"),
            (settlement, S::claimCall::SELECTOR, "claim"),
            (settlement, S::claimBatchCall::SELECTOR, "claimBatch"),
            (settlement, S::holdRouteCall::SELECTOR, "holdRoute"),
            (settlement, S::releaseHoldCall::SELECTOR, "releaseHold"),
            (settlement, S::withdrawVestedCall::SELECTOR, "withdrawVested"),
            (settlement, S::authorizeAgentCall::SELECTOR, "authorizeAgent"),
            (settlement, S::revokeAgentCall::SELECTOR, "revokeAgent"),
        ]
    }

    /// A route a node can share: one public call, its session left to the caller's jar.
    fn shareable(port: u16) -> store::Route {
        let mut r: store::Route = serde_json::from_value(json!({
            "id": "route-items", "site": "shop.localtest.me", "what": "Search items", "method": "GET", "path": "/api/items",
            "root": format!("http://shop.localtest.me:{port}/?q=lamps"), "inputs": [{ "name": "q", "secret": false, "default": "lamps" }],
            "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": format!("http://shop.localtest.me:{port}/api/items?q={{q}}"),
                "needs_browser": false, "response_shape": { "items": [{ "id": "number", "name": "string" }] },
                "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamps" },
                           { "loc": { "in": "cookie", "key": "sid" }, "class": "minted", "name": "sid" }] }] }
        }))
        .unwrap();
        r.stats.passed_at(store::now());
        r
    }

    /// A new owner starts with no gas and no USDC: on a live network (Arc testnet's ID, on a local Anvil with the real
    /// contracts and a stand-in registry that mints as Arc's does), the node's sign-in signs the owner up with the
    /// sponsor, which grants a fee credit; the node has its key delegated, and with no gas of its own registers its
    /// ERC-8004 identity, lists a route and authorises an agent key, each write paid by the sponsor. The credit pays
    /// the agent's fetch: the claim draws on it, never on a deposit. A write the sponsor doesn't pay for is refused
    /// without asking it, and one past the budget is refused with the sponsor's numbers. The node never holds USDC.
    /// `cargo test -p unbrowse-node-app sponsor -- --ignored --nocapture` (needs Anvil).
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn a_node_with_no_gas_starts_through_the_sponsor() {
        use crate::testchain;
        let _one = testchain::one_at_a_time().await;
        let home = testchain::home("sponsored");
        let net = &arc::ARC_TESTNET;
        let anvil = testchain::Anvil::start(net.chain_id).await;
        anvil.with_registry().await;
        let circle = chain::stand_in_usdc(&anvil.url(), net.usdc, 6).await;
        let _env = testchain::Env::set(&[("UNBROWSE_CHAIN", net.name.into()), ("UNBROWSE_RPC", anvil.url())]);
        forget_terms();

        // The operator deploys the network's contracts and its delegate, and records them in the network's file.
        let op = testchain::node("operator");
        let op_addr = chain::owner_address(op.keys.as_ref()).unwrap();
        anvil.fund(op_addr).await;
        chain::mint_stand_in(&anvil.url(), &circle, net.usdc, op_addr, 2_000.0).await;
        let Ok(chain::Mode::Live(l)) = chain::chosen() else { panic!("arc-testnet") };
        let (_, file) = chain::deploy_shared(&l, op.keys.as_ref(), Some(chain::PoolSeed { usdc: 1_000.0, unb: 1_000.0 })).await.expect("deployed");
        let (settlement, delegate) = file.deployment.as_ref().map(|d| (d.settlement, d.delegate)).unwrap();
        assert!(!delegate.is_zero(), "the deploy puts the account delegate beside Settlement");
        op.chain.start().await.unwrap();

        // The site's sponsor, its gas and the USDC it funds credits from.
        let sponsor = testchain::Sponsor::start(anvil.url(), delegate, settlement, 0.5, 0.25, the_allowlist(settlement)).await;
        anvil.fund(sponsor.key.address()).await;
        chain::mint_stand_in(&anvil.url(), &circle, net.usdc, sponsor.key.address(), 100.0).await;
        let _site = testchain::Env::set(&[("UNBROWSE_SITE", sponsor.site.clone())]);

        // The new owner's node: no gas, no USDC.
        let node = testchain::node("sponsored");
        node.chain.start().await.expect("the live chain").expect("Settlement");
        let keys = node.keys.as_ref();
        let me = chain::owner_address(keys).unwrap();
        let read = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        assert_eq!(read.get_balance(me).await.unwrap(), U256::ZERO);
        let f = crate::link::funding(&node).await.unwrap();
        assert_eq!(f["short"]["chain_id"], net.chain_id, "{f}");
        assert_eq!((f["sponsor"]["enabled"].clone(), f["sponsor"]["delegated"].clone()), (json!(true), json!(false)), "{f}");
        // Before it signs up, a write is refused and the sponsor isn't asked: the key isn't set up.
        let e = crate::erc8004::ensure(&node.chain, keys, "sponsored node").await.unwrap_err();
        assert!(e.contains("start-funds"), "{e}");

        // The owner signs in: the page signs them up, the node has its key delegated.
        {
            let mut st = sponsor.state.lock().unwrap();
            st.node = Some(format!("{me:#x}"));
            st.owner = Some(PrivateKeySigner::random());
        }
        let woken = crate::link::FUNDED.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        let started = crate::link::start(&node).await.unwrap();
        assert!(started["url"].as_str().unwrap().ends_with(&format!("&sponsor={}", net.chain_id)), "{started}");
        assert!(tokio::time::timeout(Duration::from_secs(90), woken).await.is_ok(), "what waited on gas is woken");
        let st = crate::link::status(&node).unwrap();
        assert_eq!(st["funds"], "arrived", "{st}");
        assert!(delegated(&read, me, delegate).await.unwrap());
        // What the node signs is what the account checks.
        let calls = vec![typed::Call { to: settlement, value: U256::ZERO, data: Bytes::from_static(&[1, 2, 3, 4]) }];
        let theirs = UnbrowseAccount::new(me, &read)
            .executeDigest(calls.iter().map(|c| UnbrowseAccount::Call { to: c.to, value: c.value, data: c.data.clone() }).collect(), U256::from(7), U256::from(99))
            .call()
            .await
            .unwrap();
        assert_eq!(execute_digest(net.chain_id, me, &calls, U256::from(7), U256::from(99)), theirs);
        assert_eq!(chain::credit_of(&node.chain, me).await.unwrap(), 0.5, "the sign-up's fee credit");
        assert_eq!(chain::spendable_usdc(&node.chain, me).await.unwrap(), 0.5, "agents can spend the credit");
        assert_eq!(crate::top_up(&node).await, false, "the credit covers the deposit floor, and there's no USDC to move");

        // With no gas of its own, the node registers its identity and lists a route, paid by the sponsor.
        let r = crate::erc8004::ensure(&node.chain, keys, "sponsored node").await.expect("the identity, sponsored");
        let reg = R::new(net.identity, &read);
        assert_eq!(reg.ownerOf(r.agent_id.parse().unwrap()).call().await.unwrap(), me, "the identity is the node key's own");
        store::save_settings(&store::Settings { share_routes: store::ShareMode::All, ..store::load_settings() }).unwrap();
        store::save_route(&shareable(9)).unwrap();
        assert_eq!(crate::autolist::tick(&node).await, ["route-items"], "a sponsored node isn't held back for gas");
        let listed = chain::entry(&node.chain, "route-items").await.unwrap().expect("listed");
        assert!(listed.live);
        // An agent key the node authorises, sponsored too.
        chain::authorize(&node.chain, keys, 0, 1.0, 0).await.expect("authorised, sponsored");

        // A write the sponsor doesn't pay for is refused here, saying it needs the node's own gas; the sponsor is never
        // asked. Moving money in or out is never sponsored.
        let asked = sponsor.state.lock().unwrap().asked;
        let own = chain::as_signer(chain::owner_signer(keys).unwrap()).await.unwrap();
        let approve: Result<TransactionReceipt, String> = async {
            Ok(crate::rpc::mined!(chain::USDC::new(net.usdc, &own).approve(settlement, U256::MAX), "approving USDC"))
        }
        .await;
        let e = approve.unwrap_err();
        assert!(e.contains("isn't one of them, so it needs the node's own gas"), "{e}");
        let e = chain::deposit(&node.chain, keys, 0.1).await.unwrap_err();
        assert!(e.contains("for gas"), "{e}");
        assert_eq!(sponsor.state.lock().unwrap().asked, asked, "the sponsor wasn't asked");

        // The credit pays a fetch: the agent's paid use of another contributor's entry, claimed from the credit.
        chain::set_fee(&op.chain, op.keys.as_ref(), 0.01, None).await.unwrap();
        chain::list_entry(&op.chain, op.keys.as_ref(), "route-other", "shop.example", "a route").await.unwrap();
        let epoch = chain::current_epoch(&node.chain).await.unwrap();
        let (spent, cap) = chain::agent_spend(&node.chain, keys, 0, epoch).await.unwrap();
        let can = chain::spendable_usdc(&node.chain, me).await.unwrap();
        assert!(chain::reserve(0, epoch, 0.6, spent, 10.0, can).is_err(), "nothing past the credit");
        chain::add_network_receipt(0, epoch, chain::entry_id("route-other"), None, 0.01, true, spent, cap, can).expect("the line, within the credit");
        let tx = chain::claim(&node.chain, keys, 0, epoch, chain::ClaimWhen::Now).await.expect("the claim, sponsored");
        assert!(tx.is_some());
        assert_eq!(chain::credit_of(&node.chain, me).await.unwrap(), 0.49, "the fee came out of the credit");
        let s = S::new(settlement, &read);
        assert_eq!(s.account(me).call().await.unwrap().balance, U256::ZERO, "no deposit was ever made or drawn");
        assert_eq!(read.get_balance(me).await.unwrap(), U256::ZERO, "the node paid no gas");
        assert_eq!(chain::USDC::new(net.usdc, &read).balanceOf(me).call().await.unwrap(), U256::ZERO, "and holds no USDC");

        // Past its budget, the sponsor refuses with its numbers, and the node says so.
        // The budget left is the sponsor's own number (`left_usdc` on `/terms?node=`), not the node's count: here
        // the sponsor has charged 0.01 the node never saw.
        let theirs = {
            let mut st = sponsor.state.lock().unwrap();
            let b = st.budgets.get_mut(&me).unwrap();
            *b = b.saturating_sub(chain::gas_units(0.01));
            chain::gas_f(*b)
        };
        forget_terms();
        let f = crate::link::funding(&node).await.unwrap();
        let left = f["sponsor"]["budget_left_usdc"].as_f64().unwrap();
        assert!((left - theirs).abs() < 1e-12, "the sponsor's {theirs}: {f}");
        assert!(left < 0.24 && left > 0.0, "{f}");
        sponsor.state.lock().unwrap().budgets.insert(me, U256::from(1u64));
        forget_terms();
        let e = chain::set_fee(&node.chain, keys, 0.02, None).await.unwrap_err();
        assert!(e.contains("budget") && e.contains("for gas"), "{e}");
        assert!(e.contains("USDC of gas and 0.000000000000000001 is left"), "the 402's own numbers: {e}");

        let spent = sponsor.state.lock().unwrap().spent.clone();
        println!("what the sponsor paid for (gas used):");
        for (what, gas) in &spent {
            println!("  {what}: {gas}");
        }
        println!("the node's own view: {}", f["sponsor"]);
        crate::chain::forget_live();
        forget_terms();
        drop(node);
        let _ = std::fs::remove_dir_all(&home);
    }
}
