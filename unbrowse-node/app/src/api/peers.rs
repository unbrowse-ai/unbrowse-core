//! What other nodes send this node: receipts for calls it served, reserve leaves and roots, and its proof of itself.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::json;

use crate::agents::{self};
use crate::node::Node;
use crate::{chain, network, store};
use super::{Reply, refuse};

// ---- what other nodes send this node ----

/// Why `/v1/remote/call/{id}` runs nothing now: a node used to run its listed routes for other nodes' agents there. A
/// caller now fetches the body and runs it itself, so this answers an older node with the reason, for one release.
pub(super) const NO_REMOTE_CALLS: &str = "this node no longer runs routes for other nodes: a caller fetches the route's body over the peer network, pays for it and runs it on its own node, under its own session. Update the calling node: a released node updates itself while automatic updates are on (Settings), else install the newest release (`npm install -g unbrowse`).";

pub(super) async fn retired_remote_call() -> Reply {
    refuse(StatusCode::GONE, NO_REMOTE_CALLS)
}

/// A line a caller's agent signed for a use of one of this node's entries whose body this node served: checked, then
/// kept for the node's next claim.
pub(super) async fn serve_remote_receipt(State(node): State<Arc<Node>>, Json(paid): Json<chain::PaidLine>) -> Reply {
    match network::accept_receipt(&node.chain, node.keys.as_ref(), &paid).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &e),
    }
}

/// `POST /v1/remote/reserve/leaf`: a listing's leaf for the reserve's next root, signed by its sender (R2.20). Only a
/// node that posts the reserve's roots takes one (`reserve::accept`).
pub(super) async fn reserve_leaf(State(node): State<Arc<Node>>, Json(sent): Json<crate::reserve::Sent>) -> Reply {
    match crate::reserve::accept(&node.chain, &sent).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => refuse(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Deserialize)]
pub(super) struct SinceQuery {
    #[serde(default)]
    since: u64,
}

/// `GET /v1/remote/reserve/roots?since=<block>`: the roots this node posted for the reserve, each with its leaf list,
/// so each contributor finds its leaf's place and proof.
pub(super) async fn reserve_roots(State(node): State<Arc<Node>>, Query(q): Query<SinceQuery>) -> Json<Vec<crate::listing::Posted>> {
    Json(crate::reserve::roots(&node.chain, q.since))
}

#[derive(Deserialize)]
pub(super) struct ProofQuery {
    challenge: String,
}

/// `GET /v1/node/proof?challenge=<32 bytes, hex>`: this node, proving it is the node a client means before the client
/// sends it anything: the owner's key signs the challenge with the port (`network::proven`, for other nodes), and
/// each live agent's token answers it (`unbrowse_core::node_proof`, for the node's own agents). Neither tells the
/// asker anything it can use.
pub(super) async fn node_proof(State(node): State<Arc<Node>>, Query(q): Query<ProofQuery>) -> Reply {
    use alloy::signers::SignerSync;
    let challenge: alloy::primitives::FixedBytes<32> = match q.challenge.parse() {
        Ok(c) => c,
        Err(_) => return refuse(StatusCode::BAD_REQUEST, "the challenge is 32 bytes, in hex"),
    };
    if !node.unlocked() {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, crate::node::WAITING_FOR_KEY);
    }
    let port = node.info.api_port;
    let (Ok(owner), Ok(root)) = (chain::owner_signer(node.keys.as_ref()), unbrowse_core::RootKey::load(node.keys.as_ref())) else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, crate::node::WAITING_FOR_KEY);
    };
    let Ok(sig) = owner.sign_hash_sync(&network::endpoint_digest(port, &challenge)) else {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "couldn't sign");
    };
    let agents: Vec<String> = agents::list()
        .into_iter()
        .filter(|a| !a.revoked && a.expires > store::now())
        .map(|a| hex::encode(unbrowse_core::node_proof(&agents::token_of(&root, &a), port, challenge.as_slice())))
        .collect();
    (StatusCode::OK, Json(json!({ "address": format!("{:#x}", owner.address()), "signature": format!("0x{}", hex::encode(sig.as_bytes())), "agents": agents })))
}
