//! The node's door for agents: a small HTTP API on this machine only (127.0.0.1). An agent authenticates with the
//! token from its setup string; it can list the routes this node knows and call them. Logins are offered as
//! references, never values.
//!
//!   GET  /v1/whoami
//!   GET  /v1/routes
//!   POST /v1/routes/{id}/call   {"inputs": {..}, "pays_usd": 12.5?}
//!   GET  /v1/logins

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Emitter;

use crate::agents::{self, Pending};
use crate::{run, store, vault, Node};

type Reply = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, msg: &str) -> Reply {
    (status, Json(json!({ "error": msg })))
}

fn agent(node: &Node, headers: &HeaderMap) -> Result<agents::Agent, Reply> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "send your agent token as a Bearer token"))?;
    agents::by_token(node.keys.as_ref(), token).ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "unknown, revoked or expired agent key"))
}

async fn whoami(State(node): State<Arc<Node>>, headers: HeaderMap) -> Reply {
    match agent(&node, &headers) {
        Ok(a) => (StatusCode::OK, Json(json!({ "agent": a.name, "address": a.address, "node": node.info.name }))),
        Err(e) => e,
    }
}

async fn routes(State(node): State<Arc<Node>>, headers: HeaderMap) -> Reply {
    if let Err(e) = agent(&node, &headers) {
        return e;
    }
    let list: Vec<Value> = store::load_routes()
        .into_iter()
        .map(|r| json!({ "id": r.id, "site": r.site, "what": r.what, "method": r.method, "path": r.path, "write": r.write,
                         "inputs": r.inputs.iter().map(|i| json!({ "name": i.name, "default": i.default, "secret": i.secret })).collect::<Vec<_>>() }))
        .collect();
    (StatusCode::OK, Json(json!({ "routes": list })))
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
        Err(e) => return e,
    };
    if store::load_settings().paused {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner");
    }
    let Some(route) = store::load_route(&id) else { return refuse(StatusCode::NOT_FOUND, "no such route") };
    let pays = body.pays || body.pays_usd.is_some();
    if agents::needs_approval(&a, body.pays_usd, pays) {
        let pending = Pending {
            id: format!("{}-{}", a.index, store::now()),
            agent: a.name.clone(),
            site: route.site.clone(),
            what: route.what.clone(),
            amount_usd: body.pays_usd,
            threshold_usd: a.approval_usd,
            asked_at: store::now(),
            expires_at: 0,
        };
        let _ = node.app.emit("approval", &pending);
        if !node.approvals.ask(pending).await {
            return refuse(StatusCode::FORBIDDEN, "the owner declined, or didn't answer within five minutes");
        }
    }
    let who = a.name.clone();
    let result = tokio::task::spawn_blocking(move || run::call(&id, &body.inputs, &who)).await;
    let _ = node.app.emit("activity", ());
    match result {
        Ok(Ok(r)) => (StatusCode::OK, Json(json!({ "ok": r.ok, "ms": r.ms, "data": r.data, "error": r.error }))),
        Ok(Err(e)) => refuse(StatusCode::BAD_REQUEST, &e),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn logins(State(node): State<Arc<Node>>, headers: HeaderMap) -> Reply {
    if let Err(e) = agent(&node, &headers) {
        return e;
    }
    let refs: Vec<Value> = vault::list().into_iter().map(|l| json!({ "ref": format!("vault:{}:{}", l.site, l.account), "site": l.site })).collect();
    (StatusCode::OK, Json(json!({ "logins": refs })))
}

pub async fn serve(node: Arc<Node>, port: u16) -> Result<(), String> {
    let app = Router::new()
        .route("/v1/whoami", get(whoami))
        .route("/v1/routes", get(routes))
        .route("/v1/routes/{id}/call", post(call))
        .route("/v1/logins", get(logins))
        .with_state(node);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("port {port}: {e}"))?;
    axum::serve(listener, app).await.map_err(|e| e.to_string())
}
