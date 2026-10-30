//! Chains for the node's tests, on this machine only: an Anvil of the test's own, a relay in front of it the test
//! can cut (a chain behind a partition), a stand-in ERC-8004 registry, and a node with a scratch home. The chain a
//! node reads is the process's (`UNBROWSE_DEVNET_PORT`, `UNBROWSE_CHAIN`, `UNBROWSE_RPC`), so tests that set it hold
//! `one_at_a_time` throughout.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use alloy::primitives::{Address, Bytes};
use alloy::providers::Provider;

use crate::rpc::ProviderBuilder;
use crate::{arc, chain, store, Node};

static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Held by a test while it sets the process's chain.
pub async fn one_at_a_time() -> tokio::sync::MutexGuard<'static, ()> {
    ONE.lock().await
}

/// The same, for a test that runs no runtime of its own on its thread.
pub fn one_at_a_time_blocking() -> tokio::sync::MutexGuard<'static, ()> {
    ONE.blocking_lock()
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A scratch home for the test, as this thread's home and the process's (the node runs some work on other threads).
pub fn home(name: &str) -> PathBuf {
    let dir = store::scratch_home(name);
    std::env::set_var("UNBROWSE_HOME", &dir);
    std::env::set_var("UNBROWSE_NETWORK_DIR", dir.join("network"));
    dir
}

/// An Anvil the test started, stopped when dropped.
pub struct Anvil {
    child: Child,
    pub port: u16,
}

impl Anvil {
    pub async fn start(chain_id: u64) -> Anvil {
        let port = free_port();
        let bin = store::user_home().join(".foundry").join("bin").join(format!("anvil{}", std::env::consts::EXE_SUFFIX));
        let child = Command::new(bin)
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--silent", "--chain-id", &chain_id.to_string(), "--base-fee", &arc::BASE_FEE_FLOOR.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("Anvil (~/.foundry/bin/anvil)");
        let a = Anvil { child, port };
        let p = ProviderBuilder::new().connect_http(a.url().parse().unwrap());
        for _ in 0..100 {
            if p.get_chain_id().await.is_ok() {
                return a;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("Anvil didn't start");
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Gives `who` gas.
    pub async fn fund(&self, who: Address) {
        let p = ProviderBuilder::new().connect_http(self.url().parse().unwrap());
        let _: serde_json::Value = p.raw_request("anvil_setBalance".into(), (who, chain::gas_units(10.0))).await.unwrap();
    }

    /// Puts the stand-in ERC-8004 registry (`tests/fixtures/erc8004`) at Arc testnet's registry address.
    pub async fn with_registry(&self) {
        let code: Bytes = include_str!("../tests/fixtures/erc8004/Erc8004StandIn.runtime.hex").trim().parse().unwrap();
        let p = ProviderBuilder::new().connect_http(self.url().parse().unwrap());
        let _: serde_json::Value = p.raw_request("anvil_setCode".into(), (arc::ARC_TESTNET.identity, code)).await.unwrap();
    }
}

impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A relay to a chain on this machine that the test can cut: while cut, it takes each connection and closes it at
/// once, as a chain behind a partition does; connections already relayed are closed too.
pub struct Cut {
    pub port: u16,
    open: Arc<AtomicBool>,
    epoch: Arc<std::sync::atomic::AtomicU64>,
}

impl Cut {
    pub fn to(port: u16) -> Cut {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cut = Cut { port: listener.local_addr().unwrap().port(), open: Arc::new(AtomicBool::new(true)), epoch: Default::default() };
        let (open, epoch) = (cut.open.clone(), cut.epoch.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                if !open.load(Ordering::SeqCst) {
                    continue;
                }
                let Ok(up) = TcpStream::connect(("127.0.0.1", port)) else { continue };
                let at = epoch.load(Ordering::SeqCst);
                for (mut from, mut to) in [(conn.try_clone().unwrap(), up.try_clone().unwrap()), (up, conn)] {
                    let (open, epoch) = (open.clone(), epoch.clone());
                    std::thread::spawn(move || {
                        let _ = from.set_read_timeout(Some(Duration::from_millis(100)));
                        let mut buf = [0u8; 16 * 1024];
                        loop {
                            if !open.load(Ordering::SeqCst) || epoch.load(Ordering::SeqCst) != at {
                                break;
                            }
                            match from.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    if to.write_all(&buf[..n]).is_err() {
                                        break;
                                    }
                                }
                                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                                Err(_) => break,
                            }
                        }
                        let _ = to.shutdown(std::net::Shutdown::Both);
                    });
                }
            }
        });
        cut
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Cuts the chain off, or joins it again. Connections relayed until now are closed either way, and the call returns
    /// once they are.
    pub fn set(&self, open: bool) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.open.store(open, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Sets the process's environment for a test, and unsets it when dropped, whether or not the test passed.
pub struct Env(Vec<&'static str>);

impl Env {
    pub fn set(vars: &[(&'static str, String)]) -> Env {
        for (k, v) in vars {
            std::env::set_var(k, v);
        }
        Env(vars.iter().map(|(k, _)| *k).collect())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for k in &self.0 {
            std::env::remove_var(k);
        }
    }
}

/// A node with a fresh owner key and no network, its chain not started.
pub fn node(name: &str) -> Arc<Node> {
    let keys = unbrowse_core::MemoryStore::default();
    let id = unbrowse_core::load_or_create(&keys).unwrap();
    Arc::new(Node {
        keys: Box::new(keys),
        identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
        info: crate::NodeInfo { name: name.into(), version: "test".into(), api_port: 0, dev: true },
        walks: crate::learn::Walks::default(),
        chain: chain::Chain::default(),
        chain_error: std::sync::Mutex::new(None),
        events: crate::api::Events::default(),
        net: std::sync::OnceLock::new(),
        share: crate::share::Share::default(),
    })
}

/// The node's chain as a devnet that forks Arc testnet would be at `anvil`: its chain ID, so the registry is the
/// ERC-8004 one, and its first block 0.
pub fn on_arc_devnet(node: &Node, anvil_port: u16) {
    std::env::set_var("UNBROWSE_DEVNET_PORT", anvil_port.to_string());
    *node.chain.deployment.lock().unwrap() = Some(chain::Deployment { chain_id: arc::ARC_TESTNET.chain_id, ..Default::default() });
}

/// A stand-in for the site's sponsor (`worker/sponsor.js`), on this machine: the routes and answers the node reads
/// (`sponsor`), each acting on the test's Anvil for real with a sponsor key of its own. Sign-up sends nothing;
/// `delegate` sends the type-4 transaction carrying the node's authorization; `relay` checks the calls against its
/// list, takes them as one of the three writes (`sponsor::kind_of`), each paid once, simulates them, submits `execute`
/// to the node's address and counts the write; `credit` grants the trial credit through Settlement (`grantCredit`,
/// from USDC the key holds) once the chain shows the node registered with the eligibility deposit posted. Its terms
/// write sums as strings, as the worker's do. It also serves the sign-in page and the link relay, and signs the owner
/// up a moment after the link is collected, as the page does.
pub struct Sponsor {
    pub site: String,
    pub key: alloy::signers::local::PrivateKeySigner,
    pub state: Arc<std::sync::Mutex<SponsorState>>,
}

/// What the stand-in holds of one signed-up node: the writes it paid, by kind, and the credit it granted.
#[derive(Clone, Default)]
pub struct SignedUp {
    pub used: Vec<crate::sponsor::Write>,
    pub granted: f64,
}

#[derive(Default)]
pub struct SponsorState {
    /// The terms it answers with.
    pub terms: serde_json::Value,
    /// Signed-up nodes.
    pub signed: std::collections::HashMap<Address, SignedUp>,
    /// What each relayed or delegated transaction cost in gas, by what it was (`delegate`, or the calls' names).
    pub spent: Vec<(String, u64)>,
    /// Every relay request it was asked, allowed or not.
    pub asked: usize,
    /// Every credit request it was asked.
    pub credit_asked: usize,
    /// The node whose link the relay answers for, and the owner who signs it.
    pub node: Option<String>,
    pub owner: Option<alloy::signers::local::PrivateKeySigner>,
}

impl Sponsor {
    /// Starts the stand-in for the chain at `rpc`, paying for `allowlist` (to, selector, name) on the network's
    /// `delegate`, `settlement` and `usdc`, with `credit_usdc` of trial credit for a node that has posted
    /// `deposit_usdc`.
    pub async fn start(rpc: String, delegate: Address, settlement: Address, usdc: Address, credit_usdc: f64, deposit_usdc: f64, allowlist: Vec<(Address, [u8; 4], &str)>) -> Sponsor {
        use axum::extract::{Path, State};
        use axum::routing::{get, post};
        use axum::Json;
        let key = alloy::signers::local::PrivateKeySigner::random();
        let net = &arc::ARC_TESTNET;
        let terms = serde_json::json!({
            "chain_id": net.chain_id, "delegate": format!("{delegate:#x}"), "settlement": format!("{settlement:#x}"),
            "registry": format!("{:#x}", net.identity), "usdc": format!("{usdc:#x}"), "writes": 3, "kinds": ["identity", "metadata", "deposit"],
            "credit_usdc": credit_usdc.to_string(), "deposit_usdc": deposit_usdc.to_string(), "write_cap_usdc": "0.1", "enabled": true,
            "allowlist": allowlist.iter().map(|(to, sel, name)| serde_json::json!({ "to": format!("{to:#x}"), "selector": format!("0x{}", hex::encode(sel)), "name": name })).collect::<Vec<_>>(),
        });
        let state = Arc::new(std::sync::Mutex::new(SponsorState { terms, ..Default::default() }));
        #[derive(Clone)]
        struct Ctx {
            rpc: String,
            key: alloy::signers::local::PrivateKeySigner,
            state: Arc<std::sync::Mutex<SponsorState>>,
            settlement: Address,
            credit: f64,
            deposit: f64,
        }
        let ctx = Ctx { rpc, key: key.clone(), state: state.clone(), settlement, credit: credit_usdc, deposit: deposit_usdc };
        type Answer = (axum::http::StatusCode, Json<serde_json::Value>);
        fn no(code: u16, why: impl Into<String>) -> Answer {
            (axum::http::StatusCode::from_u16(code).unwrap(), Json(serde_json::json!({ "error": why.into() })))
        }
        fn yes(v: serde_json::Value) -> Answer {
            (axum::http::StatusCode::OK, Json(v))
        }
        fn standing(c: &Ctx, node: Address) -> serde_json::Value {
            let st = c.state.lock().unwrap();
            match st.signed.get(&node) {
                None => serde_json::json!({ "signed_up": false, "left": [], "writes_left": 0, "granted_usdc": "0", "owed_usdc": "0" }),
                Some(s) => {
                    let left: Vec<_> = crate::sponsor::Write::ALL.into_iter().filter(|w| !s.used.contains(w)).collect();
                    serde_json::json!({ "signed_up": true, "writes_left": left.len(), "left": left, "granted_usdc": s.granted.to_string(), "owed_usdc": (c.credit - s.granted).max(0.0).to_string() })
                }
            }
        }
        async fn signup(c: &Ctx, node: Address) -> Answer {
            let mut st = c.state.lock().unwrap();
            if st.signed.contains_key(&node) {
                return no(409, "already signed up");
            }
            st.signed.insert(node, SignedUp::default());
            yes(serde_json::json!({ "writes": 3, "credit_usdc": c.credit.to_string(), "deposit_usdc": c.deposit.to_string() }))
        }
        let app = axum::Router::new()
            .route("/link/", get(|| async { "the sign-in page" }))
            .route(
                "/relay/{nonce}",
                get(|State(c): State<Ctx>, Path(nonce): Path<String>| async move {
                    use alloy::signers::SignerSync;
                    let (node, owner) = {
                        let st = c.state.lock().unwrap();
                        (st.node.clone().unwrap(), st.owner.clone().unwrap())
                    };
                    let sig = owner.sign_message_sync(crate::link::message(&node, &owner.address().to_string(), &nonce).as_bytes()).unwrap();
                    // The page signs the owner up once the link is relayed: a moment later, so the node asks first.
                    let (c2, n) = (c.clone(), node.parse::<Address>().unwrap());
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                        let _ = signup(&c2, n).await;
                    });
                    Json(serde_json::json!({ "owner": owner.address().to_string(), "signature": format!("0x{}", hex::encode(sig.as_bytes())) }))
                }),
            )
            .route(
                "/sponsor/v1/terms",
                get(|State(c): State<Ctx>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                    let mut t = c.state.lock().unwrap().terms.clone();
                    // With `?node=`, that node's standing beside the terms, as the worker answers.
                    if let Some(node) = q.get("node").and_then(|n| n.parse::<Address>().ok()) {
                        for (k, v) in standing(&c, node).as_object().unwrap() {
                            t[k] = v.clone();
                        }
                    }
                    Json(t)
                }),
            )
            .route(
                "/sponsor/v1/signup",
                post(|State(c): State<Ctx>, Json(b): Json<serde_json::Value>| async move { signup(&c, b["node"].as_str().unwrap().parse().unwrap()).await }),
            )
            .route(
                "/sponsor/v1/delegate",
                post(|State(c): State<Ctx>, Json(b): Json<serde_json::Value>| async move {
                    use alloy::network::{TransactionBuilder, TransactionBuilder7702};
                    use alloy::primitives::U256;
                    let node: Address = b["node"].as_str().unwrap().parse().unwrap();
                    if !c.state.lock().unwrap().signed.contains_key(&node) {
                        return no(403, "not signed up");
                    }
                    let a = &b["authorization"];
                    let delegate: Address = a["address"].as_str().unwrap().parse().unwrap();
                    let want: Address = c.state.lock().unwrap().terms["delegate"].as_str().unwrap().parse().unwrap();
                    if delegate != want {
                        return no(403, "not the network's delegate");
                    }
                    let p = ProviderBuilder::new().wallet(c.key.clone()).connect_http(c.rpc.parse().unwrap());
                    if crate::sponsor::delegated(&p, node, delegate).await.unwrap() {
                        return yes(serde_json::json!({ "already": true }));
                    }
                    let auth = alloy::eips::eip7702::SignedAuthorization::new_unchecked(
                        alloy::eips::eip7702::Authorization { chain_id: U256::from(a["chain_id"].as_u64().unwrap()), address: delegate, nonce: a["nonce"].as_u64().unwrap() },
                        a["y_parity"].as_u64().unwrap() as u8,
                        a["r"].as_str().unwrap().parse().unwrap(),
                        a["s"].as_str().unwrap().parse().unwrap(),
                    );
                    let tx = alloy::rpc::types::TransactionRequest::default().with_to(node).with_authorization_list(vec![auth]);
                    let r = p.send_transaction(tx).await.unwrap().get_receipt().await.unwrap();
                    c.state.lock().unwrap().spent.push(("delegate (type-4)".into(), r.gas_used));
                    yes(serde_json::json!({ "tx": format!("{:#x}", r.transaction_hash) }))
                }),
            )
            .route(
                "/sponsor/v1/relay",
                post(|State(c): State<Ctx>, Json(b): Json<serde_json::Value>| async move {
                    use alloy::primitives::U256;
                    let node: Address = b["node"].as_str().unwrap().parse().unwrap();
                    let (terms, signed) = {
                        let mut st = c.state.lock().unwrap();
                        st.asked += 1;
                        (st.terms.clone(), st.signed.get(&node).cloned())
                    };
                    let Some(signed) = signed else { return no(403, "not signed up") };
                    let p = ProviderBuilder::new().wallet(c.key.clone()).connect_http(c.rpc.parse().unwrap());
                    let delegate: Address = terms["delegate"].as_str().unwrap().parse().unwrap();
                    if !crate::sponsor::delegated(&p, node, delegate).await.unwrap() {
                        return no(403, "not delegated");
                    }
                    let mut calls = Vec::new();
                    let mut names = Vec::new();
                    for call in b["calls"].as_array().unwrap() {
                        let to: Address = call["to"].as_str().unwrap().parse().unwrap();
                        let value: U256 = call["value"].as_str().unwrap().parse().unwrap();
                        let data: Bytes = call["data"].as_str().unwrap().parse().unwrap();
                        let sel = format!("0x{}", hex::encode(&data[..4.min(data.len())]));
                        let Some(name) = terms["allowlist"].as_array().unwrap().iter().find(|a| a["to"].as_str().unwrap().parse::<Address>().unwrap() == to && a["selector"] == sel).map(|a| a["name"].as_str().unwrap().split('(').next().unwrap().to_string()) else {
                            return no(403, format!("{sel} on {to:#x} isn't part of a sponsored write"));
                        };
                        if !value.is_zero() {
                            return no(403, "a sponsored call sends no value");
                        }
                        names.push(name);
                        calls.push(crate::chain::UnbrowseAccount::Call { to, value, data });
                    }
                    let Some(kind) = crate::sponsor::kind_of(&names.iter().map(String::as_str).collect::<Vec<_>>()) else { return no(403, "not one write") };
                    if signed.used.contains(&kind) {
                        let (code, mut body) = no(402, "that write is used");
                        body["write"] = serde_json::to_value(kind).unwrap();
                        return (code, body);
                    }
                    let deadline = U256::from(b["deadline"].as_u64().unwrap());
                    let sig: Bytes = b["signature"].as_str().unwrap().parse().unwrap();
                    let account = crate::chain::UnbrowseAccount::new(node, &p);
                    let run = account.execute_0(calls, deadline, sig);
                    if let Err(e) = run.estimate_gas().await {
                        return no(422, format!("the calls would revert: {e}"));
                    }
                    let r = run.send().await.unwrap().get_receipt().await.unwrap();
                    let mut st = c.state.lock().unwrap();
                    st.signed.get_mut(&node).unwrap().used.push(kind);
                    st.spent.push((names.join("+"), r.gas_used));
                    yes(serde_json::json!({ "tx": format!("{:#x}", r.transaction_hash), "status": "success", "write": kind }))
                }),
            )
            .route(
                "/sponsor/v1/credit",
                post(|State(c): State<Ctx>, Json(b): Json<serde_json::Value>| async move {
                    let node: Address = b["node"].as_str().unwrap().parse().unwrap();
                    let signed = {
                        let mut st = c.state.lock().unwrap();
                        st.credit_asked += 1;
                        st.signed.get(&node).cloned()
                    };
                    let Some(signed) = signed else { return no(403, "not signed up") };
                    if signed.granted >= c.credit {
                        return no(409, "this node has its trial credit already");
                    }
                    let p = ProviderBuilder::new().wallet(c.key.clone()).connect_http(c.rpc.parse().unwrap());
                    let d = chain::Deployment { settlement: c.settlement, usdc_decimals: 6, ..Default::default() };
                    let s = chain::LeanSettlement::new(c.settlement, &p);
                    // Read from the chain, never from the node: a registered identity with its own deposit posted.
                    let registered = crate::erc8004::IdentityRegistry::new(arc::ARC_TESTNET.identity, &p).balanceOf(node).call().await.unwrap();
                    if registered.is_zero() {
                        return no(403, "trial credit is for a registered identity");
                    }
                    if s.spendable(node).call().await.unwrap() < d.usdc_units(c.deposit) {
                        return no(403, "trial credit needs the eligibility deposit posted first");
                    }
                    let usdc = chain::USDC::new(arc::ARC_TESTNET.usdc, &p);
                    let _ = usdc.approve(c.settlement, alloy::primitives::U256::MAX).send().await.unwrap().get_receipt().await.unwrap();
                    let give = c.credit - signed.granted;
                    let r = s.grantCredit(node, d.usdc_units(give)).send().await.unwrap().get_receipt().await.unwrap();
                    assert!(r.status(), "grantCredit");
                    let mut st = c.state.lock().unwrap();
                    st.signed.get_mut(&node).unwrap().granted = c.credit;
                    st.spent.push(("grantCredit (the sponsor's own)".into(), r.gas_used));
                    yes(serde_json::json!({ "credit_tx": format!("{:#x}", r.transaction_hash), "granted_usdc": c.credit.to_string(), "credit_usdc": c.credit.to_string(), "owed_usdc": "0" }))
                }),
            )
            .with_state(ctx);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Sponsor { site, key, state }
    }
}
