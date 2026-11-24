//! What the owner does to agent keys: the window's Access commands (`commands::OWNER_COMMANDS`) and `unbrowse-node
//! agent …` from a shell, beside the keys they make, cap and revoke.

use std::sync::Arc;

use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::{agents, chain, keystore, link, money, open_identity, owner_client, owner_dialog, store, Node, St};
use crate::agents::connect::{hand_out_token, Handout};

#[derive(Serialize)]
pub(crate) struct NewAgent {
    pub(crate) agent: agents::Agent,
    /// Shown once: how an agent connects. It names the agent, never its token (`agents::setup_for`).
    pub(crate) setup: String,
    /// The key's token, for a program of the owner's that hands it on itself (the SDK's `newAgent`, a test harness):
    /// only on this signed answer to the owner's token, never in `setup` and never shown by the window.
    pub(crate) token: String,
}

/// The token of agent `index`, read from the root key, for the one answer that hands it to the owner.
fn token_of_new(node: St<'_>, agent: &agents::Agent) -> Result<String, String> {
    let root = unbrowse_core::RootKey::load(node.key()?).map_err(|e| e.to_string())?;
    Ok(agents::token_of(&root, agent))
}

/// Creates the key and, once the node is on the network, sets its cap and expiry on the chain (authorizeAgent), so the
/// contract enforces them too. A local node writes nothing to the chain: joining grants it (`agents::keep_granted`).
pub(crate) async fn create(node: St<'_>, name: String, cap_usdc: f64, days: u64) -> Result<NewAgent, String> {
    let (mut agent, setup) = agents::create(node.key()?, &name, cap_usdc, days, node.info.api_port)?;
    let token = token_of_new(node, &agent)?;
    if link::on_network(node).is_none() {
        node.events.emit("activity", ());
        return Ok(NewAgent { agent, setup, token });
    }
    match chain::authorize(&node.chain, node.key()?, agent.index, cap_usdc, agent.expires).await {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("authorising {}: {e}", agent.name),
    }
    node.events.emit("activity", ());
    Ok(NewAgent { agent, setup, token })
}

/// Sets an agent key's cap (under Advanced), then grants it on the chain at once if the owner has signed in.
pub(crate) fn set_cap(node: &Arc<Node>, index: u32, cap_usdc: f64) -> Result<agents::Agent, String> {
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
pub(crate) async fn revoke(node: St<'_>, index: u32) -> Result<agents::Agent, String> {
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

/// `unbrowse-node agent new <name> [cap_usdc] [days]`: a key for an agent on a machine where no
/// one clicks Wallet, made from the same root key and authorised on the chain the same way. Prints the setup once.
pub(crate) fn new_cli(args: &[String]) -> i32 {
    const USAGE: &str = "usage: unbrowse-node agent new <name> [cap_usdc, 5 by default] [days]";
    let Some(name) = args.first() else {
        eprintln!("{USAGE}");
        return 2;
    };
    // A word that starts like a flag is one (`--help`), never a key's name: no key is made for it.
    if name.starts_with('-') {
        let help = matches!(name.as_str(), "--help" | "-h");
        if help {
            println!("{USAGE}");
        } else {
            eprintln!("{name} is not a name: {USAGE}");
        }
        return if help { 0 } else { 2 };
    }
    let num = |i: usize, d: f64| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (cap, days) = (num(1, agents::AUTO_CAP_USDC), num(2, 30.0) as u64);
    let keys = match keystore::root() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    match new_key(keys.as_ref(), name, cap, days) {
        Ok((_, setup)) => {
            println!("{setup}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// A new agent key from a shell, authorised on the chain when the node is on the network, with its one-time setup.
pub(crate) fn new_key(keys: &(dyn KeyStore + Send + Sync), name: &str, cap: f64, days: u64) -> Result<(agents::Agent, String), String> {
    new_key_in(keys, keystore::in_file(), name, cap, days)
}

/// `new_key`, with `key_in_file` saying whether the root key is in a file this user's programs read already: when
/// it isn't, a new key that can spend waits on the owner's yes, as `create` does.
pub(crate) fn new_key_in(keys: &(dyn KeyStore + Send + Sync), key_in_file: bool, name: &str, cap: f64, days: u64) -> Result<(agents::Agent, String), String> {
    let shown = name.chars().take(60).collect::<String>();
    owner_dialog::yes_from_shell(keys, key_in_file, &format!("Something on this computer is asking Unbrowse to make a new agent key, \"{shown}\", that may spend up to {cap} USDC an epoch for {days} days, and to hand back its token. Allow it only if you ran `unbrowse-node` to make it yourself just now."))?;
    let _ = open_identity(keys);
    let (mut agent, setup) = agents::create(keys, name, cap, days, store::api_port())?;
    // A local node writes nothing to the chain (R1.35), as `create` doesn't: joining grants the key
    // (`agents::keep_granted`).
    if link::on_network_now().is_none() {
        eprintln!("this agent uses this node's own and free routes now; once the node is on the network and its wallet holds USDC it pays for other people's routes too, up to its daily limit");
        return Ok((agent, setup));
    }
    let chain = chain::Chain::default();
    let authorised = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?.block_on(async {
        chain.start().await?;
        chain::authorize(&chain, keys, agent.index, cap, agent.expires).await
    });
    match authorised {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        // The running node holds the chain's folder and signs for it: it grants the new key itself (`agents::keep_granted`).
        Err(e) if e.contains("another Unbrowse process is running") => eprintln!("the running node grants this key to pay within the hour: this command signs nothing beside it"),
        Err(e) => eprintln!("the key works for free routes; authorising it to pay failed: {e}"),
    }
    Ok((agent, setup))
}

/// `unbrowse-node agent token [index]`: the token of a live agent key, on its own line, for a program on this machine
/// that starts the node and then talks to it as that agent (the SDKs' `start`): agent `index`, else the first key the
/// node made itself (`agents::ensure_first`). Read from the root key, as `unb connect` reads it: the same owner's
/// secret, so this tells nothing the owner's account couldn't already read. Exits 3 while there's no such key yet (a
/// node starting for the first time makes its first one once its key is open).
pub(crate) fn token_cli(args: &[String]) -> i32 {
    let index: Option<u32> = match args.first().map(|a| a.parse()) {
        None => None,
        Some(Ok(i)) => Some(i),
        Some(Err(_)) => {
            eprintln!("usage: unbrowse-node agent token [index]");
            return 2;
        }
    };
    let keys = match keystore::root() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("couldn't read the node's root key: {e}");
            return 1;
        }
    };
    match hand_out_token(keys.as_ref(), keystore::in_file(), index) {
        Ok(token) => {
            println!("{token}");
            0
        }
        Err(Handout::NoKey(why)) => {
            eprintln!("{why}");
            3
        }
        Err(Handout::Refused(why)) => {
            eprintln!("{why}");
            1
        }
    }
}

/// `agent bearer [on | off]`: whether the node takes an agent's or the owner's token sent as a plain bearer token, from
/// a client that doesn't sign its requests (`api/signed.rs`). On is asked about first (`shell_write`): a bearer token goes
/// to whatever answers at the node's address, and one that took or relays it keeps the token.
pub(crate) fn bearer_cli(args: &[String]) -> i32 {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    match args.first().map(String::as_str) {
        None => {}
        Some("on") => s.accept_bearer = true,
        Some("off") => s.accept_bearer = false,
        Some(_) => {
            eprintln!("usage: unbrowse-node agent bearer [on | off]");
            return 2;
        }
    }
    if !args.is_empty() {
        if let Err(e) = store::save_settings(&s) {
            eprintln!("{e}");
            return 1;
        }
    }
    if s.accept_bearer {
        println!("on: the node takes a token sent as a plain bearer token, from a client of a release before signed requests (an MCP client set up with an Authorization header). Whatever answers at the node's address while it is away gets such a token. `agent bearer off` once every client signs (`unbrowse connect` sets Claude Code up again).");
    } else {
        println!("off: the node takes signed requests only; a token is never sent. Clients of this release sign (the SDKs, `unb`, `unb mcp`, the window).");
    }
    0
}

/// `unbrowse-node agent cap <index> <usdc>`: under Advanced, what an agent key may spend an epoch (the node's own key
/// starts at 5 USDC, `agent.key_cap`). The running node keeps it at every renewal and grants it on the chain.
pub(crate) fn cap_cli(args: &[String]) -> i32 {
    let parsed = match args {
        [i, cap] => i.parse::<u32>().ok().zip(cap.parse::<f64>().ok()),
        _ => None,
    };
    let Some((index, cap)) = parsed else {
        eprintln!("usage: unbrowse-node agent cap <index> <dollars a day>   (agent indexes: the window's Access, or the SDK's agents())");
        return 2;
    };
    match owner_client::call("agent_set_cap", serde_json::json!({ "index": index, "cap_usdc": cap })) {
        Ok(a) => {
            println!("{}: a daily limit of ${}, kept at every renewal", a["name"].as_str().unwrap_or_default(), money::usdc(a["cap_usdc"].as_f64().unwrap_or(0.0)));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
