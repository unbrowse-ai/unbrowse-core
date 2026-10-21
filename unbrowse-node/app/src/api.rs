//! The node's door for agents, on this machine only (127.0.0.1). An agent authenticates with the token from its
//! setup string and does everything itself: finds a route by what it wants, has the node learn one when none fits
//! (the node's browser walks the page and picks the call that answers the goal), and calls it. Logins are offered
//! as references, never values. The owner's window only watches, approves and handles the money.
//!
//! The same three verbs, two ways:
//!
//!   HTTP   GET  /v1/routes?q=hn+search
//!          POST /v1/learn                {"url": "https://hn.algolia.com/?q=rust", "goal": "search HN stories"}
//!          POST /v1/routes/{id}/call     {"inputs": {"q": "tauri"}, "pays_usd": 12.5?}
//!          GET  /v1/whoami, GET /v1/logins
//!   MCP    POST /mcp  (Streamable HTTP, JSON responses): tools unbrowse_search, unbrowse_learn, unbrowse_call

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Emitter;

use crate::agents::{self, Agent, Pending};
use crate::{chain, learn, run, store, vault, Node};

type Reply = (StatusCode, Json<Value>);
type Fail = (StatusCode, String);

fn refuse(status: StatusCode, msg: &str) -> Reply {
    (status, Json(json!({ "error": msg })))
}

fn reply(r: Result<Value, Fail>) -> Reply {
    match r {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err((s, m)) => refuse(s, &m),
    }
}

fn agent(node: &Node, headers: &HeaderMap) -> Result<Agent, Fail> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or((StatusCode::UNAUTHORIZED, "send your agent token as a Bearer token".into()))?;
    if !node.unlocked() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, crate::WAITING_FOR_KEY.into()));
    }
    agents::by_token(node.keys.as_ref(), token).ok_or((StatusCode::UNAUTHORIZED, "unknown, revoked or expired agent key".into()))
}

fn route_json(r: &store::Route) -> Value {
    json!({ "id": r.id, "site": r.site, "what": r.what, "method": r.method, "path": r.path, "write": r.write,
            "listed": r.listing.as_ref().is_some_and(|l| l.live),
            "inputs": r.inputs.iter().map(|i| json!({ "name": i.name, "default": i.default, "secret": i.secret })).collect::<Vec<_>>() })
}

/// Tells the window something happened. A dev build also writes it to the log, so a run can be checked headless.
fn tell<T: serde::Serialize + Clone>(app: &tauri::AppHandle, event: &str, payload: &T) {
    if crate::DEV {
        eprintln!("{event} {}", serde_json::to_string(payload).unwrap_or_default());
    }
    let _ = app.emit(event, payload.clone());
}

// ---- the three verbs ----

fn do_search(query: &str) -> Value {
    json!({ "routes": learn::search(query).iter().map(route_json).collect::<Vec<_>>() })
}

async fn do_learn(node: &Arc<Node>, a: &Agent, url: String, goal: String) -> Result<Value, Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    if !store::load_settings().map_while_browsing {
        return Err((StatusCode::FORBIDDEN, "the owner has turned learning off".into()));
    }
    if goal.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "say what you want from the page in goal".into()));
    }
    let n = node.clone();
    let who = a.name.clone();
    let out = tokio::task::spawn_blocking(move || {
        let app = n.app.clone();
        let eye = move |e: learn::Eye| {
            tell(&app, "eye", &e);
        };
        let r = learn::learn_goal_as(&n.walks, &url, &goal, &who, &eye);
        if let Ok((route, _)) = &r {
            store::log_activity(&store::Activity {
                at: store::now(),
                who,
                site: route.site.clone(),
                what: format!("Asked the node to learn {}", route.what),
                kind: "learn".into(),
                result: "done".into(),
                ms: None,
                unb: None,
                tx: None,
                note: None,
            });
        }
        r
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = node.app.emit("activity", ());
    let (route, by) = out.map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;
    Ok(json!({ "route": route_json(&route), "picked_by": by, "next": format!("call it: POST /v1/routes/{}/call", route.id) }))
}

async fn do_call(node: &Arc<Node>, a: &Agent, id: String, inputs: HashMap<String, String>, pays_usd: Option<f64>, pays: bool) -> Result<Value, Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    let route = store::load_route(&id).ok_or((StatusCode::NOT_FOUND, "no such route; search or learn one".into()))?;
    let pays = pays || pays_usd.is_some();
    if agents::needs_approval(a, pays_usd, pays) {
        let pending = Pending {
            id: format!("{}-{}", a.index, store::now()),
            agent: a.name.clone(),
            site: route.site.clone(),
            what: route.what.clone(),
            amount_usd: pays_usd,
            threshold_usd: a.approval_usd,
            asked_at: store::now(),
            expires_at: 0,
        };
        let _ = node.app.emit("approval", &pending);
        if !node.approvals.ask(pending).await {
            return Err((StatusCode::FORBIDDEN, "the owner declined, or didn't answer within five minutes".into()));
        }
    }
    // A listed entry is a paid detail fetch (FR-6): its fee goes on the agent's running voucher, within the key's
    // cap, and only if the call passes. An unlisted route is the owner's own and costs nothing.
    let entry = chain::entry(&node.chain, &id).await.ok().flatten().filter(|e| e.live);
    let (mut spent, mut cap) = (0.0, 0.0);
    if entry.is_some() {
        match chain::agent_spend(&node.chain, node.keys.as_ref(), a.index).await {
            Ok((s, c)) if c > 0.0 => (spent, cap) = (s, c),
            _ => return Err((StatusCode::PAYMENT_REQUIRED, "this agent key isn't authorised to pay on the chain yet".into())),
        }
    }
    let who = a.name.clone();
    let route_id = id.clone();
    tell(&node.app, "call", &run::CallEvent::start(&route, &a.name, Some(a.index)));
    let r = tokio::task::spawn_blocking(move || run::call(&id, &inputs, &who))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let mut paid = None;
    if let Some(e) = &entry {
        let epoch = chain::current_epoch(&node.chain).await.unwrap_or(0);
        let line = chain::add_receipt(a.index, epoch, &route_id, e.fee, r.ok, spent, cap).map_err(|m| (StatusCode::PAYMENT_REQUIRED, m))?;
        paid = Some(line.amount);
    }
    tell(&node.app, "call", &run::CallEvent::end(&route, &a.name, Some(a.index), &r, paid));
    let _ = node.app.emit("activity", ());
    Ok(json!({ "ok": r.ok, "ms": r.ms, "data": r.data, "error": r.error, "paid_unb": paid }))
}

// ---- HTTP ----

async fn whoami(State(node): State<Arc<Node>>, headers: HeaderMap) -> Reply {
    reply(agent(&node, &headers).map(|a| json!({ "agent": a.name, "address": a.address, "node": node.info.name })))
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

async fn routes(State(node): State<Arc<Node>>, headers: HeaderMap, Query(q): Query<SearchQuery>) -> Reply {
    reply(agent(&node, &headers).map(|_| do_search(&q.q)))
}

#[derive(Deserialize)]
struct LearnBody {
    url: String,
    goal: String,
}

async fn learn_route(State(node): State<Arc<Node>>, headers: HeaderMap, Json(body): Json<LearnBody>) -> Reply {
    let a = match agent(&node, &headers) {
        Ok(a) => a,
        Err((s, m)) => return refuse(s, &m),
    };
    reply(do_learn(&node, &a, body.url, body.goal).await)
}

#[derive(Deserialize, Default)]
struct CallBody {
    #[serde(default)]
    inputs: HashMap<String, String>,
    /// What the call spends on the site, in dollars, if it is a payment.
    #[serde(default)]
    pays_usd: Option<f64>,
    /// The call is a payment whose amount the agent can't state.
    #[serde(default)]
    pays: bool,
}

async fn call(State(node): State<Arc<Node>>, Path(id): Path<String>, headers: HeaderMap, Json(body): Json<CallBody>) -> Reply {
    let a = match agent(&node, &headers) {
        Ok(a) => a,
        Err((s, m)) => return refuse(s, &m),
    };
    reply(do_call(&node, &a, id, body.inputs, body.pays_usd, body.pays).await)
}

async fn logins(State(node): State<Arc<Node>>, headers: HeaderMap) -> Reply {
    reply(agent(&node, &headers).map(|_| {
        json!({ "logins": vault::list().into_iter().map(|l| json!({ "ref": format!("vault:{}:{}", l.site, l.account), "site": l.site })).collect::<Vec<_>>() })
    }))
}

// ---- MCP (Streamable HTTP, answered as plain JSON) ----

fn tools() -> Value {
    json!([
        {
            "name": "unbrowse_search",
            "description": "Find routes this node already knows: a route calls a website's own API directly, no browser. Search by what you want to do or the site's name. Empty query lists all.",
            "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } } }
        },
        {
            "name": "unbrowse_learn",
            "description": "When no route fits: the node's browser walks the page once, finds the request that answers your goal, and keeps it as a route you can call from then on without a browser. Put what you'd search for in the URL's query (it becomes the route's input). Takes a few seconds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "A page that shows the data, e.g. https://hn.algolia.com/?q=rust" },
                    "goal": { "type": "string", "description": "What you want from it, in plain words, e.g. 'search Hacker News stories'" }
                },
                "required": ["url", "goal"]
            }
        },
        {
            "name": "unbrowse_call",
            "description": "Call a route with its inputs and get the site's JSON answer back. If the call spends money on the site, say how much in pays_usd: payments over your key's threshold wait for the owner's approval.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "route_id": { "type": "string" },
                    "inputs": { "type": "object", "additionalProperties": { "type": "string" } },
                    "pays_usd": { "type": "number" }
                },
                "required": ["route_id"]
            }
        }
    ])
}

async fn mcp(State(node): State<Arc<Node>>, headers: HeaderMap, Json(msg): Json<Value>) -> (StatusCode, Json<Value>) {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or_default();
    // Notifications get no answer.
    let Some(id) = id else { return (StatusCode::ACCEPTED, Json(Value::Null)) };
    let ok = |result: Value| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "result": result })));
    let err = |code: i64, message: String| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "error": { "code": code, "message": message } })));
    let text = |v: Value, is_error: bool| json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }], "isError": is_error });

    match method {
        "initialize" => ok(json!({
            "protocolVersion": msg.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "unbrowse-node", "version": node.info.version },
            "instructions": "Unbrowse turns websites into calls. Search for a route first; if none fits, learn one from a page that shows the data; then call it. Calls go straight to the site's own API, no browser."
        })),
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({ "tools": tools() })),
        "tools/call" => {
            let a = match agent(&node, &headers) {
                Ok(a) => a,
                Err((_, m)) => return err(-32001, m),
            };
            let name = msg.pointer("/params/name").and_then(|n| n.as_str()).unwrap_or_default();
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let r = match name {
                "unbrowse_search" => Ok(do_search(&s("query"))),
                "unbrowse_learn" => do_learn(&node, &a, s("url"), s("goal")).await,
                "unbrowse_call" if s("route_id").is_empty() => {
                    return err(-32602, "unbrowse_call needs route_id: the id unbrowse_search or unbrowse_learn returned".into())
                }
                "unbrowse_call" => {
                    let inputs: HashMap<String, String> = args
                        .get("inputs")
                        .and_then(|i| i.as_object())
                        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect())
                        .unwrap_or_default();
                    do_call(&node, &a, s("route_id"), inputs, args.get("pays_usd").and_then(|v| v.as_f64()), false).await
                }
                other => return err(-32602, format!("no tool {other}")),
            };
            match r {
                Ok(v) => ok(text(v, false)),
                Err((_, m)) => ok(text(json!({ "error": m }), true)),
            }
        }
        other => err(-32601, format!("method not found: {other}")),
    }
}

pub async fn serve(node: Arc<Node>, port: u16) -> Result<(), String> {
    let app = Router::new()
        .route("/v1/whoami", get(whoami))
        .route("/v1/routes", get(routes))
        .route("/v1/learn", post(learn_route))
        .route("/v1/routes/{id}/call", post(call))
        .route("/v1/logins", get(logins))
        .route("/mcp", post(mcp))
        .with_state(node);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("port {port}: {e}"))?;
    axum::serve(listener, app).await.map_err(|e| e.to_string())
}
