//! Connecting the owner's MCP clients to the node's agents (`agent connect` and its undo), and handing out an agent's token.

use crate::{agents, connect, heard, legacy, root_in_file, shell_owner_yes, store, St};

/// The node's address and the entry its Connect writes: `unb` beside this node, this node's own port.
pub(crate) fn client_entry(node: St<'_>) -> (String, serde_json::Value) {
    let base = format!("http://127.0.0.1:{}", node.info.api_port);
    let entry = connect::entry(std::path::Path::new(&agents::unb_program()), &base);
    (base, entry)
}

/// Where each connect run keeps what it changed, for `undo`.
pub(crate) fn records() -> std::path::PathBuf {
    store::home().join("connect")
}

pub(crate) fn clients(node: St<'_>) -> serde_json::Value {
    let (base, entry) = client_entry(node);
    let mut clients = connect::clients(&legacy::Machine::here(&base), &entry);
    heard::stamp(&mut clients);
    serde_json::json!({ "clients": clients })
}

/// The agent `unb mcp --agent first` speaks for, as `hand_out_token` picks it: the key the node made itself, else the
/// first live one.
pub(crate) fn first_live_agent() -> Option<agents::Agent> {
    let live = agents::live_through(None);
    live.iter().find(|a| a.auto).or_else(|| live.first()).cloned()
}

/// The first agent's name when connecting a client would hand out its token for the first time, which the owner is asked
/// about (`commands::asks_the_owner`); `None` when its grant is already there or the root key is in a plain file.
pub(crate) fn needs_yes() -> Option<String> {
    if root_in_file() {
        return None;
    }
    match first_live_agent() {
        Some(a) if agents::read_grant(a.index).is_some() && std::fs::read_to_string(agents::first_path()).ok().and_then(|f| f.trim().parse::<u32>().ok()) == Some(a.index) => None,
        Some(a) => Some(a.name),
        None => Some(agents::FIRST.to_string()),
    }
}

/// Connects the named clients: the first agent's grant is written (the owner's yes was asked for before this ran), then
/// `connect::connect` checks the entry answers and writes each client's config.
pub(crate) async fn connect(node: St<'_>, ids: Vec<String>) -> Result<serde_json::Value, String> {
    let chosen = ids.iter().map(|i| connect::Client::from_id(i).ok_or_else(|| format!("{}: not a client Unbrowse connects", i.chars().take(40).collect::<String>()))).collect::<Result<Vec<_>, _>>()?;
    if chosen.is_empty() {
        return Err("name the clients to connect".into());
    }
    let keys = node.key()?;
    let agent = match first_live_agent() {
        Some(a) => a,
        None => agents::ensure_first(keys, node.info.api_port)?.ok_or("this node has no live agent key: add one in Money, Agents, then connect")?,
    };
    let root = unbrowse_core::RootKey::load(keys).map_err(|e| format!("couldn't read the node's root key: {e}"))?;
    agents::write_grant(agent.index, &agents::token_of(&root, &agent), true)?;
    let (base, entry) = client_entry(node);
    let outcomes = tokio::task::spawn_blocking(move || {
        let m = legacy::Machine::here(&base);
        connect::connect(&m, &chosen, &entry, &records(), &connect::stamp(store::now()), connect::find_claude(&m).as_deref(), &mut connect::verify)
    })
    .await
    .map_err(|e| e.to_string())?;
    let done: Vec<&str> = outcomes.iter().filter(|o| o.ok).map(|o| o.name).collect();
    if !done.is_empty() {
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "You".into(),
            site: "This node".into(),
            what: format!("Connected {} as {}", done.join(", "), agent.name),
            kind: "key".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: None,
            note: None,
        });
    }
    Ok(serde_json::json!({ "results": outcomes }))
}

pub(crate) async fn undo() -> Result<serde_json::Value, String> {
    let restored = tokio::task::spawn_blocking(|| connect::undo(&records())).await.map_err(|e| e.to_string())??;
    Ok(serde_json::json!({ "restored": restored.into_iter().map(|(c, p)| serde_json::json!({ "id": c.id(), "name": c.name(), "path": p.display().to_string() })).collect::<Vec<_>>() }))
}

/// Why an agent's token wasn't handed out.
#[derive(Debug)]
pub(crate) enum Handout {
    /// No live key by that number (or none yet): exit 3, which `unb connect` waits on while a node makes its first.
    NoKey(String),
    /// The owner said no, or the root key couldn't be read.
    Refused(String),
}

/// Agent `index`'s token (else the node's first key's), for a client of the owner's: the one way it leaves the node's
/// keystore outside the node. While the root key is in the OS keystore, which other programs of this user can't read,
/// the owner is asked the first time, in the node's dialog, naming the agent; the yes is kept as that agent's grant
/// (`agents::write_grant`, owner-only), which `unb mcp --agent <n>` reads and this returns from then on without asking,
/// until the key is revoked. Any other agent, the node's first key included, is asked about apart, so a process that
/// holds one agent's grant gets no other agent's token without the owner. A root key kept in a plain file is this
/// user's to read already: nothing is asked then, as for every command that uses it (`shell_owner_yes`).
pub(crate) fn hand_out_token(keys: &dyn unbrowse_core::KeyStore, key_in_file: bool, index: Option<u32>) -> Result<String, Handout> {
    // A remote key is handed out by `remote`, never here: it opens the node only through its gateway.
    let live = agents::live_through(None);
    let Some(agent) = (match index {
        Some(i) => live.iter().find(|a| a.index == i),
        None => live.iter().find(|a| a.auto).or_else(|| live.first()),
    }) else {
        return Err(Handout::NoKey(match index {
            Some(i) => format!("no live agent key {i}: add an agent in the Unbrowse app (Agents, Add agent)"),
            None => "no live agent key yet: the node makes its first one once it has started".into(),
        }));
    };
    if let Some(token) = agents::read_grant(agent.index) {
        return Ok(token);
    }
    let question = format!(
        "Something on this computer is asking for the key of the agent \"{}\" (number {}), to act as that agent on this node and spend within its limit. Allow it only if you are setting that agent up just now (`unbrowse connect`, `unbrowse grant`, or its setup line).",
        agent.name, agent.index
    );
    shell_owner_yes(keys, key_in_file, &question).map_err(Handout::Refused)?;
    let root = unbrowse_core::RootKey::load(keys).map_err(|e| Handout::Refused(format!("couldn't read the node's root key: {e}")))?;
    let token = agents::token_of(&root, agent);
    agents::write_grant(agent.index, &token, index.is_none() || agent.auto).map_err(|e| Handout::Refused(format!("couldn't keep the grant: {e}")))?;
    Ok(token)
}
