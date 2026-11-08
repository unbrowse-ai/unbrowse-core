//! The owner's commands over agent keys.

use std::sync::Arc;

use serde::Serialize;

use crate::node::{Node, St};
use crate::{agents, chain, link, store};

pub(crate) fn agents_list() -> Vec<agents::Agent> {
    agents::list()
}

#[derive(Serialize)]
pub(crate) struct NewAgent {
    pub(crate) agent: agents::Agent,
    /// Shown once: the agent's address on this node and its token.
    pub(crate) setup: String,
}

/// Creates the key and, once the node is on the network, sets its cap and expiry on the chain (authorizeAgent), so the
/// contract enforces them too. A local node writes nothing to the chain: joining grants it (`agents::keep_granted`).
pub(crate) async fn agent_create(node: St<'_>, name: String, cap_usdc: f64, days: u64) -> Result<NewAgent, String> {
    let (mut agent, setup) = agents::create(node.key()?, &name, cap_usdc, days, node.info.api_port)?;
    if link::on_network(node).is_none() {
        node.events.emit("activity", ());
        return Ok(NewAgent { agent, setup });
    }
    match chain::authorize(&node.chain, node.key()?, agent.index, cap_usdc, agent.expires).await {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("authorising {}: {e}", agent.name),
    }
    node.events.emit("activity", ());
    Ok(NewAgent { agent, setup })
}

/// Sets an agent key's cap (under Advanced), then grants it on the chain at once if the owner has signed in.
pub(crate) fn agent_set_cap(node: &Arc<Node>, index: u32, cap_usdc: f64) -> Result<agents::Agent, String> {
    let a = agents::set_cap(index, cap_usdc)?;
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        let n = node.clone();
        rt.spawn(async move { agents::keep_granted(&n).await });
    }
    node.events.emit("activity", ());
    Ok(a)
}

/// Revokes here first, whatever the chain does: from this moment the key's token opens nothing on this node, and the
/// node signs nothing more for it. Then on the chain (vouchers signed before
/// still pay, nothing signed after does, US-004); a chain that is down or no longer knows the key is said in the
/// log, and never leaves the key live here.
pub(crate) async fn agent_revoke(node: St<'_>, index: u32) -> Result<agents::Agent, String> {
    let a = agents::revoke(index)?;
    if a.tx.is_some() {
        let on_chain = match node.key() {
            Ok(keys) => chain::revoke(&node.chain, keys, index).await,
            Err(e) => Err(e),
        };
        if let Err(e) = on_chain {
            eprintln!("revoking {} on the chain: {e}", a.name);
            agents::owe_revoke(index);
            store::log_activity(&store::Activity {
                at: store::now(),
                who: "You".into(),
                site: "This node".into(),
                what: format!("Revoked {}'s key here; the chain didn't take the revoke, so the node tries again", a.name),
                kind: "key".into(),
                result: "failed".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some(e),
            });
        }
    }
    node.events.emit("activity", ());
    Ok(a)
}

// ---- vault ----

#[derive(Serialize)]
pub(crate) struct AgentSpend {
    pub(crate) index: u32,
    pub(crate) spent: f64,
    pub(crate) cap: f64,
}

pub(crate) async fn agents_spend(node: St<'_>) -> Result<Vec<AgentSpend>, String> {
    let mut out = Vec::new();
    let epoch = chain::current_epoch(&node.chain).await?;
    for a in agents::list() {
        if let Ok((spent, cap)) = chain::agent_spend(&node.chain, node.key()?, a.index, epoch).await {
            out.push(AgentSpend { index: a.index, spent, cap });
        }
    }
    Ok(out)
}
