//! `unbrowse-node agent new|token|cap …`: agent keys made, shown and capped from a shell.

use crate::cli::owner_call;
use crate::node::{open_identity, root_store};
use crate::{agents, chain, link, money, store};

/// `unbrowse-node agent new <name> [cap_usdc] [days]`: a key for an agent on a machine where no
/// one clicks Wallet, made from the same root key and authorised on the chain the same way. Prints the setup once.
pub(crate) fn agent_new(args: &[String]) -> i32 {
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
    let keys = match root_store() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let _ = open_identity(keys.as_ref());
    let (mut agent, setup) = match agents::create(keys.as_ref(), name, cap, days, store::api_port()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    // A local node writes nothing to the chain (R1.35), as `agent_create` doesn't: joining grants the key
    // (`agents::keep_granted`).
    if link::on_network_now().is_none() {
        eprintln!("this agent uses this node's own and free routes now; once the node is on the network and its wallet holds USDC it pays for other people's routes too, up to its daily limit");
        println!("{setup}");
        return 0;
    }
    let chain = chain::Chain::default();
    let authorised = tokio::runtime::Runtime::new().expect("runtime").block_on(async {
        chain.start().await?;
        chain::authorize(&chain, keys.as_ref(), agent.index, cap, agent.expires).await
    });
    match authorised {
        Ok(tx) => {
            agents::set_tx(agent.index, &tx);
            agent.tx = Some(tx);
        }
        Err(e) => eprintln!("the key works for free routes; authorising it to pay failed: {e}"),
    }
    println!("{setup}");
    0
}

/// `unbrowse-node agent token [index]`: the token of a live agent key, on its own line, for a program on this machine
/// that starts the node and then talks to it as that agent (the SDKs' `start`): agent `index`, else the first key the
/// node made itself (`agents::ensure_first`). Read from the root key, as `unb connect` reads it: the same owner's
/// secret, so this tells nothing the owner's account couldn't already read. Exits 3 while there's no such key yet (a
/// node starting for the first time makes its first one once its key is open).
pub(crate) fn agent_token_cli(args: &[String]) -> i32 {
    let index: Option<u32> = match args.first().map(|a| a.parse()) {
        None => None,
        Some(Ok(i)) => Some(i),
        Some(Err(_)) => {
            eprintln!("usage: unbrowse-node agent token [index]");
            return 2;
        }
    };
    let now = store::now();
    let live: Vec<agents::Agent> = agents::list().into_iter().filter(|a| !a.revoked && a.expires > now).collect();
    let Some(agent) = (match index {
        Some(i) => live.iter().find(|a| a.index == i),
        None => live.iter().find(|a| a.auto).or_else(|| live.first()),
    }) else {
        match index {
            Some(i) => eprintln!("no live agent key {i}: add an agent in the Unbrowse app (Money, Agents) or with `unbrowse agent new <name>`"),
            None => eprintln!("no live agent key yet: the node makes its first one once it has started"),
        }
        return 3;
    };
    let root = match root_store().and_then(|k| unbrowse_core::RootKey::load(k.as_ref()).map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("couldn't read the node's root key: {e}");
            return 1;
        }
    };
    println!("{}", agents::token_of(&root, agent));
    0
}

/// `unbrowse-node agent cap <index> <usdc>`: under Advanced, what an agent key may spend an epoch (the node's own key
/// starts at 5 USDC, `agent.key_cap`). The running node keeps it at every renewal and grants it on the chain.
pub(crate) fn agent_cap_cli(args: &[String]) -> i32 {
    let parsed = match args {
        [i, cap] => i.parse::<u32>().ok().zip(cap.parse::<f64>().ok()),
        _ => None,
    };
    let Some((index, cap)) = parsed else {
        eprintln!("usage: unbrowse-node agent cap <index> <dollars a day>   (agent indexes: the window's Access, or the SDK's agents())");
        return 2;
    };
    match owner_call("agent_set_cap", serde_json::json!({ "index": index, "cap_usdc": cap })) {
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
