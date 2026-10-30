//! Sponsored actions, as the protocol spec has them (R9.17 to R9.23): on a live network, a new identity's first three
//! writes are gas-sponsored (registering its node, setting its on-chain metadata, its first deposit), and once it has
//! posted the $5.00 eligibility deposit, its own money and kept as its call deposit, it gets $0.10 of trial credit that
//! only route fees can spend. After the three, the node pays its own gas. A new owner is never handed USDC.
//!
//! The node's key keeps its address. Once the owner signs up (the `/link` page, `sponsor=<chain id>`), the node signs an
//! EIP-7702 authorization pointing its key at `UnbrowseAccount`, the network's delegate, and the sponsor submits it and
//! pays for it (`delegate`). Each of the three writes is then signed as one `Execute` of `UnbrowseAccount` (its calls,
//! its nonce, a deadline) and handed to the sponsor, which submits it to the key's own address, where the calls run with
//! the key as their sender (`relay`). A registration may carry its metadata, and a deposit its approval, in the one
//! batch (`rpc::batch`). The sponsor pays only for the calls its terms list (`Terms::allowlist`), each kind of write
//! once; the node uses its sponsored writes for those three whether or not it could pay itself, and pays every other
//! write itself. This happens in the write layer (`rpc::mined!`, `rpc::batch`), so no code that makes a write knows
//! whether it was sponsored.
//!
//! The trial credit is asked for by the node's background pass once its deposit is posted (`credit_tick`); the sponsor
//! checks the deposit and the identity on the chain, never on the node's word.
//!
//! What the node trusts is its own: it signs an authorization only for the delegate the network's file names
//! (`Deployment::delegate`), and terms that name another delegate, Settlement, registry or USDC than the network's are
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
pub(crate) mod typed {
    alloy::sol! {
        struct Call { address to; uint256 value; bytes data; }
        struct Execute { Call[] calls; uint256 nonce; uint256 deadline; }
    }
}

/// How long a signed batch stays good: long enough for the sponsor to simulate it and get it mined, short enough that
/// one it never sent can't be sent much later.
const DEADLINE: u64 = 10 * 60;
/// How long the sponsor's terms are kept before they are read again, and how long a sponsor that couldn't be read or
/// whose terms were refused is left before it is asked again: every write of the three kinds asks for them, and a site
/// that is down shouldn't hold each one up.
const TERMS_FOR: Duration = Duration::from_secs(5 * 60);
const NO_TERMS_FOR: Duration = Duration::from_secs(60);
/// How long one request to the sponsor may take.
const REQUEST: Duration = Duration::from_secs(30);
/// How long a refused ask for the trial credit (no deposit yet, the day's credit given out) waits before the next.
const CREDIT_AGAIN: Duration = Duration::from_secs(10 * 60);

/// The three writes a new identity's gas is paid for (R9.20), each one relayed batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Write {
    /// Registering its node: its ERC-8004 identity.
    Identity,
    /// Setting its on-chain metadata: where its node is, and the block that registered it.
    Metadata,
    /// Its first deposit, with the approval it draws on.
    Deposit,
}

impl Write {
    pub const ALL: [Write; 3] = [Write::Identity, Write::Metadata, Write::Deposit];

    pub fn what(self) -> &'static str {
        match self {
            Write::Identity => "registering its node",
            Write::Metadata => "setting its on-chain metadata",
            Write::Deposit => "its first deposit",
        }
    }

    fn named(s: &str) -> Option<Write> {
        Write::ALL.into_iter().find(|w| serde_json::to_value(w).ok().and_then(|v| v.as_str().map(|n| n == s)).unwrap_or(false))
    }
}

/// Which of the three writes a batch of calls is, by the functions in it (as the sponsor reads it, `kindOf` in the
/// site's worker): a registration, with or without metadata beside it; metadata alone; or a deposit, with or without
/// its approval. `None` for anything else.
pub fn kind_of(names: &[&str]) -> Option<Write> {
    let only = |allowed: &[&str]| names.iter().all(|n| allowed.contains(n));
    if names.contains(&"register") {
        return only(&["register", "setMetadata", "setAgentURI"]).then_some(Write::Identity);
    }
    if names.contains(&"deposit") {
        return only(&["deposit", "approve"]).then_some(Write::Deposit);
    }
    (!names.is_empty() && only(&["setMetadata", "setAgentURI"])).then_some(Write::Metadata)
}

/// A call the sponsor pays for as part of one of the three writes: a contract and one of its functions, by selector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Allowed {
    pub to: Address,
    pub selector: FixedBytes<4>,
    #[serde(default)]
    pub name: String,
}

impl Allowed {
    /// The function's name, without its argument types.
    fn function(&self) -> &str {
        self.name.split('(').next().unwrap_or_default()
    }
}

/// The sponsor's terms (`GET {site}/sponsor/v1/terms`): the chain and contracts it pays on, how many writes a signup's
/// gas is paid for, the trial credit and the deposit that earns it, and the calls those writes may carry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terms {
    #[serde(deserialize_with = "number")]
    pub chain_id: u64,
    pub delegate: Address,
    pub settlement: Address,
    pub registry: Address,
    /// The USDC the deposit is in, whose approval rides with it.
    #[serde(default)]
    pub usdc: Option<Address>,
    #[serde(default = "three")]
    pub writes: u64,
    #[serde(deserialize_with = "amount")]
    pub credit_usdc: f64,
    #[serde(default, deserialize_with = "amount")]
    pub deposit_usdc: f64,
    pub allowlist: Vec<Allowed>,
    pub enabled: bool,
}

fn three() -> u64 {
    Write::ALL.len() as u64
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

/// A sum of USDC written as a JSON number or as a decimal string, as the site's worker writes it.
fn amount<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64().ok_or_else(|| serde::de::Error::custom("not a number")),
        Value::String(s) => s.trim().parse().map_err(serde::de::Error::custom),
        Value::Null => Ok(0.0),
        _ => Err(serde::de::Error::custom("not a sum")),
    }
}

impl Terms {
    /// The call the sponsor pays for that this one is, if any: to a contract it lists, with one of its selectors.
    pub fn allows(&self, to: Address, data: &[u8]) -> Option<&Allowed> {
        let selector = data.get(..4)?;
        self.allowlist.iter().find(|a| a.to == to && a.selector.as_slice() == selector)
    }

    /// Terms the node can act on, on `net` with the deployment `d`: the sponsor is on, and names the network's own
    /// chain, delegate, Settlement, registry and USDC. The node signs an authorization only for the network's delegate,
    /// so terms naming any other are refused, never followed.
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
        let usdc = self.usdc.unwrap_or(d.usdc);
        for (what, theirs, ours) in [("delegate", self.delegate, d.delegate), ("Settlement", self.settlement, d.settlement), ("registry", self.registry, net.identity), ("USDC", usdc, d.usdc)] {
            if theirs != ours {
                return Err(format!("the sponsor names {theirs:#x} as {what}, but the {} network's is {ours:#x}", net.name));
            }
        }
        Ok(self)
    }
}

/// What the node keeps about its sponsor on a live network: the site it signed up through, the writes the sponsor has
/// paid for it and their gas, read from the receipts of what it sent, and its trial credit's grant.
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
    /// The writes the sponsor relayed for this node, by kind: each is paid once.
    #[serde(default)]
    used: Vec<Write>,
    /// Why the sponsor last refused a write, as it said it.
    #[serde(default)]
    refused: Option<String>,
    /// The trial credit's grant, once the sponsor sent it.
    #[serde(default)]
    credit_tx: Option<String>,
    /// Why the sponsor last refused the trial credit, as it said it.
    #[serde(default)]
    credit_refused: Option<String>,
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

/// The sponsor's word on this node (`GET /terms?node=`): whether it signed up, the writes it has left, and the trial
/// credit it still owes it.
#[derive(Clone, Debug, Default, Deserialize)]
struct Standing {
    #[serde(default)]
    signed_up: bool,
    #[serde(default)]
    left: Vec<String>,
    #[serde(default, deserialize_with = "amount")]
    owed_usdc: f64,
}

impl Standing {
    fn left(&self) -> Vec<Write> {
        self.left.iter().filter_map(|k| Write::named(k)).collect()
    }
}

/// The sponsor's word on `me`, and when it said it.
static STANDING: Mutex<Option<(Address, Instant, Standing)>> = Mutex::new(None);
/// How long the sponsor's word is kept before it is asked again.
const STANDING_FOR: Duration = Duration::from_secs(30);

fn forget_standing() {
    *STANDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What the sponsor says of `me`, kept a few seconds; `None` when it doesn't answer.
async fn standing(net: &arc::Network, me: Address) -> Option<Standing> {
    let kept = STANDING.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|(who, at, _)| *who == me && at.elapsed() < STANDING_FOR).map(|(_, _, s)| s);
    if kept.is_some() {
        return kept;
    }
    let url = format!("{}/terms?node={me:#x}", base(net));
    let got = reqwest::Client::new().get(&url).timeout(Duration::from_secs(5)).send().await.ok()?;
    if !got.status().is_success() {
        return None;
    }
    let s: Standing = got.json().await.ok()?;
    *STANDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((me, Instant::now(), s.clone()));
    Some(s)
}

fn used_up(kind: Write, left: &[Write]) -> String {
    if left.is_empty() {
        format!("this node's {} sponsored writes are used: it pays its own gas from here", Write::ALL.len())
    } else {
        format!("this node's sponsored write for {} is used, so this one is paid by the node itself", kind.what())
    }
}

/// Whether the sponsor pays for the batch `calls` that `me` would send now, and as which of the three writes; the
/// reason it doesn't when it doesn't. Asked of every write as it is sent (`rpc::mined!`, `rpc::batch`), so nothing is
/// sent here: on the devnet, and for any call that isn't one of the three writes', it answers at once without asking
/// the sponsor.
pub async fn offer(me: Address, calls: &[(Address, U256, Bytes)]) -> Result<Write, String> {
    let l = chain::live().ok_or("sponsored writes are for a live network")?;
    // Asked of every write: one that can't be part of the three, or a node whose three are made, never waits on the
    // sponsor's terms.
    if load(l.net).used.len() >= Write::ALL.len() {
        return Err(used_up(Write::Identity, &[]));
    }
    if let Some((to, _, data)) = calls.iter().find(|(_, _, data)| !may_be_one(data)) {
        return Err(not_one(*to, data));
    }
    let t = terms().await.map_err(|e| format!("the sponsor can't pay it: {e}"))?;
    let mut names = Vec::new();
    for (to, value, data) in calls {
        names.push(allowed(&t, *to, *value, data)?.function().to_string());
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let kind = kind_of(&names).ok_or_else(|| format!("the sponsor pays for one write at a time, and these calls ({}) aren't one", names.join(", ")))?;
    let st = load(l.net);
    let mut left: Vec<Write> = Write::ALL.into_iter().filter(|w| !st.used.contains(w)).collect();
    if !left.contains(&kind) {
        return Err(used_up(kind, &left));
    }
    match standing(l.net, me).await {
        Some(s) if !s.signed_up => return Err(not_set_up()),
        Some(s) => {
            left.retain(|w| s.left().contains(w));
            if !left.contains(&kind) {
                return Err(used_up(kind, &left));
            }
        }
        None => {}
    }
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    if !delegated(&p, me, t.delegate).await? {
        return Err(not_set_up());
    }
    Ok(kind)
}

/// The same for one write `call`.
pub async fn offers<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address) -> Result<Write, String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let (to, value, data) = target(call)?;
    offer(me, &[(to, value, data)]).await
}

/// Where a write goes, what it sends with it, and its calldata.
pub(crate) fn target<P, D>(call: &alloy::contract::CallBuilder<P, D>) -> Result<(Address, U256, Bytes), String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let req: &alloy::rpc::types::TransactionRequest = call.as_ref();
    let to = req.to.and_then(|k| k.to().copied()).ok_or("deploying a contract needs the node's own gas: the sponsor pays only for calls")?;
    Ok((to, req.value.unwrap_or_default(), call.calldata().clone()))
}

/// Whether a call could be part of one of the three writes at all, by its function alone: the identity's three and the
/// deposit with its approval. The sponsor's own list says which contracts; this only spares every other write a wait.
fn may_be_one(data: &[u8]) -> bool {
    use alloy::sol_types::SolCall;
    use crate::erc8004::IdentityRegistry as R;
    let Some(selector) = data.get(..4) else { return false };
    [R::registerCall::SELECTOR, R::setMetadataCall::SELECTOR, R::setAgentURICall::SELECTOR, chain::USDC::approveCall::SELECTOR, chain::LeanSettlement::depositCall::SELECTOR]
        .iter()
        .any(|s| s.as_slice() == selector)
}

fn not_one(to: Address, data: &[u8]) -> String {
    let selector = data.get(..4).map(|s| format!("0x{}", hex::encode(s))).unwrap_or_else(|| "no function".into());
    format!(
        "the sponsor pays only for a new node's first {} writes ({}), and this one ({selector} on {to:#x}) isn't part of one",
        Write::ALL.len(),
        Write::ALL.map(Write::what).join(", ")
    )
}

/// The entry of the sponsor's list this call is, or why it isn't one the sponsor pays for.
fn allowed<'t>(t: &'t Terms, to: Address, value: U256, data: &[u8]) -> Result<&'t Allowed, String> {
    if !value.is_zero() {
        return Err(not_one(to, data));
    }
    t.allows(to, data).ok_or_else(|| not_one(to, data))
}

fn not_set_up() -> String {
    "the sponsor pays for a new node's first writes once its owner has signed up and its key is set up for them (`unbrowse-node start-funds`)".into()
}

/// The EIP-712 digest `key` signs for `calls` run at its own address `me` on `chain_id`, under `nonce`, good until
/// `deadline`: `UnbrowseAccount`'s `Execute`.
pub fn execute_digest(chain_id: u64, me: Address, calls: &[typed::Call], nonce: U256, deadline: U256) -> B256 {
    let domain = alloy::sol_types::Eip712Domain::new(Some("UnbrowseAccount".into()), Some("1".into()), Some(U256::from(chain_id)), Some(me), None);
    typed::Execute { calls: calls.to_vec(), nonce, deadline }.eip712_signing_hash(&domain)
}

/// How a relay didn't make the write: the sponsor refused it before sending anything, so the node may send it itself;
/// or it was sent and its outcome isn't the write the node signed, so it must not be sent again.
#[derive(Debug)]
pub enum Relayed {
    Refused(String),
    Failed(String),
}

/// Sends `calls`, one of the three writes (`kind`, from `offer`), through the sponsor as one batch the key `key` signs,
/// and waits a bounded time for its receipt, as `rpc::mined!` does for a write the node sends itself. Its refusals come
/// back with the sponsor's own reason; a nonce or deadline it couldn't take is asked once more, at the nonce the chain
/// has then.
pub async fn relay(p: &(impl Provider + Clone), key: &PrivateKeySigner, calls: Vec<(Address, U256, Bytes)>, kind: Write) -> Result<TransactionReceipt, Relayed> {
    let me = key.address();
    let refused = |e: String| Relayed::Refused(e);
    let l = chain::live().ok_or_else(|| refused("sponsored writes are for a live network".into()))?;
    let calls: Vec<typed::Call> = calls.into_iter().map(|(to, value, data)| typed::Call { to, value, data }).collect();
    let account = UnbrowseAccount::new(me, p);
    let url = format!("{}/relay", base(l.net));
    let mut tried = 0;
    let (tx, nonce) = loop {
        tried += 1;
        let nonce = account.nonce().call().await.map_err(|e| refused(format!("reading the account's nonce: {e}")))?;
        let now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| refused(e.to_string()))?.map(|b| b.header.timestamp).unwrap_or(0);
        let deadline = U256::from(now.max(store::now()) + DEADLINE);
        let sig = key.sign_hash_sync(&execute_digest(l.net.chain_id, me, &calls, nonce, deadline)).map_err(|e| refused(e.to_string()))?;
        let body = json!({
            "node": format!("{me:#x}"),
            "calls": calls.iter().map(|c| json!({ "to": format!("{:#x}", c.to), "value": format!("{:#x}", c.value), "data": c.data.to_string() })).collect::<Vec<_>>(),
            "deadline": deadline.to::<u64>(),
            "signature": format!("0x{}", hex::encode(sig.as_bytes())),
        });
        let got = reqwest::Client::new().post(&url).json(&body).timeout(REQUEST).send().await.map_err(|e| refused(format!("the sponsor at {url} didn't answer: {e}")))?;
        let status = got.status().as_u16();
        let answer: Value = got.json().await.unwrap_or(Value::Null);
        match status {
            200 => {
                let tx: B256 = answer["tx"].as_str().and_then(|h| h.parse().ok()).ok_or_else(|| Relayed::Failed(format!("the sponsor's answer names no transaction: {answer}")))?;
                break (tx, nonce);
            }
            409 if tried < 2 => continue,
            _ => {
                let why = said(&answer);
                change(l.net, |s| s.refused = Some(why.clone()));
                forget_standing();
                return Err(refused(match status {
                    402 => format!("the sponsor won't pay for {}: {why}", kind.what()),
                    403 => format!("the sponsor won't pay for {}: {why}", kind.what()),
                    409 => format!("the sponsor couldn't take the signed write for {} (nonce or deadline): {why}", kind.what()),
                    s => format!("the sponsor answered {s} for {}: {why}", kind.what()),
                }));
            }
        }
    };
    let failed = |e: String| Relayed::Failed(e);
    let receipt = PendingTransactionBuilder::new(p.root().clone(), tx).with_timeout(Some(crate::rpc::RECEIPT_TIMEOUT)).get_receipt().await.map_err(|e| failed(e.to_string()))?;
    // The sponsor names a transaction; it counts as this write only if it is the batch the key signed, run at the key's
    // own address. A reverted one has no logs: it reverted, and the caller hears so.
    if receipt.to != Some(me) {
        return Err(failed(format!("the sponsor named a transaction to {:?}, not to this node's address", receipt.to)));
    }
    let ran = receipt.inner.logs().iter().any(|log| log.address() == me && UnbrowseAccount::Executed::decode_log(&log.inner).is_ok_and(|e| e.nonce == nonce));
    if receipt.status() && !ran {
        return Err(failed("the sponsor's transaction didn't run the batch this node signed".into()));
    }
    let cost = U256::from(receipt.gas_used) * U256::from(receipt.effective_gas_price);
    // The sponsor counts a mined write, reverted or not: so does the node.
    change(l.net, |s| {
        s.spent = s.spent.saturating_add(cost);
        s.writes += 1;
        if !s.used.contains(&kind) {
            s.used.push(kind);
        }
        s.refused = None;
    });
    forget_standing();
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
/// up. Setting the key up is how the three writes are paid, not one of them.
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
            let receipt = match tx.as_deref().and_then(|h| h.parse::<B256>().ok()) {
                Some(h) => p.get_transaction_receipt(h).await.ok().flatten(),
                None => None,
            };
            let cost = receipt.map(|r| U256::from(r.gas_used) * U256::from(r.effective_gas_price)).unwrap_or_default();
            change(l.net, |s| {
                s.delegate_tx = tx.clone();
                s.spent = s.spent.saturating_add(cost);
            });
            forget_standing();
            return Ok(tx);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(format!("the sponsor took the authorization ({}) but the chain doesn't show the delegation yet", tx.unwrap_or_default()))
}

/// The eligibility deposit the node is to reach at once with its first deposit, while the sponsor still owes it trial
/// credit (R9.23): a first deposit short of it would earn nothing. `None` off a live network, when the sponsor offers
/// no credit or has granted it all, or doesn't answer.
pub async fn eligibility(me: Address) -> Option<f64> {
    let l = chain::live()?;
    let t = terms().await.ok()?;
    if !(t.credit_usdc > 0.0 && t.deposit_usdc > 0.0) {
        return None;
    }
    let s = standing(l.net, me).await?;
    (s.signed_up && s.owed_usdc > 0.0).then_some(t.deposit_usdc)
}

/// When the node last asked for its trial credit and was refused.
static CREDIT_ASKED: Mutex<Option<Instant>> = Mutex::new(None);

/// Asks the sponsor for the node's trial credit once the node is eligible (R9.21): its owner signed up, the sponsor
/// still owes it credit, its identity is registered and its own deposit is at least the eligibility deposit. Run by
/// the background pass; the sponsor checks the chain itself. The grant's transaction when one was sent.
pub async fn credit_tick(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Option<String> {
    let l = chain::live()?;
    if CREDIT_ASKED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() < CREDIT_AGAIN) {
        return None;
    }
    let me = chain::owner_address(keys).ok()?;
    let need = eligibility(me).await?;
    let deposited = chain::deposit_of(chain, me).await.ok()?;
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    let registered = crate::erc8004::IdentityRegistry::new(l.net.identity, &p).balanceOf(me).call().await.ok()?;
    if deposited + 1e-9 < need || registered.is_zero() {
        return None;
    }
    let url = format!("{}/credit", base(l.net));
    let got = reqwest::Client::new().post(&url).json(&json!({ "node": format!("{me:#x}") })).timeout(Duration::from_secs(90)).send().await.ok()?;
    let status = got.status().as_u16();
    let answer: Value = got.json().await.unwrap_or(Value::Null);
    forget_standing();
    if status == 200 {
        let tx = answer["credit_tx"].as_str().map(String::from);
        change(l.net, |s| {
            s.credit_tx = tx.clone();
            s.credit_refused = None;
        });
        let granted = answer["granted_usdc"].as_str().and_then(|g| g.parse::<f64>().ok()).or_else(|| answer["granted_usdc"].as_f64()).unwrap_or_default();
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "Node".into(),
            site: String::new(),
            what: "Trial credit granted".into(),
            kind: "deposit".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: tx.clone(),
            note: Some(format!("{granted} USDC of trial credit, which only route fees can spend: your {need} USDC deposit earned it and stays yours. A fetch paid from credit pays nobody")),
        });
        return tx;
    }
    let why = said(&answer);
    *CREDIT_ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    change(l.net, |s| s.credit_refused = Some(why));
    None
}

/// About how much more USDC the owner should send the node's address for it to deposit `short` at once: where the
/// deposit's USDC is the chain's gas, a deposit leaves the gas the node keeps (`chain::top_up`), so that is sent too.
async fn to_fund(chain: &chain::Chain, p: &impl Provider, me: Address, short: f64) -> Option<f64> {
    let d = chain.deployed().ok()?;
    let held = d.usdc_f(chain::USDC::new(d.usdc, p).balanceOf(me).call().await.ok()?);
    let keep = match chain.network() {
        Some(net) if chain::gas_is_usdc(net, &d) => {
            let price = p.get_gas_price().await.ok()?;
            store::load_settings().gas_reserve_usdc.max(chain::gas_f(chain::claim_reserve(price)))
        }
        _ => 0.0,
    };
    Some((short + keep - held).max(0.0))
}

/// Where the node stands with its sponsor, for `funding`: whether its key is set up, the sponsored writes it has used
/// and has left, its trial credit (on chain, offered, still owed), and the eligibility deposit against its own deposit.
/// `null` off a live network.
pub async fn status(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Value {
    let Some(l) = chain::live() else { return Value::Null };
    let Ok(me) = chain::owner_address(keys) else { return Value::Null };
    let st = load(l.net);
    let credit = chain::credit_of(chain, me).await.ok();
    let deposited = chain::deposit_of(chain, me).await.ok();
    let (terms, error) = match terms().await {
        Ok(t) => (Some(t), None),
        Err(e) => (None, Some(e)),
    };
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    let delegated = match &terms {
        Some(t) => delegated(&p, me, t.delegate).await.unwrap_or(false),
        None => false,
    };
    let said = match &terms {
        Some(_) => standing(l.net, me).await,
        None => None,
    };
    let left: Vec<Write> = match &said {
        Some(s) => s.left().into_iter().filter(|w| !st.used.contains(w)).collect(),
        None => Write::ALL.into_iter().filter(|w| !st.used.contains(w)).collect(),
    };
    let deposit = terms.as_ref().map(|t| t.deposit_usdc);
    let fund = match (deposit, deposited) {
        (Some(d), Some(have)) if have + 1e-9 < d => to_fund(chain, &p, me, d - have).await,
        (Some(_), Some(_)) => Some(0.0),
        _ => None,
    };
    json!({
        "site": base(l.net).trim_end_matches("/v1").to_string(),
        "enabled": terms.is_some(),
        "delegated": delegated,
        "signed_up": said.as_ref().map(|s| s.signed_up),
        "writes": Write::ALL.len(),
        "writes_used": Write::ALL.len() - left.len(),
        "writes_left": left.len(),
        "left": left,
        "credit_usdc": credit,
        "credit_offer_usdc": terms.as_ref().map(|t| t.credit_usdc),
        "credit_owed_usdc": said.as_ref().map(|s| s.owed_usdc),
        "deposit_usdc": deposit,
        "deposited_usdc": deposited,
        "fund_usdc": fund,
        "eligible": match (deposit, deposited) { (Some(d), Some(have)) => Some(have + 1e-9 >= d), _ => None },
        "refused": st.refused,
        "credit_refused": st.credit_refused,
        "error": error,
    })
}

#[cfg(test)]
pub(crate) fn forget_terms() {
    *TERMS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    forget_standing();
    *CREDIT_ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
            usdc: Some(arc::ARC_TESTNET.usdc),
            writes: 3,
            credit_usdc: 0.1,
            deposit_usdc: 5.0,
            allowlist: vec![
                Allowed { to: arc::ARC_TESTNET.identity, selector: R::registerCall::SELECTOR.into(), name: "register(string)".into() },
                Allowed { to: settlement, selector: S::depositCall::SELECTOR.into(), name: "deposit(uint256)".into() },
            ],
            enabled: true,
        }
    }

    /// The node signs an authorization only for the delegate its network's file names: terms naming another delegate,
    /// another Settlement, another registry, another USDC or another chain are refused, never followed.
    #[test]
    fn terms_naming_anything_but_the_networks_own_contracts_are_refused() {
        let net = &arc::ARC_TESTNET;
        let (delegate, settlement) = (Address::repeat_byte(0xde), Address::repeat_byte(0x5e));
        let d = chain::Deployment { settlement, delegate, usdc: net.usdc, chain_id: net.chain_id, ..Default::default() };
        assert!(terms(delegate, settlement).check(net, &d).is_ok());
        let e = terms(Address::repeat_byte(0xba), settlement).check(net, &d).unwrap_err();
        assert!(e.contains("as delegate"), "{e}");
        assert!(terms(delegate, Address::repeat_byte(1)).check(net, &d).unwrap_err().contains("as Settlement"));
        let mut t = terms(delegate, settlement);
        t.registry = Address::repeat_byte(2);
        assert!(t.check(net, &d).unwrap_err().contains("as registry"));
        let mut t = terms(delegate, settlement);
        t.usdc = Some(Address::repeat_byte(3));
        assert!(t.check(net, &d).unwrap_err().contains("as USDC"));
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
        let deposit = S::depositCall { amount: U256::from(1) }.abi_encode();
        let list = S::listEntryCall { entryId: FixedBytes::ZERO, domain: "a.example".into(), description: "x".into() }.abi_encode();
        assert_eq!(allowed(&t, settlement, U256::ZERO, &deposit).map(|a| a.function().to_string()), Ok("deposit".into()));
        assert!(allowed(&t, Address::repeat_byte(9), U256::ZERO, &deposit).unwrap_err().contains("isn't part of one"));
        assert!(allowed(&t, settlement, U256::ZERO, &list).unwrap_err().contains(&format!("0x{}", hex::encode(S::listEntryCall::SELECTOR))));
        assert!(allowed(&t, settlement, U256::from(1), &deposit).is_err(), "a call that sends value");
        assert!(allowed(&t, settlement, U256::ZERO, &[]).is_err(), "no function at all");
        // A write that can't be part of the three is told so without the sponsor's terms.
        assert!(may_be_one(&deposit) && !may_be_one(&list) && !may_be_one(&[]));
    }

    /// The node reads a batch as the same one of the three writes the sponsor does (`kindOf` in the site's worker).
    #[test]
    fn a_batch_is_one_of_the_three_writes_by_the_functions_in_it() {
        assert_eq!(kind_of(&["register"]), Some(Write::Identity));
        assert_eq!(kind_of(&["register", "setMetadata", "setAgentURI"]), Some(Write::Identity));
        assert_eq!(kind_of(&["setMetadata", "setMetadata", "setAgentURI"]), Some(Write::Metadata));
        assert_eq!(kind_of(&["approve", "deposit"]), Some(Write::Deposit));
        assert_eq!(kind_of(&["approve"]), None, "an approval only rides with its deposit");
        assert_eq!(kind_of(&["register", "deposit"]), None, "two writes");
        assert_eq!(kind_of(&[]), None);
        assert_eq!(Write::named("metadata"), Some(Write::Metadata));
    }

    /// Terms read as the site's worker writes them: the chain ID and the sums as strings.
    #[test]
    fn terms_read_with_numbers_or_strings() {
        let t: Terms = serde_json::from_value(json!({ "chain_id": "5042002", "delegate": format!("{:#x}", Address::ZERO), "settlement": format!("{:#x}", Address::ZERO),
            "registry": format!("{:#x}", Address::ZERO), "usdc": format!("{:#x}", Address::ZERO), "writes": 3, "credit_usdc": "0.1", "deposit_usdc": "5", "enabled": true,
            "allowlist": [{ "to": format!("{:#x}", Address::ZERO), "selector": "0x12345678", "name": "register(string)" }] })).unwrap();
        assert_eq!((t.chain_id, t.allowlist[0].selector, t.credit_usdc, t.deposit_usdc), (5042002, FixedBytes::from([0x12, 0x34, 0x56, 0x78]), 0.1, 5.0));
        assert_eq!(t.allowlist[0].function(), "register");
        let n: Terms = serde_json::from_value(json!({ "chain_id": 1, "delegate": format!("{:#x}", Address::ZERO), "settlement": format!("{:#x}", Address::ZERO),
            "registry": format!("{:#x}", Address::ZERO), "credit_usdc": 0.1, "enabled": false, "allowlist": [] })).unwrap();
        assert_eq!((n.writes, n.deposit_usdc, n.usdc), (3, 0.0, None));
    }

    /// The calls the three writes are made of: the identity's on the registry, and the deposit with its approval.
    fn the_allowlist(settlement: Address, usdc: Address) -> Vec<(Address, [u8; 4], &'static str)> {
        let reg = arc::ARC_TESTNET.identity;
        vec![
            (reg, R::registerCall::SELECTOR, "register(string)"),
            (reg, R::setMetadataCall::SELECTOR, "setMetadata(uint256,string,bytes)"),
            (reg, R::setAgentURICall::SELECTOR, "setAgentURI(uint256,string)"),
            (usdc, chain::USDC::approveCall::SELECTOR, "approve(address,uint256)"),
            (settlement, S::depositCall::SELECTOR, "deposit(uint256)"),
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
    /// sponsor and has its key delegated. Its first three writes are the sponsor's (R9.20): it registers its ERC-8004
    /// identity, says where it is (the registering block's pointer, its peer ID and addresses in one batch), and,
    /// once the owner has sent it USDC of their own, deposits the $5.00 eligibility deposit in one approve-and-deposit
    /// batch; the node pays no gas for any of them. No credit is granted before that deposit; after it the node asks
    /// for its $0.10 of trial credit by itself (R9.21, R9.23), and the deposit stays its own. A listing is never
    /// sponsored, and a fourth write is the node's own: refused for want of gas, the sponsor never asked.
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

        // The site's sponsor, its gas and the USDC it grants credit from.
        let sponsor = testchain::Sponsor::start(anvil.url(), delegate, settlement, net.usdc, 0.1, 5.0, the_allowlist(settlement, net.usdc)).await;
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
        assert_eq!(sponsor.state.lock().unwrap().asked, 0);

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
        assert_eq!(chain::credit_of(&node.chain, me).await.unwrap(), 0.0, "no credit at sign-up");
        let f = crate::link::funding(&node).await.unwrap();
        assert_eq!((f["sponsor"]["writes_left"].clone(), f["sponsor"]["eligible"].clone()), (json!(3), json!(false)), "{f}");

        // 1. With no gas of its own, the node registers its identity, paid by the sponsor.
        let r = crate::erc8004::ensure(&node.chain, keys, "sponsored node").await.expect("the identity, sponsored");
        let reg = R::new(net.identity, &read);
        let id: U256 = r.agent_id.parse().unwrap();
        assert_eq!(reg.ownerOf(id).call().await.unwrap(), me, "the identity is the node key's own");
        // 2. It says where it is: every piece of its metadata in one sponsored batch.
        let peer = unbrowse_net::PeerId::random();
        crate::erc8004::publish(keys, &r, "sponsored node", &peer, &["/ip4/127.0.0.1/tcp/4001".into()]).await.expect("its metadata, sponsored");
        assert_eq!(reg.getMetadata(id, crate::erc8004::REGISTERED_AT.into()).call().await.unwrap().as_ref(), r.block.to_string().as_bytes());
        assert!(!reg.getMetadata(id, crate::erc8004::PEER_ID.into()).call().await.unwrap().is_empty());
        let relayed: Vec<String> = sponsor.state.lock().unwrap().spent.iter().map(|(w, _)| w.clone()).filter(|w| !w.starts_with("delegate")).collect();
        assert_eq!(relayed.len(), 2, "two writes so far, one batch each: {relayed:?}");
        assert!(relayed[1].matches("setMetadata").count() >= 2 && relayed[1].contains("setAgentURI"), "{relayed:?}");

        // A listing is never one of the three: refused for want of gas, without asking the sponsor.
        let asked = sponsor.state.lock().unwrap().asked;
        store::save_settings(&store::Settings { share_routes: store::ShareMode::All, ..store::load_settings() }).unwrap();
        store::save_route(&shareable(9)).unwrap();
        assert!(crate::autolist::tick(&node).await.is_empty(), "a node with no gas lists nothing");
        let e = chain::list_entry(&node.chain, keys, "route-items", "shop.localtest.me", "Search items").await.unwrap_err();
        assert!(e.contains("isn't part of one"), "{e}");
        assert_eq!(sponsor.state.lock().unwrap().asked, asked, "the sponsor wasn't asked");

        // No credit before the eligibility deposit: the node doesn't ask, and the sponsor would refuse.
        assert_eq!(credit_tick(&node.chain, keys).await, None);
        assert_eq!(sponsor.state.lock().unwrap().credit_asked, 0);

        // 3. The owner sends the node 5.5 USDC of their own. On Arc USDC is the gas too, one balance: here the stand-in
        // token and Anvil's native coin are apart, so both are set alike. The node's pass deposits the whole $5.00 in
        // one sponsored approve-and-deposit, and then asks for its trial credit.
        chain::mint_stand_in(&anvil.url(), &circle, net.usdc, me, 5.5).await;
        let _: Value = read.raw_request("anvil_setBalance".into(), (me, chain::gas_units(5.5))).await.unwrap();
        let f = crate::link::funding(&node).await.unwrap();
        assert_eq!(f["sponsor"]["fund_usdc"], json!(0.0), "enough sent: {f}");
        assert!(crate::top_up(&node).await, "the eligibility deposit, in one");
        let s = S::new(settlement, &read);
        assert_eq!(s.account(me).call().await.unwrap().balance, U256::from(5_000_000u64), "exactly the $5.00, the node's own");
        assert_eq!(read.get_balance(me).await.unwrap(), chain::gas_units(5.5), "the sponsor paid the deposit's gas");
        assert!(credit_tick(&node.chain, keys).await.is_some(), "the credit, once the deposit is posted");
        assert_eq!(chain::credit_of(&node.chain, me).await.unwrap(), 0.1, "$0.10 of trial credit");
        assert_eq!(s.account(me).call().await.unwrap().balance, U256::from(5_000_000u64), "the deposit stays as it was");
        assert_eq!(credit_tick(&node.chain, keys).await, None, "asked once");
        let f = crate::link::funding(&node).await.unwrap();
        assert_eq!((f["sponsor"]["writes_left"].clone(), f["sponsor"]["eligible"].clone(), f["sponsor"]["credit_owed_usdc"].clone()), (json!(0), json!(true), json!(0.0)), "{f}");

        // A fourth write is the node's own. With gas it pays it itself, the sponsor not asked; with none it is refused.
        let asked = sponsor.state.lock().unwrap().asked;
        chain::set_fee(&node.chain, keys, 0.02, None).await.expect("its own gas");
        assert!(read.get_balance(me).await.unwrap() < chain::gas_units(5.5), "paid by the node");
        let _: Value = read.raw_request("anvil_setBalance".into(), (me, U256::ZERO)).await.unwrap();
        let e = crate::erc8004::publish(keys, &r, "sponsored node", &peer, &["/ip4/127.0.0.1/tcp/4002".into()]).await.unwrap_err();
        assert!(e.contains("3 sponsored writes are used: it pays its own gas from here"), "{e}");
        assert_eq!(sponsor.state.lock().unwrap().asked, asked, "the sponsor wasn't asked");
        assert_eq!(sponsor.state.lock().unwrap().signed[&me].used, Write::ALL.to_vec(), "exactly three, one of each");

        let spent = sponsor.state.lock().unwrap().spent.clone();
        println!("what the sponsor paid for (gas used):");
        for (what, gas) in &spent {
            println!("  {what}: {gas}");
        }
        crate::chain::forget_live();
        forget_terms();
        drop(node);
        let _ = std::fs::remove_dir_all(&home);
    }
}
