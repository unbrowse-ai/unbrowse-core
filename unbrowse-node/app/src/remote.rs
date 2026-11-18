//! This node's own remote MCP URL (graph `decide.remote-mcp-gateway`, `gateway.relay-to-own`, `gateway.attach`,
//! `gateway.remote-key`). When the owner turns it on, the node dials out to a gateway (a Cloudflare Worker,
//! `https://unbrowse.ai` by default) over a WebSocket and proves its peer key. From then on the node's MCP is at
//! `<gateway>/p/<this node's peer ID>/mcp`, from anywhere, with no port opened here and the node's door still on
//! 127.0.0.1.
//!
//! - The URL is the node's: its peer ID is the key the node holds, the same key it has on the peer network when it
//!   had joined one before this was turned on. No other machine can attach under it.
//! - Each message the gateway hands over is answered by the node's own MCP handler, browser and logins included, as an
//!   agent at the node's door is, with progress events streamed back as they come.
//! - It opens only with a remote key the owner made for that gateway (`unbrowse-node remote key`), checked on every
//!   message (`agents::by_gateway_token`). A remote key never opens the node's own door, and no other key opens the
//!   node through the gateway: how a message arrived is a task-local here (`arrived_via`) that only this module sets.
//! - The gateway can read what it carries (`assume.gateway-sees`): the key is narrowed to this one path, capped and
//!   revocable, and each call through it is in the owner's activity.
//!
//! A node may instead be a **public peer** (`unbrowse-node remote public`, graph `gateway.calls-only`,
//! `gateway.no-credentials`): it attaches as `public` and answers anyone who calls the gateway's `/mcp`, with calls
//! only. It offers the tools that find and call a route, never opens or fetches a browser, never reads anyone's browser
//! for a session, and runs only in a home that holds no login, card or passkey. Every message runs as the node's own
//! public key, whose daily cap is what it spends for all of its callers together (`decide.gateway-pays-capped`). A
//! gateway takes a public peer only if it names it (unbrowse-landing `PUBLIC_PEERS`).
//!
//! unbrowse-attach/1 is described where the gateway is (unbrowse-landing `worker/gateway.js`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;
use unbrowse_net::Keypair;

use crate::{agents, store, Node};

pub const DEFAULT_GATEWAY: &str = "https://unbrowse.ai";
pub const PROTO: &str = "unbrowse-attach/1";
/// What a message that came through a gateway hears when its key isn't a remote key made for that gateway.
pub(crate) const NOT_THIS_GATEWAY: &str = "this key doesn't open this node through this gateway: on the node's machine, run `unbrowse-node remote key` to make one that does";
/// The most of an answer's body sent in one message: small, so the caller hears an answer as it comes.
const CHUNK: usize = 64 * 1024;
/// How often the node looks at whether the owner changed the remote setting, and pings the gateway: a WebSocket ping
/// frame, which the gateway's runtime answers without waking it.
const RECHECK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
const PING_EVERY: u32 = 6;
/// The longest the node waits between tries to attach.
const MAX_WAIT: Duration = Duration::from_secs(60);
/// What a remote key may spend a day, and how long it lasts, unless the owner says otherwise.
pub const KEY_CAP_USDC: f64 = agents::AUTO_CAP_USDC;
pub const KEY_DAYS: u64 = 30;
/// The tools a public peer offers: the ones that find and call a route. Nothing that drives a page.
pub const PUBLIC_TOOLS: [&str; 5] = ["unbrowse_do", "unbrowse_search", "unbrowse_call", "unbrowse_judge", "unbrowse_report"];
/// What a public peer answers for anything it doesn't do.
pub const NEEDS_OWN_NODE: &str = "needs your own node: this is a public Unbrowse peer, which only calls routes, with no browser and no sign-in. Install Unbrowse (unbrowse.ai) and run `unbrowse-node remote on` to use your own node from anywhere, browser and logins included";
/// What a public peer's key may spend a day for all of its callers together (graph `param.gateway.spend_per_day`).
pub const PUBLIC_SPEND_PER_DAY_USDC: f64 = 5.0;
/// The request headers taken from the gateway: MCP's own, and the key.
const PASSED: [&str; 6] = ["accept", "content-type", "mcp-session-id", "mcp-protocol-version", "last-event-id", "authorization"];
/// The answer headers handed back.
const RETURNED: [&str; 3] = ["content-type", "mcp-session-id", "cache-control"];

/// The owner's remote setting, in `remote.json`: on or off, which gateway, and the node's key there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Remote {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub gateway: String,
    /// A public peer (`unbrowse-node remote public`): attaches as `public`, calls only, in a home with no credential.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    /// The node's Ed25519 key, protobuf-encoded, in hex. Kept when the remote is turned off, so the URL stays the
    /// same when it is turned on again.
    #[serde(default)]
    key: String,
}

fn path() -> std::path::PathBuf {
    store::home().join("remote.json")
}

impl Remote {
    pub fn load() -> Remote {
        store::read_json(&path(), &unbrowse_files::REMOTE)
    }

    fn save(&self) -> Result<(), String> {
        store::write_json(&path(), &unbrowse_files::REMOTE, self)
    }

    pub fn keypair(&self) -> Option<Keypair> {
        hex::decode(&self.key).ok().and_then(|b| Keypair::from_protobuf_encoding(&b).ok())
    }

    pub fn peer(&self) -> Option<String> {
        self.keypair().map(|k| k.public().to_peer_id().to_string())
    }

    /// The gateway's host, as the gateway names itself in its challenge: `unbrowse.ai`, or `127.0.0.1:8787`.
    pub fn host(&self) -> Option<String> {
        host_of(&self.gateway)
    }

    /// This node's MCP address at the gateway: its own, or the gateway's public one for a public peer.
    pub fn url(&self) -> Option<String> {
        if self.public {
            self.peer()?;
            return Some(format!("{}/mcp", self.gateway.trim_end_matches('/')));
        }
        Some(format!("{}/p/{}/mcp", self.gateway.trim_end_matches('/'), self.peer()?))
    }

    /// What the node attaches as.
    pub fn role(&self) -> &'static str {
        if self.public { "public" } else { "own" }
    }

    /// The name a message through this attachment arrives by (`arrived_via`), and the gateway the keys that open it
    /// are made for: the gateway's host, or `public@<host>` for a public peer's own key.
    fn arrival(&self) -> Option<String> {
        let host = self.host()?;
        Some(if self.public { format!("public@{host}") } else { host })
    }
}

/// Whether this node's home is a public peer's: it never opens a browser or reads anyone's for a session.
pub fn public_home() -> bool {
    Remote::load().public
}

/// What in this home a public peer must not hold, said plainly; empty when it holds none.
pub fn credentials_held() -> Vec<String> {
    let mut held = vec![];
    let logins = crate::vault::list().len();
    if logins > 0 {
        held.push(format!("{logins} saved login{}", if logins == 1 { "" } else { "s" }));
    }
    let cards = crate::vault::cards().len();
    if cards > 0 {
        held.push(format!("{cards} card{}", if cards == 1 { "" } else { "s" }));
    }
    let passkeys = crate::passkey::list().len();
    if passkeys > 0 {
        held.push(format!("{passkeys} passkey{}", if passkeys == 1 { "" } else { "s" }));
    }
    held
}

/// A gateway's host from its address: `https://unbrowse.ai` → `unbrowse.ai`. Only http and https.
pub fn host_of(gateway: &str) -> Option<String> {
    let u = url::Url::parse(gateway.trim()).ok()?;
    if !matches!(u.scheme(), "https" | "http") {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

/// Where the node dials: the gateway's `/attach` as a WebSocket, naming this node's peer ID.
fn attach_url(gateway: &str, peer: &str, role: &str) -> Option<String> {
    let g = gateway.trim().trim_end_matches('/');
    let ws = g.strip_prefix("https://").map(|r| format!("wss://{r}")).or_else(|| g.strip_prefix("http://").map(|r| format!("ws://{r}")))?;
    Some(match role {
        "public" => format!("{ws}/attach?as=public"),
        _ => format!("{ws}/attach?as=own&peer={peer}"),
    })
}

/// What the node signs to prove its peer ID to a gateway: the protocol, the gateway's host, its nonce and its role.
pub fn signed(host: &str, nonce: &str, role: &str) -> Vec<u8> {
    format!("{PROTO}\n{host}\n{nonce}\n{role}").into_bytes()
}

/// Only the field of `peer-key.json` this reads: the node's key on the peer network.
#[derive(Default, Deserialize)]
struct NetKey {
    #[serde(default)]
    key: String,
}

/// Turns the remote on at `gateway`. The first time, the node takes the key it has on the peer network, when it has
/// one, so its URL names the same peer ID; otherwise a new key.
pub fn turn_on(gateway: &str) -> Result<Remote, String> {
    turn_on_as(gateway, false)
}

/// Turns the remote on as a public peer, or as the owner's own node.
pub fn turn_on_as(gateway: &str, public: bool) -> Result<Remote, String> {
    host_of(gateway).ok_or_else(|| format!("{gateway} isn't a gateway's address (https://…)"))?;
    let mut r = Remote::load();
    r.public = public;
    if r.keypair().is_none() {
        let net: NetKey = store::read_json(&store::home().join("peer-key.json"), &unbrowse_files::PEER_KEY);
        let taken = hex::decode(&net.key).ok().and_then(|b| Keypair::from_protobuf_encoding(&b).ok()).filter(|k| k.public().try_into_ed25519().is_ok());
        let k = taken.unwrap_or_else(Keypair::generate_ed25519);
        r.key = hex::encode(k.to_protobuf_encoding().map_err(|e| e.to_string())?);
    }
    r.on = true;
    r.gateway = gateway.trim().trim_end_matches('/').to_string();
    r.save()?;
    Ok(r)
}

pub fn turn_off() -> Result<Remote, String> {
    let mut r = Remote::load();
    r.on = false;
    r.save()?;
    Ok(r)
}

tokio::task_local! {
    /// The gateway (its host) the message being answered came through, set only by `answer` here.
    static ARRIVED: String;
}

/// The gateway the message being answered came through, if it came through one.
pub(crate) fn arrived_via() -> Option<String> {
    ARRIVED.try_with(Clone::clone).ok()
}

/// `f`, keeping how the message it works for arrived, for a task spawned to answer it.
pub(crate) fn keep_arrival<F: Future>(f: F) -> impl Future<Output = F::Output> {
    use futures_util::future::Either;
    match arrived_via() {
        Some(g) => Either::Left(ARRIVED.scope(g, f)),
        None => Either::Right(f),
    }
}

/// Keeps the node attached while the owner has the remote on: dials, and dials again after a drop, more slowly each
/// time it fails, up to `MAX_WAIT`.
pub async fn keep_attached(node: Arc<Node>) {
    let mut wait = Duration::from_secs(1);
    let mut said: Option<String> = None;
    loop {
        let r = Remote::load();
        if !r.on || r.keypair().is_none() || !node.unlocked() {
            tokio::time::sleep(RECHECK).await;
            continue;
        }
        match attach_once(node.clone(), &r).await {
            Ok(()) => {
                said = None;
                wait = Duration::from_secs(1);
            }
            Err(e) => {
                if said.as_deref() != Some(e.as_str()) {
                    eprintln!("remote: {e}; trying again, every {}s at most", MAX_WAIT.as_secs());
                    said = Some(e);
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(MAX_WAIT);
            }
        }
    }
}

/// The answers being worked out for one attachment, stopped when it ends.
struct Answering(HashMap<String, tokio::task::AbortHandle>);

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.values().for_each(tokio::task::AbortHandle::abort);
    }
}

/// One attachment, from dial to drop. `Ok` when the owner changed the setting, so the next is made with the new one.
async fn attach_once(node: Arc<Node>, r: &Remote) -> Result<(), String> {
    let key = r.keypair().ok_or("no key")?;
    let peer = key.public().to_peer_id().to_string();
    let host = r.host().ok_or("the gateway's address has no host")?;
    if r.public {
        let held = credentials_held();
        if !held.is_empty() {
            return Err(format!("not attaching as a public peer: this home holds {}. A public peer runs in a home of its own with none (UNBROWSE_HOME)", held.join(", ")));
        }
    }
    let to = attach_url(&r.gateway, &peer, r.role()).ok_or("the gateway's address isn't http or https")?;
    let arrival = r.arrival().ok_or("the gateway's address has no host")?;
    let (ws, _) = tokio_tungstenite::connect_async(to.as_str()).await.map_err(|e| format!("couldn't reach the gateway at {}: {e}", r.gateway))?;
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Message>(64);
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(m).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let _writer = Answering(HashMap::from([(String::new(), writer.abort_handle())]));
    let mut answering = Answering(HashMap::new());
    let mut tick = tokio::time::interval(RECHECK);
    tick.tick().await;
    let mut ticks = 0u32;
    let send = |tx: &tokio::sync::mpsc::Sender<Message>, v: Value| {
        let tx = tx.clone();
        async move { tx.send(Message::Text(v.to_string())).await.map_err(|_| "the attachment closed".to_string()) }
    };
    loop {
        tokio::select! {
            m = stream.next() => {
                let text = match m {
                    None => return Err("the gateway closed the attachment".into()),
                    Some(Err(e)) => return Err(format!("the attachment dropped: {e}")),
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(c))) => return Err(format!("the gateway closed the attachment{}", c.map(|c| format!(": {}", c.reason)).unwrap_or_default())),
                    Some(Ok(_)) => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                let id = v.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
                match v.get("t").and_then(Value::as_str).unwrap_or_default() {
                    "challenge" => {
                        // The node proves itself to the gateway it chose, never to a host another names for it.
                        let named = v.get("host").and_then(Value::as_str).unwrap_or_default();
                        if named != host {
                            return Err(format!("the gateway at {} calls itself {named}: not attaching", r.gateway));
                        }
                        let nonce = v.get("nonce").and_then(Value::as_str).unwrap_or_default();
                        let sig = key.sign(&signed(&host, nonce, r.role())).map_err(|e| e.to_string())?;
                        let sig = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, sig);
                        send(&tx, json!({ "t": "hello", "peer": peer, "sig": sig, "version": crate::update::RUNNING })).await?;
                    }
                    "ready" => eprintln!("remote: attached; this node's MCP is at {}", r.url().unwrap_or_default()),
                    "refused" => return Err(format!("the gateway refused the attachment: {}", v.get("why").and_then(Value::as_str).unwrap_or("no reason given"))),
                    "req" => {
                        let task = tokio::spawn(answer(node.clone(), arrival.clone(), r.public, id.clone(), v, tx.clone()));
                        answering.0.insert(id, task.abort_handle());
                    }
                    // An app signing in to this node by OAuth: the owner says yes in the node's own dialog, and the yes
                    // is a remote key for this gateway, made for that app (`gateway.remote-key`).
                    "authorize" if !r.public => {
                        let client = v.get("client").and_then(Value::as_str).unwrap_or("An MCP client").chars().take(80).collect::<String>();
                        let from = v.get("redirect_host").and_then(Value::as_str).unwrap_or("").chars().take(120).collect::<String>();
                        tokio::spawn(sign_in(node.clone(), host.clone(), id.clone(), client, from, tx.clone()));
                    }
                    // The caller hung up: the call it made stops, as one whose agent hung up at the node's door does.
                    "cancel" => if let Some(t) = answering.0.remove(&id) { t.abort() },
                    "ping" => send(&tx, json!({ "t": "pong" })).await?,
                    _ => {}
                }
            }
            _ = tick.tick() => {
                answering.0.retain(|_, t| !t.is_finished());
                if Remote::load() != *r {
                    return Ok(());
                }
                ticks += 1;
                if ticks.is_multiple_of(PING_EVERY) {
                    tx.send(Message::Ping(vec![])).await.map_err(|_| "the attachment closed".to_string())?;
                }
            }
        }
    }
}

/// One MCP message from the gateway, answered by the node's own MCP handler and sent back as it comes: its status
/// and headers, its body in pieces, then the end.
async fn answer(node: Arc<Node>, host: String, public: bool, id: String, req: Value, tx: tokio::sync::mpsc::Sender<Message>) {
    let send = |v: Value| tx.send(Message::Text(v.to_string()));
    let whole = |status: u16, body: Value| {
        let (id, send) = (id.clone(), &send);
        async move {
            let _ = send(json!({ "t": "head", "id": id, "status": status, "headers": { "content-type": "application/json" } })).await;
            let _ = send(json!({ "t": "data", "id": id, "chunk": body.to_string() })).await;
            let _ = send(json!({ "t": "end", "id": id })).await;
        }
    };
    let mut headers = HeaderMap::new();
    for k in PASSED {
        if let Some(v) = req.pointer(&format!("/headers/{k}")).and_then(Value::as_str).and_then(|v| HeaderValue::from_str(v).ok()) {
            headers.insert(k, v);
        }
    }
    let body = req.get("body").and_then(Value::as_str).unwrap_or_default();
    let Ok(msg) = serde_json::from_str::<Value>(body) else {
        return whole(400, json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "the request isn't JSON" } })).await;
    };
    // A public peer answers anyone: each message runs as the node's own public key, whose cap bounds what it spends
    // for all of them. A gateway never hands a public peer a caller's key, and one that did is ignored.
    if public {
        headers.remove("authorization");
        match public_token(&node, &host) {
            Some(t) => {
                if let Ok(v) = HeaderValue::from_str(&format!("Bearer {t}")) {
                    headers.insert("authorization", v);
                }
            }
            None => return whole(503, json!({ "jsonrpc": "2.0", "id": msg.get("id").cloned().unwrap_or(Value::Null), "error": { "code": -32003, "message": "this public peer has no key to call with: on its machine, run `unbrowse-node remote public` again" } })).await,
        }
    }
    // Every message through the gateway needs a remote key made for it, not only tool calls: a caller without one
    // learns nothing of this node. The tools check it again where they're called (`api::agent`).
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::trim).unwrap_or_default().to_string();
    let Some(agent) = (!token.is_empty()).then(|| agents::by_gateway_token(node.keys.as_ref(), &token, &host)).flatten() else {
        return whole(401, json!({ "jsonrpc": "2.0", "id": msg.get("id").cloned().unwrap_or(Value::Null), "error": { "code": -32001, "message": NOT_THIS_GATEWAY } })).await;
    };
    if msg.get("method").and_then(Value::as_str) == Some("tools/call") {
        let tool = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("a tool");
        store::log_activity(&store::Activity {
            at: store::now(),
            who: if public { "A public caller".into() } else { agent.name.clone() },
            site: format!("Remote, through {host}"),
            what: format!("Called {tool} through the gateway"),
            kind: "call".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: None,
            note: None,
        });
    }
    let answered = ARRIVED.scope(host, crate::api::mcp_for_remote(node, headers, msg)).await;
    let status = answered.status().as_u16();
    let mut out = serde_json::Map::new();
    for k in RETURNED {
        if let Some(v) = answered.headers().get(k).and_then(|v| v.to_str().ok()) {
            out.insert(k.into(), json!(v));
        }
    }
    if send(json!({ "t": "head", "id": id, "status": status, "headers": out })).await.is_err() {
        return;
    }
    let mut body = answered.into_body().into_data_stream();
    let mut held: Vec<u8> = Vec::new();
    while let Some(Ok(bytes)) = body.next().await {
        held.extend_from_slice(&bytes);
        while !held.is_empty() {
            let upto = text_prefix(&held, CHUNK);
            if upto == 0 {
                break;
            }
            let chunk = String::from_utf8_lossy(&held[..upto]).into_owned();
            held.drain(..upto);
            if send(json!({ "t": "data", "id": id, "chunk": chunk })).await.is_err() {
                return;
            }
        }
    }
    if !held.is_empty() {
        let _ = send(json!({ "t": "data", "id": id, "chunk": String::from_utf8_lossy(&held).into_owned() })).await;
    }
    let _ = send(json!({ "t": "end", "id": id })).await;
}

/// Sign-in asks the node has had lately, and whether one is open: anyone who knows a node's address can start a
/// sign-in, so the owner is asked about one at a time, and at most `SIGN_INS_PER_WINDOW` in `SIGN_IN_WINDOW`.
static SIGN_INS: std::sync::Mutex<(bool, Vec<std::time::Instant>)> = std::sync::Mutex::new((false, Vec::new()));
const SIGN_INS_PER_WINDOW: usize = 5;
const SIGN_IN_WINDOW: Duration = Duration::from_secs(600);

/// Whether a sign-in may ask the owner now; when it may, it is counted and holds the one open place.
fn sign_in_may_ask() -> Result<(), String> {
    let mut s = SIGN_INS.lock().unwrap_or_else(|p| p.into_inner());
    s.1.retain(|t| t.elapsed() < SIGN_IN_WINDOW);
    if s.0 {
        return Err("the owner is being asked about another sign-in: try again in a minute".into());
    }
    if s.1.len() >= SIGN_INS_PER_WINDOW {
        return Err("too many sign-ins asked of this node lately: try again in a few minutes".into());
    }
    s.0 = true;
    s.1.push(std::time::Instant::now());
    Ok(())
}

/// An OAuth sign-in the gateway handed over: the owner is asked in the node's own dialog, which nothing over the
/// network answers; on a yes the node makes a remote key for this gateway, named for the app, and hands it back.
async fn sign_in(node: Arc<Node>, host: String, id: String, client: String, from: String, tx: tokio::sync::mpsc::Sender<Message>) {
    let answer = match sign_in_may_ask() {
        Err(why) => json!({ "t": "denied", "id": id, "why": why }),
        Ok(()) => {
            let client = crate::owner_dialog::plain(&client);
            let from = crate::owner_dialog::plain(&from);
            let question = format!(
                "An app, \"{client}\", is signing in to use this Unbrowse node from anywhere, through {host}: browser and logins included, spending up to {KEY_CAP_USDC} USDC a day, for {KEY_DAYS} days. It returns to {from}. Allow it only if you are connecting that app just now."
            );
            let asked = crate::owner_dialog::ask(Some(node.keys.as_ref()), question).await;
            SIGN_INS.lock().unwrap_or_else(|p| p.into_inner()).0 = false;
            match asked.and_then(|()| new_key(node.keys.as_ref(), &format!("Signed in: {client}"))) {
                Ok(made) => json!({ "t": "authorized", "id": id, "token": made["token"] }),
                Err(why) => json!({ "t": "denied", "id": id, "why": why }),
            }
        }
    };
    let _ = tx.send(Message::Text(answer.to_string())).await;
}

/// The token of this public peer's own key for `arrival` (`public@<host>`), made when it was turned on.
fn public_token(node: &Node, arrival: &str) -> Option<String> {
    let root = unbrowse_core::RootKey::load(node.keys.as_ref()).ok()?;
    live_keys(arrival).first().map(|a| agents::token_of(&root, a))
}

/// Whether the message being answered came to a public peer: only the calling tools, and no browser.
pub(crate) fn arrived_public() -> bool {
    arrived_via().is_some_and(|g| g.starts_with("public@"))
}

/// How many of `bytes`' first bytes, at most `max`, to send as one piece: never a character cut short, so a piece
/// waits for the rest of one; bytes that aren't UTF-8 at all go as they are.
fn text_prefix(bytes: &[u8], max: usize) -> usize {
    let n = bytes.len().min(max);
    match std::str::from_utf8(&bytes[..n]) {
        Ok(_) => n,
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => n,
    }
}

/// The remote as the owner's window and API read it (`Remote` in agent-api.json): on or off, the gateway, this node's
/// URL there, and the remote keys made for it, live ones only.
pub fn status() -> Value {
    let r = Remote::load();
    let keys = r.arrival().map(|a| live_keys(&a)).unwrap_or_default();
    json!({
        "on": r.on,
        "public": r.public,
        "gateway": if r.gateway.is_empty() { DEFAULT_GATEWAY.to_string() } else { r.gateway.clone() },
        "url": r.url(),
        "peer": r.peer(),
        "keys": keys,
    })
}

/// Turns this node's own remote on or off from the window or the API, at `gateway` (the one it had, else
/// `DEFAULT_GATEWAY`). Never makes a public peer: that is a home of its own, set up from its shell.
pub fn set(on: bool, gateway: Option<&str>) -> Result<Value, String> {
    if on {
        let had = Remote::load().gateway;
        let g = gateway.map(str::to_string).filter(|g| !g.trim().is_empty()).unwrap_or(if had.is_empty() { DEFAULT_GATEWAY.into() } else { had });
        turn_on_as(&g, false)?;
    } else {
        turn_off()?;
    }
    Ok(status())
}

/// A new remote key for the gateway, with its token, shown once, and how an MCP client uses it
/// (`NewRemoteKey` in agent-api.json).
pub fn new_key(keys: &dyn unbrowse_core::KeyStore, name: &str) -> Result<Value, String> {
    let r = Remote::load();
    if r.public {
        return Err("a public peer takes no remote keys: it answers anyone, as its own key".into());
    }
    let (host, url) = (r.host().ok_or("turn the remote on first")?, r.url().ok_or("turn the remote on first")?);
    let name = if name.trim().is_empty() { "Remote agents" } else { name.trim() };
    let (agent, token) = agents::create_for_gateway(keys, name, KEY_CAP_USDC, KEY_DAYS, &host)?;
    let claude = format!("claude mcp add --transport http unbrowse-remote {url} --header \"Authorization: Bearer {token}\"");
    Ok(json!({ "agent": agent, "token": token, "url": url, "claude": claude }))
}

/// Revokes every remote key for the gateway; answers the remote as it stands then.
pub fn revoke_all() -> Result<Value, String> {
    let arrival = Remote::load().arrival().unwrap_or_default();
    for a in live_keys(&arrival) {
        agents::revoke(a.index)?;
    }
    Ok(status())
}

/// `unbrowse-node remote …`: this node's own remote MCP URL.
///
///   unbrowse-node remote                    on or off, and the URL
///   unbrowse-node remote on [<gateway>]     attach to the gateway (https://unbrowse.ai unless named), and make a remote
///                                           key if there is none for it
///   unbrowse-node remote off                stop attaching; the URL stays this node's for when it is turned on again
///   unbrowse-node remote key [<name>]       a new remote key for the gateway, shown once
///   unbrowse-node remote revoke             revoke every remote key for the gateway
///   unbrowse-node remote public [<gateway>] make this node a public peer of the gateway: calls only, for anyone, in a
///                                           home with no login, card or passkey (run it under its own UNBROWSE_HOME)
pub(crate) fn cli(args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => {
            let r = Remote::load();
            match (r.on, r.url()) {
                (true, Some(url)) if r.public => println!("on, public peer {}: answers anyone at {url}, calls only", r.peer().unwrap_or_default()),
                (true, Some(url)) => println!("on: this node's MCP is at {url}"),
                (false, Some(url)) => println!("off: when on, this node's MCP is at {url} (`unbrowse-node remote on`)"),
                _ => println!("off: `unbrowse-node remote on` gives this node an MCP address that works from anywhere"),
            }
            0
        }
        ["on"] | ["on", _] => {
            let r = match turn_on(words.get(1).copied().unwrap_or(DEFAULT_GATEWAY)) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            };
            println!("on: this node's MCP is at {}", r.url().unwrap_or_default());
            println!("The running node attaches within a few seconds; it needs to be running for the address to answer.");
            let host = r.host().unwrap_or_default();
            if live_keys(&host).is_empty() {
                return make_key(&r, "Remote agents");
            }
            println!("Agents use it with a remote key for {host}: `unbrowse-node remote key` makes another.");
            0
        }
        ["public"] | ["public", _] => public_cli(words.get(1).copied().unwrap_or(DEFAULT_GATEWAY)),
        ["off"] => match turn_off() {
            Ok(r) => {
                println!("off: the node stops attaching to {} within a few seconds; its remote keys stay, and open nothing while it's off", r.gateway);
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        ["key"] | ["key", _] => {
            let r = Remote::load();
            if r.url().is_none() {
                eprintln!("turn the remote on first: `unbrowse-node remote on`");
                return 1;
            }
            make_key(&r, words.get(1).copied().unwrap_or("Remote agents"))
        }
        ["revoke"] => {
            let before = status()["keys"].as_array().map(Vec::len).unwrap_or(0);
            match revoke_all() {
                Ok(_) => {
                    println!("revoked {before} remote key{}", if before == 1 { "" } else { "s" });
                    0
                }
                Err(e) => {
                    eprintln!("couldn't revoke: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node remote [on [<gateway>]|public [<gateway>]|off|key [<name>]|revoke]");
            2
        }
    }
}

/// `remote public`: this node becomes a public peer of the gateway. It refuses a home that holds a credential, turns
/// the browser off for good here (headless, never fetched), and makes the node's own public key, capped at what it
/// may spend a day for all of its callers.
fn public_cli(gateway: &str) -> i32 {
    let held = credentials_held();
    if !held.is_empty() {
        eprintln!("this home holds {}: a public peer holds no one's credential. Run it in a home of its own: UNBROWSE_HOME=<empty folder> unbrowse-node remote public", held.join(", "));
        return 1;
    }
    {
        let _held = store::settings_held();
        let mut s = store::load_settings();
        s.headless_only = true;
        s.fetch_browser = false;
        s.shared_mint = false;
        if let Err(e) = store::save_settings(&s) {
            eprintln!("couldn't save the settings: {e}");
            return 1;
        }
    }
    let r = match turn_on_as(gateway, true) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let arrival = r.arrival().unwrap_or_default();
    if live_keys(&arrival).is_empty() {
        let keys = match crate::root_store() {
            Ok(k) => k,
            Err(e) => {
                eprintln!("couldn't read the node's root key: {e}");
                return 1;
            }
        };
        // A home the node has never run in has no root key yet: make it as the node does at its first start.
        if let Err(e) = unbrowse_core::load_or_create(keys.as_ref()) {
            eprintln!("couldn't make the node's root key: {e}");
            return 1;
        }
        // The key stays inside the node: no token is handed out, so nothing is asked.
        if let Err(e) = agents::create_for_gateway(keys.as_ref(), "Public callers", PUBLIC_SPEND_PER_DAY_USDC, 3650, &arrival) {
            eprintln!("couldn't make the public key: {e}");
            return 1;
        }
    }
    println!("public peer {}: once the gateway names it, it answers anyone at {}, calls only", r.peer().unwrap_or_default(), r.url().unwrap_or_default());
    println!("It spends at most {PUBLIC_SPEND_PER_DAY_USDC} USDC a day for all of its callers, never opens a browser, and reads no one's browser for a session.");
    println!("The gateway takes it once its peer ID is in the gateway's PUBLIC_PEERS.");
    0
}

fn live_keys(host: &str) -> Vec<agents::Agent> {
    let now = store::now();
    agents::list().into_iter().filter(|a| !a.revoked && a.expires > now && a.gateway.as_deref() == Some(host)).collect()
}

/// Makes a remote key for the gateway, asking the owner first as any key that leaves the keystore is asked about, and
/// prints it once with how an agent uses it.
fn make_key(r: &Remote, name: &str) -> i32 {
    let (host, url) = (r.host().unwrap_or_default(), r.url().unwrap_or_default());
    let keys = match crate::root_store() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("couldn't read the node's root key: {e}");
            return 1;
        }
    };
    let question = format!(
        "Make a remote key, \"{name}\", that lets an agent use this node from anywhere through {host}, browser and logins included, spending up to {KEY_CAP_USDC} USDC a day, for {KEY_DAYS} days? Allow it only if you are setting that agent up just now."
    );
    if let Err(e) = unbrowse_core::load_or_create(keys.as_ref()) {
        eprintln!("couldn't make the node's root key: {e}");
        return 1;
    }
    if let Err(e) = crate::shell_owner_yes(keys.as_ref(), crate::root_in_file(), &question) {
        eprintln!("{e}");
        return 1;
    }
    match new_key(keys.as_ref(), name) {
        Ok(made) => {
            let token = made["token"].as_str().unwrap_or_default();
            println!();
            println!("Remote key \"{}\" (number {}), shown once:", made["agent"]["name"].as_str().unwrap_or_default(), made["agent"]["index"]);
            println!("  {token}");
            println!();
            println!("Claude Code:");
            println!("  {}", made["claude"].as_str().unwrap_or_default());
            println!("Any MCP client: {url}, with the header  Authorization: Bearer {token}");
            println!();
            println!("Whoever has this key can use this node through {host}, within {KEY_CAP_USDC} USDC a day, until it expires in {KEY_DAYS} days or you run `unbrowse-node remote revoke`.");
            0
        }
        Err(e) => {
            eprintln!("couldn't make the key: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gateway_is_named_by_its_host_and_dialled_at_its_attach() {
        assert_eq!(host_of("https://unbrowse.ai").as_deref(), Some("unbrowse.ai"));
        assert_eq!(host_of("https://Unbrowse.AI/").as_deref(), Some("unbrowse.ai"));
        assert_eq!(host_of("http://127.0.0.1:8787").as_deref(), Some("127.0.0.1:8787"));
        assert_eq!(host_of("ftp://unbrowse.ai"), None);
        assert_eq!(attach_url("https://unbrowse.ai/", "12D3KooWx", "own").as_deref(), Some("wss://unbrowse.ai/attach?as=own&peer=12D3KooWx"));
        assert_eq!(attach_url("http://127.0.0.1:8787", "p", "own").as_deref(), Some("ws://127.0.0.1:8787/attach?as=own&peer=p"));
        assert_eq!(attach_url("https://unbrowse.ai", "p", "public").as_deref(), Some("wss://unbrowse.ai/attach?as=public"));
        assert_eq!(signed("unbrowse.ai", "ab", "own"), b"unbrowse-attach/1\nunbrowse.ai\nab\nown");
        assert_eq!(signed("unbrowse.ai", "ab", "public"), b"unbrowse-attach/1\nunbrowse.ai\nab\npublic");
    }

    #[test]
    fn a_piece_of_an_answer_never_splits_a_character() {
        let s = "aé€😀".as_bytes();
        for max in 1..s.len() + 2 {
            let n = text_prefix(s, max);
            assert!(std::str::from_utf8(&s[..n]).is_ok(), "cut at {n} of max {max}");
        }
        assert_eq!(text_prefix(b"plain", 3), 3);
    }

    /// The URL is the node's: turned on, it takes the key the node has on the peer network, so the remote peer ID is
    /// the network's; turned off and on, the URL stays.
    #[test]
    fn the_url_names_the_nodes_own_peer_id_and_stays_across_off_and_on() {
        let _home = store::scratch_home("remote-url");
        let k = Keypair::generate_ed25519();
        let saved = json!({ "identity": "x", "anchor": "", "index": 0, "bits": 16, "key": hex::encode(k.to_protobuf_encoding().unwrap()) });
        std::fs::write(store::home().join("peer-key.json"), saved.to_string()).unwrap();
        let r = turn_on("https://unbrowse.ai/").unwrap();
        assert_eq!(r.peer(), Some(k.public().to_peer_id().to_string()));
        assert_eq!(r.url(), Some(format!("https://unbrowse.ai/p/{}/mcp", k.public().to_peer_id())));
        let off = turn_off().unwrap();
        assert!(!off.on);
        let again = turn_on("https://unbrowse.ai").unwrap();
        assert_eq!(again.url(), r.url());
        assert!(turn_on("unbrowse.ai").is_err(), "a gateway is an https address");
    }

    /// A remote key opens the node only on a message that came through its own gateway; every other key, only at the
    /// node's own door.
    #[test]
    fn a_remote_key_opens_the_node_only_through_its_gateway() {
        let _home = store::scratch_home("remote-keys");
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let (local, _) = agents::create(&keys, "local", 1.0, 30, 7788).unwrap();
        let local_token = agents::token_of(&unbrowse_core::RootKey::load(&keys).unwrap(), &local);
        let (_, remote) = agents::create_for_gateway(&keys, "remote", 1.0, 30, "unbrowse.ai").unwrap();
        assert!(agents::by_token(&keys, &remote).is_none(), "a remote key never opens the door");
        assert!(agents::by_gateway_token(&keys, &remote, "unbrowse.ai").is_some());
        assert!(agents::by_gateway_token(&keys, &remote, "elsewhere.example").is_none(), "nor another gateway");
        assert!(agents::by_gateway_token(&keys, &local_token, "unbrowse.ai").is_none(), "a door key never opens the gateway path");
        assert!(agents::by_token(&keys, &local_token).is_some());
        assert_eq!(arrived_via(), None);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (inside, spawned) = rt.block_on(ARRIVED.scope("unbrowse.ai".into(), async {
            let inside = arrived_via();
            let spawned = tokio::spawn(keep_arrival(async { arrived_via() })).await.unwrap();
            (inside, spawned)
        }));
        assert_eq!(inside.as_deref(), Some("unbrowse.ai"));
        assert_eq!(spawned.as_deref(), Some("unbrowse.ai"), "a task spawned to answer the message keeps how it arrived");
    }

    /// An OAuth sign-in: the owner is asked in the node's own dialog; a yes is a remote key for the gateway, named for
    /// the app, that opens the node through it; a no is a denial with no key; and past a few asks in a while the node
    /// refuses without asking, since anyone who knows its address can start one.
    #[test]
    fn a_sign_in_asks_the_owner_and_a_yes_is_a_key_for_the_gateway() {
        let _home = store::scratch_home("remote-sign-in");
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: crate::learn::Walks::default(),
            chain: crate::chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: crate::share::Share::default(),
        });
        turn_on("https://unbrowse.ai").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let run = |yes: bool, n: &str| {
            crate::owner_dialog::answer_in_test(Some(yes));
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            rt.block_on(sign_in(node.clone(), "unbrowse.ai".into(), n.into(), "Claude".into(), "claude.ai".into(), tx));
            match rt.block_on(rx.recv()) {
                Some(Message::Text(t)) => serde_json::from_str::<Value>(&t).unwrap(),
                other => panic!("{other:?}"),
            }
        };
        let yes = run(true, "a");
        assert_eq!((yes["t"].as_str(), yes["id"].as_str()), (Some("authorized"), Some("a")), "{yes}");
        let token = yes["token"].as_str().unwrap();
        let made = agents::by_gateway_token(node.keys.as_ref(), token, "unbrowse.ai").expect("a key for the gateway");
        assert_eq!(made.name, "Signed in: Claude");
        assert!(agents::by_token(node.keys.as_ref(), token).is_none(), "never a key for the door");
        let asked = crate::owner_dialog::asked_in_test();
        assert!(asked.last().is_some_and(|q| q.contains("\"Claude\"") && q.contains("claude.ai")), "{asked:?}");
        let no = run(false, "b");
        assert_eq!(no["t"], "denied", "{no}");
        assert_eq!(no.get("token"), None);
        for n in 0..3 {
            run(false, &format!("c{n}"));
        }
        let before = crate::owner_dialog::asked_in_test().len();
        let spam = run(true, "d");
        assert_eq!(spam["t"], "denied", "past five asks in ten minutes: {spam}");
        assert_eq!(crate::owner_dialog::asked_in_test().len(), before, "and the owner isn't asked");
    }

    /// A public peer: it attaches as `public` with a signature over that role, answers a caller who brought no key
    /// as its own public key, lists only the calling tools, refuses the rest as needing the caller's own node, and
    /// reads no one's browser for a session.
    #[test]
    fn a_public_peer_answers_anyone_with_calls_only() {
        use tokio_tungstenite::tungstenite::Message as M;
        let home = store::scratch_home("remote-public");
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        store::use_home(&home);
        assert!(credentials_held().is_empty(), "a fresh home holds no credential");
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: crate::learn::Walks::default(),
            chain: crate::chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: crate::share::Share::default(),
        });
        async fn next(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Value {
            loop {
                if let Some(Ok(M::Text(t))) = ws.next().await {
                    return serde_json::from_str(&t).unwrap();
                }
            }
        }
        /// The next answer: its status, and its body put back together from its pieces.
        async fn answer(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> (u64, Value) {
            let head = next(ws).await;
            let mut body = String::new();
            loop {
                let m = next(ws).await;
                match m["t"].as_str() {
                    Some("data") => body.push_str(m["chunk"].as_str().unwrap()),
                    _ => break,
                }
            }
            (head["status"].as_u64().unwrap(), serde_json::from_str(&body).unwrap())
        }
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let gateway_host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
            let r = turn_on_as(&format!("http://{gateway_host}"), true).unwrap();
            assert!(public_home());
            assert_eq!(r.url(), Some(format!("http://{gateway_host}/mcp")), "a public peer answers at the gateway's public address");
            assert!(crate::import::session("example.com").unwrap_err().contains("public peer"), "it reads no one's browser");
            agents::create_for_gateway(node.keys.as_ref(), "Public callers", PUBLIC_SPEND_PER_DAY_USDC, 30, &format!("public@{gateway_host}")).unwrap();
            let (n, attached) = (node.clone(), r.clone());
            tokio::spawn(async move {
                let _ = attach_once(n, &attached).await;
            });
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(tcp, |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                assert_eq!(req.uri().query(), Some("as=public"));
                Ok(res)
            })
            .await
            .unwrap();
            ws.send(M::Text(json!({ "t": "challenge", "proto": PROTO, "host": gateway_host, "nonce": "0a0b" }).to_string())).await.unwrap();
            let hello = next(&mut ws).await;
            let sig = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, hello["sig"].as_str().unwrap()).unwrap();
            assert!(r.keypair().unwrap().public().verify(&signed(&gateway_host, "0a0b", "public"), &sig), "signed as public");
            ws.send(M::Text(json!({ "t": "ready" }).to_string())).await.unwrap();
            ws.send(M::Text(json!({ "t": "req", "id": "1", "headers": { "accept": "application/json" }, "body": json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string() }).to_string())).await.unwrap();
            let (status, listed) = answer(&mut ws).await;
            assert_eq!(status, 200, "a caller with no key is answered: {listed}");
            let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
            assert!(!names.is_empty() && names.iter().all(|n| PUBLIC_TOOLS.contains(n)), "{names:?}");
            assert!(!names.contains(&"unbrowse_browse"));
            let m = json!({ "t": "req", "id": "2", "headers": {}, "body": json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "unbrowse_browse", "arguments": { "do": ["open", "https://example.com"] } } }).to_string() }).to_string();
            ws.send(M::Text(m)).await.unwrap();
            let (_, refused) = answer(&mut ws).await;
            let said: Value = serde_json::from_str(refused["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(said["outcome"], "not_allowed", "{said}");
            assert!(said["why"].as_str().unwrap().contains("needs your own node"));
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The node against a real gateway: the Worker in `wrangler dev` (unbrowse-landing, `npx wrangler dev -c
    /// wrangler.staging.jsonc --local`), at UNBROWSE_TEST_GATEWAY. An MCP client calls this node's URL there with its
    /// remote key and gets the node's own tools; with a door key, a refusal.
    #[test]
    #[ignore = "needs the gateway Worker running: UNBROWSE_TEST_GATEWAY=http://127.0.0.1:8787"]
    fn an_mcp_client_reaches_the_node_through_the_real_gateway() {
        let Ok(gateway) = std::env::var("UNBROWSE_TEST_GATEWAY") else { return };
        let home = store::scratch_home("remote-real-gateway");
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        store::use_home(&home);
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let (local, _) = agents::create(&keys, "local", 1.0, 30, 7788).unwrap();
        let local_token = agents::token_of(&unbrowse_core::RootKey::load(&keys).unwrap(), &local);
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: crate::learn::Walks::default(),
            chain: crate::chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: crate::share::Share::default(),
        });
        rt.block_on(async move {
            let r = turn_on(&gateway).unwrap();
            let (_, token) = agents::create_for_gateway(node.keys.as_ref(), "remote", 1.0, 30, &r.host().unwrap()).unwrap();
            let (n, attached) = (node.clone(), r.clone());
            tokio::spawn(async move {
                let _ = attach_once(n, &attached).await;
            });
            let url = r.url().unwrap();
            let ask = |token: String, url: String| async move {
                reqwest::Client::new()
                    .post(url)
                    .header("authorization", format!("Bearer {token}"))
                    .header("accept", "application/json, text/event-stream")
                    .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
                    .send()
                    .await
                    .unwrap()
            };
            // The node attaches within a moment of starting; the room says it isn't attached until it has.
            let mut listed = Value::Null;
            for _ in 0..50 {
                let r = ask(token.clone(), url.clone()).await;
                if r.status() == 200 {
                    listed = r.json().await.unwrap();
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            assert!(listed["result"]["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["name"] == "unbrowse_do")), "{listed}");
            let refused = ask(local_token, url).await;
            assert_eq!(refused.status(), 401);
            let said: Value = refused.json().await.unwrap();
            assert!(said["error"]["message"].as_str().unwrap().contains("doesn't open this node through this gateway"), "{said}");
            eprintln!("REMOTE_REAL_GATEWAY_OK {}", r.url().unwrap());
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A public peer behind the real gateway (the Worker in `wrangler dev`, with this peer's ID in PUBLIC_PEERS):
    /// anyone calls the gateway's `/mcp` with no key and hears the public peer, with calls only. The key is given as
    /// UNBROWSE_TEST_PUBLIC_KEY (protobuf, hex) so the gateway can name the peer before it starts.
    #[test]
    #[ignore = "needs the gateway Worker running with this peer named: UNBROWSE_TEST_GATEWAY, UNBROWSE_TEST_PUBLIC_KEY"]
    fn anyone_reaches_a_public_peer_through_the_real_gateway() {
        let (Ok(gateway), Ok(key)) = (std::env::var("UNBROWSE_TEST_GATEWAY"), std::env::var("UNBROWSE_TEST_PUBLIC_KEY")) else { return };
        let home = store::scratch_home("remote-real-public");
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        store::use_home(&home);
        Remote { on: false, gateway: String::new(), public: false, key: key.trim().into() }.save().unwrap();
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: crate::learn::Walks::default(),
            chain: crate::chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: crate::share::Share::default(),
        });
        rt.block_on(async move {
            let r = turn_on_as(&gateway, true).unwrap();
            agents::create_for_gateway(node.keys.as_ref(), "Public callers", PUBLIC_SPEND_PER_DAY_USDC, 30, &r.arrival().unwrap()).unwrap();
            let (n, attached) = (node.clone(), r.clone());
            tokio::spawn(async move {
                let _ = attach_once(n, &attached).await;
            });
            let url = r.url().unwrap();
            let ask = |body: Value| {
                let url = url.clone();
                async move {
                    let r = reqwest::Client::new().post(url).header("accept", "application/json, text/event-stream").header("authorization", "Bearer someone-elses-key").json(&body).send().await.unwrap();
                    (r.status().as_u16(), r.json::<Value>().await.unwrap_or(Value::Null))
                }
            };
            let mut hello = (0, Value::Null);
            for _ in 0..50 {
                hello = ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).await;
                if hello.1["result"]["serverInfo"]["name"] == "unbrowse-public-peer" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            assert_eq!(hello.1["result"]["serverInfo"]["name"], "unbrowse-public-peer", "{:?}", hello);
            let (status, listed) = ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
            assert_eq!(status, 200);
            let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
            assert!(!names.is_empty() && names.iter().all(|n| PUBLIC_TOOLS.contains(n)), "{names:?}");
            // A real call, from anyone: a public page that answers with data is called with no browser.
            let (_, called) = ask(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "unbrowse_do", "arguments": { "goal": "search Hacker News stories about rust", "url": "https://hn.algolia.com/api/v1/search?query=rust" } } })).await;
            let said: Value = serde_json::from_str(called["result"]["content"][0]["text"].as_str().unwrap_or("null")).unwrap_or(Value::Null);
            eprintln!("public call: outcome={} isError={}", said["outcome"], called["result"]["isError"]);
            assert_eq!(said["outcome"], "answered", "{}", serde_json::to_string(&said).unwrap_or_default().chars().take(600).collect::<String>());
            eprintln!("REMOTE_REAL_PUBLIC_OK {url} tools={}", names.join(","));
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The whole path against a gateway of the test's own: the node dials, proves its peer key over the gateway's
    /// nonce, answers a message carrying its remote key with its own MCP handler, and refuses one carrying a key for
    /// the door.
    #[test]
    fn a_node_attaches_proves_itself_and_answers_through_the_gateway() {
        use tokio_tungstenite::tungstenite::Message as M;
        let home = store::scratch_home("remote-attach");
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        store::use_home(&home);
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let (local, _) = agents::create(&keys, "local", 1.0, 30, 7788).unwrap();
        let local_token = agents::token_of(&unbrowse_core::RootKey::load(&keys).unwrap(), &local);
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: crate::learn::Walks::default(),
            chain: crate::chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: crate::share::Share::default(),
        });
        async fn next(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Value {
            loop {
                if let Some(Ok(M::Text(t))) = ws.next().await {
                    return serde_json::from_str(&t).unwrap();
                }
            }
        }
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            // The gateway names itself by the host the node dialled, port and all, and the key is made for that host.
            let gateway_host = format!("127.0.0.1:{port}");
            let r = turn_on(&format!("http://{gateway_host}")).unwrap();
            let peer = r.peer().unwrap();
            let (_, token) = agents::create_for_gateway(node.keys.as_ref(), "remote", 1.0, 30, &gateway_host).unwrap();
            let (n, attached) = (node.clone(), r.clone());
            tokio::spawn(async move {
                let _ = attach_once(n, &attached).await;
            });
            let (tcp, _) = listener.accept().await.unwrap();
            let want = format!("as=own&peer={peer}");
            let mut ws = tokio_tungstenite::accept_hdr_async(tcp, move |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                assert_eq!(req.uri().query(), Some(want.as_str()));
                Ok(res)
            })
            .await
            .unwrap();
            ws.send(M::Text(json!({ "t": "challenge", "proto": PROTO, "host": gateway_host, "nonce": "00ff" }).to_string())).await.unwrap();
            let hello = next(&mut ws).await;
            assert_eq!(hello["peer"], peer);
            let sig = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, hello["sig"].as_str().unwrap()).unwrap();
            let public = r.keypair().unwrap().public();
            assert!(public.verify(&signed(&gateway_host, "00ff", "own"), &sig), "the hello is signed by the peer's own key");
            ws.send(M::Text(json!({ "t": "ready" }).to_string())).await.unwrap();
            // Its own key: answered by the node's MCP handler, in pieces, then the end.
            let ask = |id: &str, token: &str| json!({ "t": "req", "id": id, "headers": { "authorization": format!("Bearer {token}"), "accept": "application/json" }, "body": json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string() }).to_string();
            ws.send(M::Text(ask("1", &token))).await.unwrap();
            let head = next(&mut ws).await;
            assert_eq!((head["t"].as_str(), head["id"].as_str(), head["status"].as_u64()), (Some("head"), Some("1"), Some(200)), "{head}");
            let mut body = String::new();
            loop {
                let m = next(&mut ws).await;
                match m["t"].as_str() {
                    Some("data") => body.push_str(m["chunk"].as_str().unwrap()),
                    Some("end") => break,
                    other => panic!("{other:?}: {m}"),
                }
            }
            let listed: Value = serde_json::from_str(&body).unwrap();
            assert!(listed["result"]["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["name"] == "unbrowse_do")), "{listed}");
            // The door's key: refused through the gateway.
            ws.send(M::Text(ask("2", &local_token))).await.unwrap();
            let head = next(&mut ws).await;
            assert_eq!(head["status"], 401, "{head}");
            let refused = next(&mut ws).await;
            assert!(refused["chunk"].as_str().unwrap().contains("doesn't open this node through this gateway"));
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&home);
    }
}
