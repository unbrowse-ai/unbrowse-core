//! Calling a route: running it, billing the use, and calling an entry another node listed.

use super::*;

/// Calls route `id`, or another contributor's entry by its id, at once: nothing waits for the owner. A network entry
/// whose body this node fetched before runs from that copy, with no new payment (R3.12); else its body is fetched and
/// its fee paid by the node, within the key's cap and the owner's per-fetch maximum (`call_entry`).
#[cfg(test)]
pub(crate) async fn do_call(node: &Arc<Node>, a: &Agent, id: String, inputs: HashMap<String, String>) -> Result<Value, Fail> {
    do_call_fields(node, a, id, inputs, Vec::new()).await
}

/// The same, handing back `fields` of the answer besides the route's defaults (`*` for the whole of it).
pub(crate) async fn do_call_fields(node: &Arc<Node>, a: &Agent, id: String, inputs: HashMap<String, String>, fields: Vec<String>) -> Result<Value, Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    // The record loaded here is the one the vault is checked against and the call runs.
    let route = store::load_route(&id).or_else(|| is_network_entry(&id).then(|| share::cached(&id)).flatten());
    if route.is_none() && !is_network_entry(&id) {
        return Err((StatusCode::NOT_FOUND, "no such route: search, or say what you want with unbrowse_do".into()));
    }
    match route {
        // A body this node keeps runs free, unless the owner gave its word to release a bounty on a report of this
        // entry: then the call is paid again, so its line can be the named call that releases it (R8.26, spec §88).
        Some(route) if !named_call_due(node, a, &id).await => run_route(node, a, route, inputs, None, fields).await,
        _ => call_entry(node, a, &id, inputs, "", false, fields).await,
    }
}

/// Whether a call by `a` to the network entry `id` should be paid for even from a kept body: the owner gave its word to
/// release one of its bounty stakes on a report of this entry, no line names it yet, and this agent's calls are paid
/// from the owner's own wallet, the stake's poster (`autobounty::naming_for`).
async fn named_call_due(node: &Arc<Node>, a: &Agent, id: &str) -> bool {
    if !is_network_entry(id) || store::load_route(id).is_some() {
        return false;
    }
    let (Ok(entry), Ok(keys)) = (id.parse::<alloy::primitives::FixedBytes<32>>(), node.key()) else { return false };
    let Ok(me) = chain::owner_address(keys) else { return false };
    if !crate::autobounty::wants_named_call(me, entry) {
        return false;
    }
    let Ok(epoch) = chain::current_epoch(&node.chain).await else { return false };
    chain::payer_of(keys, a.index, epoch).is_ok_and(|p| p == me)
}

/// On route coins, re-checks each entry whose coin the owner's wallet stakes before its check lapses
/// (`chain::checks_due`): one paid call through the entry, from the network as a first fetch is, with the kept route's
/// own default inputs, else those of the wallet's last passed call of it. A payer runs a kept body free (R3.12), so without this a staker's check would stand on its first
/// fetch for good; a check that lapses makes each staker show again that the route works, and a broken route's call
/// can't pass, so its stakers stop counting in its security (R8.2). Write routes, routes with a secret or a file input,
/// and routes this wallet never called with values for every input are never called here: the owner's own calls renew
/// those. Each entry is tried at most once per
/// `chain::RECHECK_LEAD` epochs, so a line not yet claimed isn't paid for twice.
pub async fn recheck_pass(node: &Arc<Node>) {
    use std::sync::Mutex;
    static TRIED: Mutex<std::collections::BTreeMap<alloy::primitives::FixedBytes<32>, u64>> = Mutex::new(std::collections::BTreeMap::new());
    if store::load_settings().paused {
        return;
    }
    let Ok(keys) = node.key() else { return };
    let Ok(me) = chain::owner_address(keys) else { return };
    let due = match chain::checks_due(&node.chain, me).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("re-checks: couldn't read this wallet's checks yet: {e}");
            return;
        }
    };
    if due.is_empty() {
        return;
    }
    let Ok(epoch) = chain::current_epoch(&node.chain).await else { return };
    // The calls are paid from the owner's wallet, so the check is its own.
    let Some(a) = crate::agents::list().into_iter().find(|a| !a.revoked && chain::payer_of(keys, a.index, epoch).is_ok_and(|p| p == me)) else { return };
    for entry in due {
        let tried = |t: &std::collections::BTreeMap<_, u64>| t.get(&entry).is_some_and(|&e| e + chain::RECHECK_LEAD > epoch);
        if tried(&TRIED.lock().unwrap_or_else(|e| e.into_inner())) {
            continue;
        }
        let hex = format!("{entry:#x}");
        let Some(route) = share::cached(&hex) else { continue };
        if route.write {
            continue;
        }
        if route.inputs.iter().any(|i| i.secret || i.file) {
            continue;
        }
        // The route's own defaults, else what this wallet's last passed call of it asked.
        let asked = chain::coin_book(me).check_inputs.get(&hex).cloned().unwrap_or_default();
        let Some(inputs) = route.inputs.iter().map(|i| i.default.clone().or_else(|| asked.get(&i.name).cloned()).map(|d| (i.name.clone(), d))).collect::<Option<HashMap<_, _>>>() else { continue };
        TRIED.lock().unwrap_or_else(|e| e.into_inner()).insert(entry, epoch);
        let r = call_entry(node, &a, &hex, inputs, "", true, Vec::new()).await;
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "Node".into(),
            site: route.site.clone(),
            what: "Re-checked a route this wallet stakes".into(),
            kind: "network".into(),
            result: if r.is_ok() { "done" } else { "failed" }.into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(match &r {
                Ok(_) => format!("A paid call to entry {hex} passed: its check counts toward the entry's security for another {} epochs", chain::CHECK_EPOCHS),
                Err((_, why)) => format!("The paid call to entry {hex} didn't pass, so this wallet's stake there stops counting toward security when its check lapses: {why}"),
            }),
        });
        node.events.emit("activity", ());
    }
}

/// The use of another contributor's entry this call pays for: its line names the node that served the body, in the
/// place the call reserved under the cap and the deposit before it fetched the body, and the body is kept only once
/// that line passed.
pub(super) struct Use {
    entry: alloy::primitives::FixedBytes<32>,
    contributor: alloy::primitives::Address,
    server: Option<alloy::primitives::Address>,
    /// The peer that served the body: its receipt goes there over the peer network when its node isn't on this machine.
    server_peer: Option<unbrowse_net::PeerId>,
    epoch: u64,
    held: Option<chain::Reserved>,
    body: Vec<u8>,
}

/// Writes the line of a use that was served, passed or failed, and sends it to the contributor's node to keep and
/// claim: a failed line pays past the payer's free-failure cap (R4.22). A receipt that doesn't arrive is said in the
/// note: this node's own claim pays it.
pub(super) async fn bill(node: &Arc<Node>, a: &Agent, u: &mut Use, passed: bool) -> Result<(chain::Receipt, Option<String>), Fail> {
    let held = u.held.take().ok_or((StatusCode::INTERNAL_SERVER_ERROR, "the use's line was written already".into()))?;
    // A passed use of an entry the owner gave its word to release a bounty on is its named call (R8.26).
    // On route coins, a passed call the owner's wallet pays on an entry of a site it posted a coin bounty for approves
    // the bounty (R6.3).
    let coin_bounty = chain::coin_naming(&node.chain, node.keys.as_ref(), a.index, u.epoch, u.entry, passed).await;
    let line = crate::autobounty::write_use_naming(node.keys.as_ref(), held, a.index, u.epoch, u.entry, u.server, passed, coin_bounty).map_err(|m| (StatusCode::PAYMENT_REQUIRED, m))?;
    let mut note = None;
    // To the node that served the body, which keeps and claims it (R3.22); the contributor's own when none is named. A
    // contributor that is an owner's wallet runs no node of its own: its nodes serve and claim for it (spec §76.2 item 1).
    let to = u.server.unwrap_or(u.contributor);
    let mut sent = network::send_receipt(&node.chain, node.keys.as_ref(), a.index, u.epoch, line.index, &format!("{to:#x}")).await;
    if sent.is_err() && to != u.contributor {
        sent = network::send_receipt(&node.chain, node.keys.as_ref(), a.index, u.epoch, line.index, &format!("{:#x}", u.contributor)).await;
    }
    // A node on another machine has no endpoint here: the line goes to the peer that served the body, over the peer
    // network, which keeps it to claim as its own (`watchtower::Watch`). A node too old to know the line for its own
    // holds it as a watchtower, which claims it before the window closes.
    if sent.is_err() {
        if let (Some(peer), Some(net)) = (u.server_peer, node.net.get()) {
            sent = network::hand_receipt(&node.chain, node.keys.as_ref(), net, peer, a.index, u.epoch, line.index).await;
        }
    }
    if let Err(e) = sent {
        note = Some(format!("The receipt didn't reach the contributor's node ({e}); this node's next claim pays it."));
    }
    Ok((line, note))
}

/// Calls another contributor's entry (R3.9–R3.12, R7.9): its body is fetched from a node that holds it, paid for with
/// a voucher within the agent key's cap, checked against the content identifier its signed listing names, kept, and
/// run here as a route of this node's, under this node's own session (`run_route`). The site never hears from the
/// node that served the body, and nothing the call sends or gets back passes through it. A try no node serves a body
/// for is a failed use of the entry: its line pays nothing and the entry is set aside (R7.11). `page` is the page the
/// agent named, whose query fills the route's inputs; `reads_only` keeps a route that writes from answering.
pub(crate) async fn call_entry(node: &Arc<Node>, a: &Agent, entry_hex: &str, given: HashMap<String, String>, page: &str, reads_only: bool, fields: Vec<String>) -> Result<Value, Fail> {
    let entry: alloy::primitives::FixedBytes<32> = entry_hex.parse().map_err(|_| (StatusCode::BAD_REQUEST, "bad entry id".into()))?;
    // The chain holds the entry once a claim has shown a listing of its body (R2.18); until then it holds nothing, and
    // the signed listing alone says whose it is (`share::listing_of`, below). A credited entry must be live.
    if let Some((_, ev)) = chain::entry_by_hash(&node.chain, entry).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))? {
        if !ev.live {
            return Err((StatusCode::NOT_FOUND, "entry has been delisted".into()));
        }
    }
    // One no claim has put on the chain is withdrawn by its contributor's signature (R2.16, `share::on_change`).
    if node.share.withdrawn(entry) {
        return Err((StatusCode::NOT_FOUND, "entry has been delisted: its contributor signed its withdrawal".into()));
    }
    // A body kept from this fetch runs from the copy for a while on this answer (`share::still_listed`).
    node.share.saw_live(entry, std::time::Instant::now());
    let epoch = chain::current_epoch(&node.chain).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    // A body kept from an earlier fetch is never paid for again (R3.12): one that writes doesn't answer a read.
    if reads_only && share::cached(entry_hex).is_some_and(|r| r.write) {
        return Err((StatusCode::CONFLICT, "the entry's route writes, and the goal only reads: nothing ran (its body is already kept here, for a goal that asks for a change)".into()));
    }
    // A route learned on another page holds that page's item, and never answers this one (`fits`): a kept copy says
    // so before anything is paid.
    if !page.is_empty() && share::cached(entry_hex).is_some_and(|r| !fits(&r, page)) {
        return Err((StatusCode::CONFLICT, "the entry's route does another page than this one: nothing ran (its body is already kept here, for the page it does)".into()));
    }
    if let Some(back) = node.share.off_until(entry, epoch) {
        return Err((StatusCode::SERVICE_UNAVAILABLE, format!("no node served this entry's body lately, so it is off the ranking until epoch {back}: use another route for the site, or learn one with unbrowse_do")));
    }
    let listed = share::listing_of(node, entry).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    let contributor = listed.contributor;
    // A body this node already found goes where a route it didn't learn itself may not is never paid for again.
    if let Some(why) = node.share.refused(&listed.proven.listing.content_id) {
        return Err((StatusCode::FORBIDDEN, format!("this entry's body is set aside, so nothing was paid and nothing reached the site: {why}")));
    }
    // The last word before paying: the fee as the chain has it now, the one the voucher would be signed for, is never
    // paid past the owner's per-fetch maximum (R3.3).
    if let Some(why) = over_max(listed.fee, store::load_settings().max_fetch()) {
        return Err((StatusCode::PAYMENT_REQUIRED, format!("this node won't fetch that route: {why}. Use another route for the site, or learn one from its page with unbrowse_do; the owner can raise the maximum (Settings, or unbrowse-node max-fetch <usdc>)")));
    }
    // The site's own policy (R4.17): a delisted site's routes aren't called, nor an entry under its floor.
    let _ = crate::sitepolicy::refresh(&node.chain, &listed.proven.listing.site).await;
    if let Some(why) = crate::sitepolicy::refuses(&listed.proven.listing.site, listed.fee) {
        return Err((StatusCode::FORBIDDEN, format!("this node won't fetch that route: {why}. Use another route for the site, or learn one from its page with unbrowse_do")));
    }

    // The fee goes on the agent's running voucher, within the key's cap and the deposit, only if the use passes. Its
    // place is taken now, before the body is fetched or the site hears anything: a call the cap or the deposit can't
    // cover is refused here, and calls running at once can't both take the last room.
    let (spent, cap) = chain::agent_spend(&node.chain, node.keys.as_ref(), a.index, epoch)
        .await
        .map_err(|_| (StatusCode::PAYMENT_REQUIRED, "this agent can't pay for routes yet: the node is still setting up its payments, or needs funds (the owner adds them in the Unbrowse app, under Money)".into()))?;
    if cap <= 0.0 {
        return Err((StatusCode::PAYMENT_REQUIRED, "this agent has no daily limit set, so it pays for nothing: the owner sets one in the Unbrowse app, under Money".into()));
    }
    // The deposit the key draws on: the owner's wallet's once it granted the key (spec §76.1), else the node's own.
    let me = chain::payer_of(node.keys.as_ref(), a.index, epoch).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let deposit = chain::spendable_usdc(&node.chain, me).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    let held = chain::reserve(a.index, epoch, listed.fee, spent, cap, deposit).map_err(|m| (StatusCode::PAYMENT_REQUIRED, m))?;

    let got = match share::fetch(node, a.index, &listed).await {
        Ok(g) => g,
        // The listed body was served and goes where a route this node didn't learn itself may not: the call is never
        // made, so it makes no line, and the body is set aside (R2.28). The place under the cap is given back.
        Err(share::NoBody { why, refused: true, .. }) => {
            store::log_activity(&store::Activity {
                at: store::now(),
                who: a.name.clone(),
                site: listed.proven.listing.site.clone(),
                what: format!("Set aside the body of entry {:.10}…", entry_hex.trim_start_matches("0x")),
                kind: "network".into(),
                result: "refused".into(),
                ms: None,
                unb: Some(0.0),
                tx: None,
                note: Some(why.clone()),
            });
            node.events.emit("activity", ());
            return Err((StatusCode::FORBIDDEN, format!("this route's body is another contributor's and goes where the node never runs one, so nothing was paid and nothing reached the site: {why}")));
        }
        Err(share::NoBody { why, dark, .. }) => {
            // An entry none of whose providers serves its body is set aside (R7.11, R7.20); the caller's own failure
            // isn't the entry's and doesn't.
            if dark {
                share::tried(node, entry, epoch, false);
            }
            let line = held.network_line(entry, None, false);
            store::log_activity(&store::Activity {
                at: store::now(),
                who: a.name.clone(),
                site: listed.proven.listing.site.clone(),
                what: format!("No node served the body of entry {:.10}…", entry_hex.trim_start_matches("0x")),
                kind: "network".into(),
                result: "failed".into(),
                ms: None,
                unb: Some(0.0),
                tx: None,
                note: Some(match line {
                    Ok(_) => why.clone(),
                    Err(e) => format!("{why}; the failed line wasn't written: {e}"),
                }),
            });
            node.events.emit("activity", ());
            return Err((StatusCode::BAD_GATEWAY, format!("no node served this route's body, so nothing reached the site ({why})")));
        }
    };
    share::tried(node, entry, epoch, true);
    let inputs = inputs_for(&got.route, page, given);
    let mut paying = Use { entry, contributor, server: got.server, server_peer: got.server_peer, epoch, held: Some(held), body: got.body };
    // A read is never answered by a route that writes (#25). The signed listing doesn't say whether a route writes, so
    // that is known only from the body: it was served, the server did its work, and the fetch is billed as a passed
    // line. The body is kept, paid for, for a goal that asks for a change; nothing ran.
    if reads_only && got.route.write {
        let (line, note) = bill(node, a, &mut paying, true).await?;
        sut_reachable!("a fetched route that writes was refused for a read goal, billed and kept unrun", &serde_json::json!({ "entry": entry_hex }));
        sut_always!(
            line.passed && line.entry == Some(paying.entry),
            "a fetched route that writes is kept for a read goal only with a passed line for its fetch",
            &serde_json::json!({ "entry": entry_hex, "passed": line.passed, "index": line.index })
        );
        share::keep(node, &got.route, &paying.body).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        store::log_activity(&store::Activity {
            at: store::now(),
            who: a.name.clone(),
            site: got.route.site.clone(),
            what: format!("Fetched another contributor's route (entry {:.10}…), which writes; the goal only reads, so nothing ran", entry_hex.trim_start_matches("0x")),
            kind: "network".into(),
            result: "kept".into(),
            ms: None,
            unb: Some(line.amount),
            tx: None,
            note: Some("The server released the body, so the fetch is paid; the body is kept for a goal that asks for a change".into()),
        });
        node.events.emit("activity", ());
        let paid = format!("the body was fetched and paid for ({} USDC) and is kept for a goal that asks for a change", listed.fee);
        return Err((StatusCode::CONFLICT, format!("the entry's route writes, and the goal only reads: nothing ran; {paid}{}", note.map(|n| format!(". {n}")).unwrap_or_default())));
    }
    // Nor does a route that does another page answer this one: the listing doesn't say which page a route does, so
    // that too is known only from the body. It was served, so the fetch is paid, and it is kept for the page it does.
    if !page.is_empty() && !fits(&got.route, page) {
        let (_, note) = bill(node, a, &mut paying, true).await?;
        share::keep(node, &got.route, &paying.body).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let paid = format!("the body was fetched and paid for ({} USDC) and is kept for the page it does", listed.fee);
        return Err((
            StatusCode::CONFLICT,
            format!("the entry's route does another page ({}), not this one: nothing ran; {paid}{}", listed_text(&got.route.root, 200), note.map(|n| format!(". {n}")).unwrap_or_default()),
        ));
    }
    // The paid network write gate: a route that writes runs paid only for a goal that asks for a change.
    sut_always_or_unreachable!(
        !(reads_only && got.route.write),
        "a network route that writes never runs for a goal that only reads",
        &serde_json::json!({ "entry": entry_hex, "write": got.route.write, "reads_only": reads_only })
    );
    sut_sometimes!(got.route.write, "a network route that writes was fetched and run for a goal that asks for a change", &serde_json::json!({ "entry": entry_hex }));
    run_route(node, a, got.route, inputs, Some(paying), fields).await
}

/// Runs a route on this node, under the owner's session and the checks every call gets: the owner's exclusions, the
/// egress rule, the vault's binding of each login to its own site, and, for a route made from another contributor's
/// body, `share::bound` and the rule someone else's route runs under (`share::egress`: HTTPS and the public internet
/// only, on every request). A route this node learned itself is free to the node's own agents, listed or not: no
/// voucher, no line, nothing held under the cap (R3.12, R3.34). Only a body fetched from another node is paid, once,
/// on the fetch: `paying` is that use, whose body was just fetched for this call. Its line, passed or failed, names the
/// node that served it, and a passed one goes to the contributor. A fetched route run again from the cache pays
/// nothing; one that fails is let go, so the next call fetches the entry afresh. A call the rule refused was never
/// made: it makes no line, and its body is set aside.
pub(super) async fn run_route(node: &Arc<Node>, a: &Agent, route: store::Route, inputs: HashMap<String, String>, paying: Option<Use>, fields: Vec<String>) -> Result<Value, Fail> {
    let id = route.id.clone();
    let (inputs, ignored) = bind_inputs(&route, inputs);
    // The values asked for, before the vault fills any: what a re-check of a fetched route calls with (`recheck_pass`).
    let asked = inputs.clone();
    // A body run from the copy this node keeps runs only while its contributor still lists it; one just fetched was
    // checked live on the way in.
    if paying.is_none() {
        share::still_listed(node, &route).await.map_err(not_run)?;
        // Delisting reaches kept copies: a kept route that writes runs only on the chain's fresh word that its entry
        // is live, and a read one within `LIVE_FOR` of it (or while the chain can't be read).
        sut_always_or_unreachable!(
            route.fetched.as_ref().and_then(|f| f.entry_id.parse().ok()).is_none_or(|e| !route.write || node.share.live_lately(e, std::time::Instant::now())),
            "a kept route that writes runs only on a fresh answer that its entry is live",
            &serde_json::json!({ "route": route.id, "write": route.write })
        );
    }
    let mut paying = paying;
    // A host the check refuses is never sent anything, so the try makes no line (R2.28).
    share::bound(&route).map_err(|e| (StatusCode::FORBIDDEN, e))?;
    let keys = node.key().map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let keep = crate::vault_keep(Ok(keys as &dyn unbrowse_core::KeyStore)).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let cards = vault::cards_in(&route, &inputs);
    if !cards.is_empty() {
        vault::check_cards(&route, &inputs).map_err(|e| (StatusCode::FORBIDDEN, e))?;
        // Every call that pays with a card waits for the owner; no approval carries over to the next call.
        approve_route_payment(node, a, &route, &inputs, &cards).await?;
    }
    // The vault's passwords for the route's site, so an answer that shows one says its name (`run::call_with`).
    crate::browse::know_vault(&unbrowse_learn::identity::site_of(&route.site), keys);
    let inputs = vault::fill_inputs(&keep, keys, &route, &inputs, !cards.is_empty())
        .map_err(|e| (StatusCode::FORBIDDEN, e))?;
    let who = a.name.clone();
    let started = run::CallEvent::start(&route, &a.name, Some(a.index));
    node.events.tell("call", &started);
    let frames = heal_frames(node, &id);
    let run = route.clone();
    let r = tokio::task::spawn_blocking(move || run::call_watched(run, &inputs, &who, Some(frames), &fields))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        .and_then(|r| r.map_err(|e| (StatusCode::BAD_REQUEST, e)));
    let r = match r {
        Ok(r) => r,
        Err(e) => {
            node.events.tell("call", &started.failed());
            return Err(e);
        }
    };
    // A request the rule refused was never sent, so the call was never made: no line, passed or failed, and the body
    // is set aside so the entry is skipped (R2.28). The place the fetch took under the cap is given back.
    if let (Some(why), Some(f)) = (&r.refused, &route.fetched) {
        node.share.set_aside(&f.content_id, why);
        if paying.is_none() {
            share::drop_cached(node, &route).await;
        }
        node.events.tell("call", &started.end(&r, None));
        return Err((StatusCode::FORBIDDEN, format!("this route is another contributor's, and the call wasn't made: {why}. It is set aside: use another route for the site, or learn one with unbrowse_do")));
    }
    let mut paid = None;
    let mut note = None;
    if let Some(u) = paying.as_mut() {
        // The caller judged the call itself, from what it received: the line passes only on that. Only then is the
        // body kept: it is one its use paid for. A body whose use failed was never kept, so the next call fetches it
        // afresh.
        let (line, said) = bill(node, a, u, r.ok).await?;
        // A failed line carries its fee but is free while the payer is within its free-failure cap, which only the
        // claim settles (R4.20): the call says it paid nothing.
        paid = Some(if line.passed { line.amount } else { 0.0 });
        note = said;
        if r.ok {
            sut_always!(
                line.passed && line.entry == Some(u.entry),
                "a fetched body is kept only with a passed line written for its use",
                &serde_json::json!({ "entry": format!("{:#x}", u.entry), "passed": line.passed, "index": line.index })
            );
            if let Err(e) = share::keep(node, &route, &u.body).await {
                note = Some(format!("The body wasn't kept ({e}); the next call fetches it again."));
            }
        }
    } else if route.fetched.is_some() && !r.ok {
        share::drop_cached(node, &route).await;
    }
    // A passed call of another contributor's route remembers what it asked, so the node can re-check the entry with it
    // when its check is due (`recheck_pass`). A route that writes, or takes a secret or a file, is never re-checked.
    if let (true, Some(f), Ok(keys)) = (r.ok, &route.fetched, node.key()) {
        let coins = node.chain.deployed().is_ok_and(|d| d.is_coins());
        if coins && !route.write && !route.inputs.iter().any(|i| i.secret || i.file) {
            if let Ok(me) = chain::owner_address(keys) {
                chain::keep_check_inputs(me, &f.entry_id, &asked);
            }
        }
    }
    if let (Some(u), Some(f)) = (&paying, &route.fetched) {
        store::log_activity(&store::Activity {
            at: store::now(),
            who: a.name.clone(),
            site: route.site.clone(),
            what: format!("Used another contributor's route (entry {:.10}…), its body served by {}", f.entry_id.trim_start_matches("0x"), u.server.map(|s| format!("{s:#x}")).unwrap_or_else(|| "a node".into())),
            kind: "network".into(),
            result: if r.ok { "passed" } else { "failed" }.into(),
            ms: Some(r.ms),
            unb: paid,
            tx: None,
            note,
        });
    }
    node.events.tell("call", &started.end(&r, paid));
    node.events.emit("activity", ());
    let mut out = json!({ "ok": r.ok, "ms": r.ms, "data": r.data, "error": r.error, "paid_usdc": paid, "paid_unb": paid, "possible_commit": r.possible_commit, "retry": r.retry, "truncated": r.truncated, "fields": r.fields });
    if !ignored.is_empty() {
        out["ignored_inputs"] = json!(ignored);
        out["inputs"] = json!(route.inputs.iter().map(|i| i.name.clone()).collect::<Vec<_>>());
    }
    if let Some(f) = &route.fetched {
        out["network"] = json!({
            "entry_id": f.entry_id,
            "content_id": f.content_id,
            "contributor": paying.as_ref().map(|u| format!("{:#x}", u.contributor)),
            "served_by": paying.as_ref().and_then(|u| u.server).map(|s| format!("{s:#x}")),
            "cached": paying.is_none(),
            "listed_as": listed_text(&f.listed_as, 300),
            "ran_on": "this node, under its own session: the node that served the body never sees the call",
        });
    }
    Ok(out)
}

/// What an agent hears when a route made from another contributor's body didn't run from the kept copy: a delisted
/// one is gone (the goal goes on to other routes and the page), one whose check couldn't be made is for later.
pub(crate) fn not_run(n: share::NotRun) -> Fail {
    let status = match n {
        share::NotRun::Delisted => StatusCode::GONE,
        share::NotRun::Unchecked(_) => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, n.why())
}

/// Where a call's heal (the site's page walked again, if the site has drifted) shows its pictures: walk `heal-…`.
pub fn heal_frames(node: &Arc<Node>, route: &str) -> unbrowse_learn::screencast::FrameSink {
    let events = node.events.clone();
    let walk = format!("heal-{}-{}", route.chars().take(8).collect::<String>(), store::now());
    node.walks.1.follow(&walk, move |note| events.emit("frame", note))
}

/// A route call that pays with a card waits for the owner every time: the window shows the card, the site, what the
/// route does and the other values the call sends. No approval carries over to the next call.
async fn approve_route_payment(node: &Arc<Node>, a: &Agent, route: &store::Route, inputs: &HashMap<String, String>, cards: &[vault::CardRef]) -> Result<(), Fail> {
    let shown = cards.iter().map(|c| c.shown()).collect::<Result<Vec<_>, _>>().map_err(|e| (StatusCode::NOT_FOUND, e))?;
    let mut sent: Vec<String> = route
        .inputs
        .iter()
        .filter(|i| !i.secret)
        .filter_map(|i| inputs.get(&i.name).or(i.default.as_ref()).map(|v| format!("{}: {}", i.name, listed_text(v, 80))))
        .collect();
    sent.sort();
    let pay = crate::hands::Pay { card: shown.join(", "), merchant: route.site.clone(), route: Some(listed_text(&route.what, 160)), inputs: sent };
    super::browse::ask_to_pay(node, a, &route.site, None, pay).await
}
