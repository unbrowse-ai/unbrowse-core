//! What the owner does with the chain: the window's wallet, coin and claim commands (`commands::OWNER_COMMANDS`) and
//! `unbrowse-node chain …` / `coin …` from a shell, beside the chain they read and write.

use serde::Serialize;

use crate::{agents, chain, commands::{self, OwnerError}, keystore, link, money, open_identity, owner_client, rpc, store, sync::Locked, watchtower, Node, St};

#[derive(Serialize)]
pub(crate) struct ChainStatus {
    pub(crate) up: bool,
    pub(crate) error: Option<String>,
    pub(crate) rpc: String,
    /// `devnet`, or the live network the node runs on.
    pub(crate) network: String,
    pub(crate) deployment: Option<chain::Deployment>,
    /// A live network that answers but has no Settlement this node can use: payments aren't open there yet. Never on
    /// the devnet, whose contracts the node deploys itself.
    pub(crate) settlement_missing: bool,
    /// Whether payments work (`money::payments`): the windows show this, and work out nothing of their own.
    pub(crate) payments: &'static str,
    /// The second RPC (`check_rpc`): "not needed" on the devnet or a chain on this machine, else "named", "missing" or
    /// "misnamed" (`rpc::second_rpc_state`).
    pub(crate) second_rpc: &'static str,
    /// What is held back until a second RPC is named, or why the one named can't be used; none when nothing is.
    pub(crate) held_back: Option<String>,
}

pub(crate) fn status(node: St) -> ChainStatus {
    let d = node.chain.deployment.locked().clone();
    let mut error = node.chain_error.locked().clone();
    let mut settlement_missing = false;
    let live = node.chain.network().is_some();
    let (network, rpc) = match node.chain.network() {
        Some(net) => {
            // On a live network the chain can be up with no Settlement to use yet: that is why the money is down.
            settlement_missing = error.is_none() && d.is_none();
            error = error.or_else(|| node.chain.deployed().err());
            (net.name.to_string(), crate::gateway::shown(chain::url().as_str()))
        }
        None => (chain::DEVNET.to_string(), "Local devnet (Anvil)".into()),
    };
    let payments = money::payments(live, d.is_some(), settlement_missing, error.is_some());
    let (second_rpc, held_back) = if live { rpc::second_rpc_state() } else { ("not needed", None) };
    ChainStatus { up: d.is_some(), error, rpc, network, deployment: d, settlement_missing, payments, second_rpc, held_back }
}

pub(crate) async fn wallet(node: St<'_>) -> Result<chain::WalletView, String> {
    chain::wallet(&node.chain, node.key()?).await
}

pub(crate) async fn done(node: &Node, r: Result<String, String>) -> Result<String, String> {
    node.events.emit("activity", ());
    r
}

pub(crate) async fn faucet(node: St<'_>, amount: f64) -> Result<String, String> {
    done(node, chain::faucet(&node.chain, node.key()?, amount).await).await
}

pub(crate) async fn deposit(node: St<'_>, amount: f64) -> Result<String, String> {
    done(node, chain::deposit(&node.chain, node.key()?, amount).await).await
}

pub(crate) async fn request_withdraw(node: St<'_>, amount: f64) -> Result<String, String> {
    done(node, chain::request_withdraw(&node.chain, node.key()?, amount).await).await
}

pub(crate) async fn withdraw(node: St<'_>) -> Result<String, String> {
    // The owner's linked wallet, once confirmed, is where withdrawals go: earnings never wait at the node's own address.
    let to = link::payout(node).await?;
    done(node, chain::withdraw_to(&node.chain, node.key()?, to).await).await
}

/// Sends USDC from the node's own address on to one the owner names: the way out for a withdrawal or earnings paid
/// here with no linked wallet (`chain::send_usdc`).
pub(crate) async fn send(node: St<'_>, to: String, amount: f64) -> Result<String, String> {
    let to: alloy::primitives::Address = to.trim().parse().map_err(|_| format!("{} isn't an address", to.trim()))?;
    done(node, chain::send_usdc(&node.chain, node.key()?, to, amount).await).await
}

/// An entry id as the owner names it, under `k`.
pub(crate) fn entry_arg(a: &serde_json::Value, k: &str) -> Result<alloy::primitives::FixedBytes<32>, OwnerError> {
    let s: String = commands::arg(a, k)?;
    s.trim().parse().map_err(|_| commands::OwnerError::Failed(format!("{k}: {} isn't an entry id (0x and 64 hex digits)", s.trim())))
}

pub(crate) async fn coin_done(node: &Node, r: Result<chain::coins::CoinDone, String>) -> Result<chain::coins::CoinDone, String> {
    node.events.emit("activity", ());
    r
}

/// The listing's first buy `coin_dev_buy_bps` (`decide.dev-buy-default-on`): a share of the wallet's UNB, in basis
/// points, 100 (1%) by default and 0 for none.
#[derive(Serialize)]
pub(crate) struct DevBuy {
    pub(crate) bps: u32,
}

pub(crate) fn set_coin_dev_buy(bps: u32) -> Result<DevBuy, String> {
    if bps > 10_000 {
        return Err("the listing's first buy is a share of the wallet's UNB in basis points, 0 (none) to 10,000 (all of it)".into());
    }
    let _held = store::settings_held();
    let mut s = store::load_settings();
    s.coin_dev_buy_bps = bps;
    store::save_settings(&s)?;
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "You".into(),
        site: String::new(),
        what: if bps > 0 { format!("Listing launches each entry's coin with a first buy of {}% of your UNB", f64::from(bps) / 100.0) } else { "Listing launches no coin by itself".into() },
        kind: "coin".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some("Once a claim credits an entry to this wallet, the node launches its coin with that share of the UNB the wallet holds then, and stakes the coins for you".into()),
    });
    Ok(DevBuy { bps })
}

pub(crate) async fn advance_day(node: St<'_>) -> Result<(), String> {
    chain::advance_day(&node.chain).await
}

#[derive(Serialize)]
pub(crate) struct RouteChain {
    pub(crate) id: String,
    pub(crate) listed: bool,
    pub(crate) live: bool,
    pub(crate) fee: f64,
    /// Whether this node holds the route to serve for others (`held.json`; nothing on chain).
    pub(crate) held: bool,
    /// The entry's route coin, once launched (`coin.per-entry`), the coins of it the owner's wallet holds staked and
    /// unstaked, and the entry's rank (`rank.score`, in UNB; 0 is no rank).
    pub(crate) coin: Option<String>,
    pub(crate) staked: f64,
    pub(crate) held_coins: f64,
    pub(crate) rank: f64,
}

/// What the chain says about each route: listed, its fee, held by this node, and its coin, the owner's stake in it and
/// its rank.
pub(crate) async fn routes_on_chain(node: St<'_>) -> Result<Vec<RouteChain>, String> {
    let mut out = Vec::new();
    let held: std::collections::HashSet<String> = store::load_held().into_iter().map(|h| h.entry_id.to_ascii_lowercase()).collect();
    let mine = chain::coins::holdings(&node.chain, node.key()?).await.unwrap_or_default();
    let routes = store::load_routes();
    let ids: Vec<alloy::primitives::FixedBytes<32>> = routes
        .iter()
        .filter_map(|r| r.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| r.fetched.as_ref().map(|f| f.entry_id.clone())))
        .filter_map(|e| e.parse().ok())
        .collect();
    let ranks = chain::coins::ranks(&node.chain, &ids, chain::coins::RANK_WAIT).await;
    for r in routes {
        let entry = r.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| r.fetched.as_ref().map(|f| f.entry_id.clone()));
        let id = entry.as_deref().and_then(|e| e.parse::<alloy::primitives::FixedBytes<32>>().ok());
        let e = match id {
            Some(id) => chain::entry_by_hash(&node.chain, id).await?.map(|(_, e)| e),
            None => None,
        };
        let h = id.and_then(|id| mine.coins.iter().find(|h| h.entry.parse::<alloy::primitives::FixedBytes<32>>().ok() == Some(id)));
        out.push(RouteChain {
            id: r.id,
            listed: e.is_some(),
            live: e.as_ref().is_some_and(|e| e.live),
            fee: e.map(|e| e.fee).unwrap_or(0.0),
            held: entry.as_ref().is_some_and(|x| held.contains(&x.to_ascii_lowercase())),
            coin: h.map(|h| h.coin.clone()),
            staked: h.map_or(0.0, |h| h.lots.iter().map(|l| l.earning + l.pending).sum()),
            held_coins: h.map_or(0.0, |h| h.held),
            rank: id.and_then(|id| ranks.get(&id)).map_or(0.0, |r| r.score),
        });
    }
    Ok(out)
}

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

/// Claims every agent's passed lines for this epoch and the last (the claim window is one epoch), and the lines other
/// nodes' agents sent for calls this node served, and those it holds as a watchtower: now, when the owner asks, or once
/// they are worth their gas, as the claim loop does (`chain::ClaimWhen`), then the burn batch if this epoch's is due
/// (`chain::burn_batch`); and for the owner's own payers, the coin buys a fetch parked (`coins::complete_own_buys`),
/// route shares Settlement held (`coins::send_own_held`) and a sample of a held coin's price when one is due
/// (`coins::poke_due`). One claim that fails doesn't hold up the others: each is tried, and the first failure is
/// reported after.
pub(crate) async fn claim_all(node: &Node, when: chain::ClaimWhen) -> Result<u32, String> {
    let epoch = chain::current_epoch(&node.chain).await?;
    // The pass below visits only the windows still open. What closed unclaimed is said, or a node that was away never would.
    if let Err(e) = chain::tell_lapsed(&node.chain, node.key()?, epoch).await {
        eprintln!("claims: {e}");
    }
    let mut n = 0;
    let mut failed = None;
    let mut count = |r: Result<Option<String>, String>| match r {
        Ok(Some(_)) => n += 1,
        Ok(None) => {}
        Err(e) => {
            failed.get_or_insert(e);
        }
    };
    for a in agents::list() {
        for e in [epoch.saturating_sub(1), epoch] {
            count(chain::claim(&node.chain, node.key()?, a.index, e, when).await);
        }
    }
    count(chain::claim_owed(&node.chain, node.key()?, when).await);
    // The lines this node holds as a watchtower for payers whose nodes are away, in the last stretch of their window.
    count(watchtower::claim_watched(node, when).await);
    // The burn batch is no claim, so it isn't counted, but its failure is said like one.
    if let Err(e) = chain::burn_batch(&node.chain, node.key()?, when).await {
        failed.get_or_insert(e);
    }
    // A fetch's buy that couldn't run in its claim is parked for (coin, payer): the owner's own are completed here, as
    // the route shares Settlement held when the fetch's call failed are sent on, and the coins they buy are sampled for
    // the fetch's drift bound (`chain::coins`). None of these is a claim, so none is counted; a failure is said.
    if let Err(e) = chain::coins::send_own_held(&node.chain, node.key()?).await {
        failed.get_or_insert(e);
    }
    if let Err(e) = chain::coins::complete_own_buys(&node.chain, node.key()?).await {
        failed.get_or_insert(e);
    }
    if let Err(e) = chain::coins::poke_due(&node.chain, node.key()?).await {
        failed.get_or_insert(e);
    }
    if n > 0 {
        node.events.emit("activity", ());
    }
    failed.map_or(Ok(n), Err)
}

/// The owner's claim: every line that can be paid goes now, worth its gas or not.
pub(crate) async fn claim_now(node: St<'_>) -> Result<u32, String> {
    claim_all(node, chain::ClaimWhen::Now).await
}

pub(crate) async fn board(node: St<'_>) -> Result<Vec<chain::BoardRow>, String> {
    chain::board(&node.chain).await
}

/// `unbrowse-node chain …`: which chain the node runs on, from a shell.
///
///   unbrowse-node chain                 the chain, its RPC, and whether its Settlement is deployed
///   unbrowse-node chain <name>          devnet (the node's own Anvil), arc-testnet or arc-mainnet, from the next start
///   unbrowse-node chain kept           the writes that must not go twice whose fate the node can't prove yet
///   unbrowse-node chain kept release <key>
///                                       forgets one after you checked the chain (asked in your own dialog)
///   unbrowse-node chain deploy [--pool <usdc> <unb>]
///                                       deploys the domain proofs, the four route-coin contracts and Settlement (and
///                                       UNB and a pool where the network names none) to the live chain, signed by the
///                                       owner's key, and writes ~/.unbrowse/networks/<name>.json. The curves' fee
///                                       recipient comes from the operator's machine
///                                       (`UNBROWSE_<NET>_FEE_RECIPIENT`).
///   unbrowse-node chain deploy … --pool <usdc> <unb>
///                                       the same, seeding the stand-in pool with that much of each from the owner's
///                                       own (minted where the owner deployed the token): needed beside a network's
///                                       own USDC, whose seed is never assumed
pub(crate) fn cli(args: &[String]) -> i32 {
    let done = match args.first().map(String::as_str) {
        None => show(),
        Some("deploy") => deploy_args(&args[1..]).and_then(|(seed, open)| deploy(seed, &open)),
        // Through the running node, which keeps them: letting one go asks in the owner's dialog.
        Some("kept") => match &args[1..] {
            [] => owner_client::call("chain_kept", serde_json::json!({})).map(|v| println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default())),
            [r, key] if r == "release" => owner_client::call("chain_kept_release", serde_json::json!({ "key": key })).map(|_| println!("let go: the node sends {key} again if it is still wanted")),
            _ => Err("unbrowse-node chain kept [release <key>]".into()),
        },
        Some(name) if args.len() == 1 && chain::names().contains(&name) => {
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.chain = name.into();
            store::save_settings(&s).map(|_| {
                println!("{name}: the node runs on it from its next start (`unbrowse restart` now)");
                if let Some(env) = std::env::var("UNBROWSE_CHAIN").ok().filter(|e| !e.trim().is_empty() && e != name) {
                    println!("UNBROWSE_CHAIN={env} is set in this shell, and a node started from it runs on {env} instead");
                }
            })
        }
        _ => {
            eprintln!(
                "usage: unbrowse-node chain [{} | deploy [--pool <usdc> <unb>]]",
                chain::names().join(" | ")
            );
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// What `chain` says with no argument. It reads the setting and the network's file, never the chain.
fn show() -> Result<(), String> {
    let why = match std::env::var("UNBROWSE_CHAIN").ok().filter(|e| !e.trim().is_empty()) {
        Some(_) => "UNBROWSE_CHAIN",
        None => "the setting",
    };
    match chain::chosen()? {
        chain::Mode::Devnet => println!("devnet ({why}): the node's own Anvil on 127.0.0.1, with test UNB from its faucet"),
        chain::Mode::Live(l) => {
            println!("{} ({why}), chain {}, RPC {}", l.net.name, l.net.chain_id, l.rpc);
            let home = chain::home_network_file(l.net);
            let from = if home.exists() { home.display().to_string() } else { format!("the built-in networks/{}.json", l.net.name) };
            match chain::network_file(l.net)?.deployment {
                Some(d) => println!(
                    "Settlement {:#x}, USDC {:#x}, UNB {:#x}, pool {:#x}, from block {} ({from})",
                    d.settlement, d.usdc, d.unb, d.pool, d.block
                ),
                None => println!("{} ({from})", chain::not_deployed(l.net.name)),
            }
        }
    }
    Ok(())
}

/// `chain deploy`'s flags: the pool's seed, if any, and the open value, required (`chain::OpenValues`).
pub(crate) fn deploy_args(args: &[String]) -> Result<(Option<chain::PoolSeed>, chain::OpenValues), String> {
    let num = |flag: &str, v: Option<&String>| -> Result<f64, String> {
        v.and_then(|v| v.parse::<f64>().ok()).filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{flag} takes a number above zero"))
    };
    let mut seed = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--pool" => {
                let (usdc, unb) = (num(flag, args.get(i + 1))?, num(flag, args.get(i + 2))?);
                seed = Some(chain::PoolSeed { usdc, unb });
                i += 3;
                continue;
            }
            other => return Err(format!("`chain deploy` doesn't take {other}")),
        }
    }
    let open = chain::OpenValues {};
    open.units()?;
    Ok((seed, open))
}

/// `chain deploy`: the shared contracts on the live chain, signed by the owner's key, then what to copy into the
/// repository so every node on the network uses them. `seed` is what a stand-in pool is seeded with; `open` the values
/// the papers leave to the owner.
pub(crate) fn deploy(seed: Option<chain::PoolSeed>, open: &chain::OpenValues) -> Result<(), String> {
    let chain::Mode::Live(l) = chain::chosen()? else {
        return Err("`chain deploy` is for a live chain (`unbrowse-node chain arc-testnet` first); the devnet deploys its own contracts when it starts".into());
    };
    // The node writes with the key this deploy signs with (claims, stakes, its heartbeat). One of its writes landing
    // between the contracts that name each other takes a nonce the set counts on.
    if owner_client::listening(store::api_port()) {
        return Err("the node is running here, and it writes with the key a deploy signs with: stop it first (quit the app, or stop its service), deploy, then start it again".into());
    }
    let keys = keystore::root()?;
    let owner = open_identity(keys.as_ref())?.address;
    println!("deploying the domain proofs, the route-coin contracts and Settlement, and the tokens and pool the network's file doesn't name, on {} ({}) as {owner}: its gas is paid from that address", l.net.name, l.rpc);
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let (path, file) = rt.block_on(chain::deploy_shared(&l, keys.as_ref(), seed, open))?;
    let d = file.deployment.as_ref().ok_or("the deployment wasn't recorded")?;
    println!(
        "deployed on {}: Settlement {:#x}, USDC {:#x} ({} decimals), UNB {:#x}, pool {:#x}, route coins {:#x}, in block {}",
        l.net.name,
        d.settlement,
        d.usdc,
        d.usdc_decimals,
        d.unb,
        d.pool,
        d.coins.route_coins,
        d.block
    );
    println!("wrote {}: this node uses it from its next start", path.display());
    println!("for every node on {}, put this in unbrowse-node/app/networks/{}.json:", l.net.name, l.net.name);
    println!("{}", serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?);
    Ok(())
}

/// `unbrowse-node coin ...`: the owner's route coins (spec ch. 6), each through its owner command (`coin_*`):
/// - `coin` / `coin list`: what the wallet holds per coin, staked lots, earnings to claim and parked buys;
/// - `coin launch <entry> <unb>`: launches an entry of this wallet's with that first buy;
/// - `coin buy <entry> <unb>` / `coin sell <entry> <coins>`: a trade at the quote less 1%;
/// - `coin stake <entry> <coins> [<delay seconds>]`, `coin unstake <entry> <delay seconds> <coins>`,
///   `coin withdraw <entry> <delay seconds>`, `coin claim <entry>`;
/// - `coin delay [<seconds>]`: the exit delay a fetch's stake for this wallet uses;
/// - `coin dev-buy [<basis points>]`: the share of the wallet's UNB listing launches a newly credited entry's coin with
///   and stakes, 100 (1%) by default; 0 is none.
pub(crate) fn coin_cli(args: &[String]) -> i32 {
    use serde_json::json;
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let n = |x: &str| x.trim().parse::<f64>().ok();
    let secs = |x: &str| x.trim().parse::<u64>().ok();
    let call = match a.as_slice() {
        [] | ["list"] => ("coin_holdings", json!({})),
        ["launch", e, unb] => ("coin_launch", json!({ "entry": e, "unb": n(unb) })),
        ["buy", e, unb] => ("coin_buy", json!({ "entry": e, "unb": n(unb) })),
        ["sell", e, coins] => ("coin_sell", json!({ "entry": e, "coins": n(coins) })),
        ["stake", e, coins] => ("coin_stake", json!({ "entry": e, "coins": n(coins), "delay": null })),
        ["stake", e, coins, delay] => ("coin_stake", json!({ "entry": e, "coins": n(coins), "delay": secs(delay) })),
        ["unstake", e, delay, coins] => ("coin_unstake", json!({ "entry": e, "delay": secs(delay), "coins": n(coins) })),
        ["withdraw", e, delay] => ("coin_withdraw", json!({ "entry": e, "delay": secs(delay) })),
        ["claim", e] => ("coin_claim", json!({ "entry": e })),
        ["delay"] => ("coin_fetch_delay", json!({ "delay": null })),
        ["delay", d] => ("coin_fetch_delay", json!({ "delay": secs(d) })),
        ["dev-buy"] => ("coin_dev_buy", json!({ "bps": null })),
        ["dev-buy", bps] => ("coin_dev_buy", json!({ "bps": bps.trim().parse::<u32>().ok() })),
        _ => {
            eprintln!("usage: unbrowse-node coin [list | launch <entry> <unb> | buy <entry> <unb> | sell <entry> <coins> | stake <entry> <coins> [<delay s>] | unstake <entry> <delay s> <coins> | withdraw <entry> <delay s> | claim <entry> | delay [<s>] | dev-buy [<basis points>]]");
            return 2;
        }
    };
    match owner_client::call(call.0, call.1) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
