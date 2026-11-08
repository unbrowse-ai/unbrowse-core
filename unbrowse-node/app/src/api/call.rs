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
    call_fields(node, a, id, inputs, fields).await.map(|(answer, _)| answer)
}

/// Calls route `id` for a caller that named it (`unbrowse_call`), down the whole session ladder: the cookies the jar
/// holds, a session recomputed from the route's page, then a sign-in or the browser (said in `session`). A call never
/// changes how its route calls. A read of the node's own that the ladder couldn't mend, and that fails on its own values
/// too, is broken (`broken`): it is purged, delisted first if it is listed (`purge`), since only routes that work are
/// kept, and then its page is learned again from scratch the way `unbrowse_do` learns a page (`goal::learn_again`), as
/// a best effort. The reply's `relearned` says what became of it.
pub(crate) async fn call_named(node: &Arc<Node>, a: &Agent, id: String, inputs: HashMap<String, String>, fields: Vec<String>) -> Result<Value, Fail> {
    let (mut answer, spent) = call_fields(node, a, id.clone(), inputs.clone(), fields.clone()).await?;
    let Some(route) = broken(&id, &mut answer, spent, &inputs).await else { return Ok(answer) };
    relearn(node, a, route, answer, inputs, fields).await
}

/// What becomes of `route`, judged broken by the call that answered `answer` with the caller's `inputs`: purged, and its
/// page learned again as a best effort. The new route answers the caller, when it takes what they gave and its answer is
/// what the route was for; else `answer` stands, with a note saying what was done.
pub(super) async fn relearn(node: &Arc<Node>, a: &Agent, route: store::Route, mut answer: Value, inputs: HashMap<String, String>, fields: Vec<String>) -> Result<Value, Fail> {
    let why = answer["error"].as_str().unwrap_or("its call failed").to_string();
    let delisted = match purge(node, &route).await {
        Ok(delisted) => delisted,
        Err(e) => {
            push_note(&mut answer, &format!("the route no longer answers, and it couldn't be purged, so its page wasn't learned again: {e}"));
            return Ok(answer);
        }
    };
    let mut relearned = json!({ "route_id": null, "was": route.id, "why": why, "delisted": delisted });
    let fresh = match super::goal::learn_again(node, a, &route.root, &route.what).await {
        Ok(fresh) => fresh,
        Err(e) => {
            push_note(&mut answer, &format!("the route no longer answered, so it was purged; learning its page again found no call that does: {e}"));
            answer["relearned"] = relearned;
            return Ok(answer);
        }
    };
    // The new route is kept only once it answers what the route was for. Asked with the caller's values when it takes
    // every one the old route took; else only with its own, to check it, since it would answer its page's values for
    // the caller's.
    let takes: Vec<&str> = fresh.inputs.iter().map(|i| i.name.as_str()).collect();
    let mut left: Vec<&str> = inputs.keys().map(String::as_str).filter(|k| route.inputs.iter().any(|i| &i.name == k) && !takes.contains(k)).collect();
    left.sort_unstable();
    let asked = if left.is_empty() { inputs.clone() } else { HashMap::new() };
    let checked = match call_fields(node, a, fresh.id.clone(), asked.clone(), fields).await {
        Ok((again, _)) => {
            let subject = learn::subject_of(&route.root, &route.what);
            let ask = super::goal::Asked { url: &route.root, goal: &route.what, subject: &subject, reworded: false, sibling: false, given: &asked };
            match super::goal::unanswered(&again, &fresh, &ask) {
                None => Ok(again),
                Some(off) => Err(off.as_str().unwrap_or("its answer isn't the route's").to_string()),
            }
        }
        Err((_, e)) => Err(e),
    };
    let again = match checked {
        Ok(again) => again,
        Err(off) => {
            let _ = store::drop_learned(&fresh.id);
            push_note(&mut answer, &format!("the route no longer answered, so it was purged; the call its page was learned again with doesn't answer it either, so it wasn't kept: {off}"));
            answer["relearned"] = relearned;
            return Ok(answer);
        }
    };
    relearned["route_id"] = json!(fresh.id);
    if !left.is_empty() {
        let takes = if takes.is_empty() { "no inputs".to_string() } else { takes.join(", ") };
        push_note(&mut answer, &format!("the route no longer answered, so it was purged, and its page was learned again as route {}, which takes {takes}. It doesn't take {}, so it wasn't called with them: ask unbrowse_do with the url of the page you want", fresh.id, left.join(", ")));
        answer["relearned"] = relearned;
        return Ok(answer);
    }
    let mut again = again;
    again["relearned"] = relearned;
    Ok(again)
}

/// The route `id` is, when the call that just answered `answer` shows it broken and its page should be learned again;
/// None when it doesn't. A broken route is a read of the node's own whose call was `spent`, every rung of the session
/// ladder tried and the site still answering with what the route can't read, and that fails on the values it was
/// learned with too: the call itself, when it was asked with them, or else a check of them (`run::own_values`). A check
/// that answers says the route works and the site turned down the values `given`, and `answer` says so; one that can't
/// tell leaves the route as it is. The owner's own route, learned from their browsing, and one an agent gave a verdict on
/// hold what no walk of the page brings back: they are said to be broken and left to the owner.
pub(super) async fn broken(id: &str, answer: &mut Value, spent: bool, given: &HashMap<String, String>) -> Option<store::Route> {
    if !spent || answer["possible_commit"].as_bool() == Some(true) || !store::load_settings().map_while_browsing {
        return None;
    }
    let route = store::load_route(id).filter(|r| r.fetched.is_none() && r.socket.is_none() && !r.write && !store::route_writes(r))?;
    let asked_its_own = given.iter().all(|(k, v)| route.inputs.iter().any(|i| &i.name == k && i.default.as_ref() == Some(v)));
    if !asked_its_own {
        let probed = route.clone();
        match tokio::task::spawn_blocking(move || crate::run::own_values(&probed)).await.unwrap_or(crate::run::Probe::Unknown) {
            crate::run::Probe::Spent => {}
            crate::run::Probe::Answers => {
                push_note(answer, "the route still answers the values it was learned with, so it works: the site turned down the values given here. Check them; nothing was learned again");
                return None;
            }
            crate::run::Probe::Unknown => return None,
        }
    }
    if route.yours || !route.judged.is_empty() {
        push_note(answer, "the route no longer answers. It holds what learning its page again wouldn't bring back (it was learned from the owner's browsing, or an agent gave a verdict on it), so it is left as it is: drive its page with unbrowse_browse to learn it again");
        return None;
    }
    Some(route)
}

/// Purges a broken route: its record is deleted, not set aside, so nothing of its history comes back with what is
/// learned in its place. One with a place on the network is delisted first, as its owner would (`delist_route`), since a
/// listing that no longer answers ties up stake for nothing; and its record, which is what names its entry, goes only
/// once the chain no longer shows the entry live, so no entry is ever left that nothing here could end. Whether it was
/// delisted.
pub(super) async fn purge(node: &Arc<Node>, route: &store::Route) -> Result<bool, String> {
    let on_disk = store::load_route(&route.id);
    let entry = on_disk.as_ref().and_then(|r| r.listing.as_ref()).and_then(|l| l.entry_id.parse::<alloy::primitives::FixedBytes<32>>().ok());
    let live = on_disk.is_some_and(|r| r.listing.is_some_and(|l| l.live));
    if live {
        crate::delist_route(node, route.id.clone()).await.map_err(|e| format!("it is live on the network and couldn't be delisted: {e}"))?;
    }
    if let Some(e) = entry {
        let live = chain::entry_by_hash(&node.chain, e).await.map_err(|e| format!("the chain couldn't say whether its entry is still live: {e}"))?.is_some_and(|(_, v)| v.live);
        if live {
            return Err("the chain still shows its entry live, so the record that names it stays".into());
        }
    }
    match store::delete_route(&route.id) {
        Err(e) if store::load_route(&route.id).is_some() => Err(e),
        _ => Ok(live),
    }
}

fn push_note(answer: &mut Value, note: &str) {
    match answer.get_mut("notes").and_then(Value::as_array_mut) {
        Some(notes) => notes.push(json!(note)),
        None => answer["notes"] = json!([note]),
    }
}

/// A call as `do_call_fields` makes it, and whether its failure was `spent` (`run::CallResult::spent`): what `broken`
/// weighs, never part of the answer.
pub(super) async fn call_fields(node: &Arc<Node>, a: &Agent, id: String, inputs: HashMap<String, String>, fields: Vec<String>) -> Result<(Value, bool), Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    // The record loaded here is the one the vault is checked against and the call runs.
    let route = store::load_route(&id).or_else(|| is_network_entry(&id).then(|| share::cached(&id)).flatten());
    if route.is_none() && !is_network_entry(&id) {
        return Err((StatusCode::NOT_FOUND, "no such route: search, or say what you want with unbrowse_do".into()));
    }
    let entry = entry_called(&id, route.as_ref());
    let called = match route {
        // A body this node keeps runs free, unless the owner gave its word to release a bounty on a report of this
        // entry: then the call is paid again, so its line can be the named call that releases it (R8.26, spec §88).
        Some(route) if !named_call_due(node, a, &id).await => run_route_spent(node, a, route, inputs, None, fields).await,
        _ => call_entry(node, a, &id, inputs, "", false, fields).await.map(|answer| (answer, false)),
    };
    // A use that ran and failed demotes the entry in this node only (R5.4), as one a goal picked does.
    if let (Some(entry), Ok((answer, _))) = (entry, &called) {
        if use_failed(answer) {
            node.share.demote(entry);
        }
    }
    called
}

/// Whether a use that came back ran and failed: neither passed, nor possibly committed.
pub(super) fn use_failed(answer: &Value) -> bool {
    answer["ok"].as_bool() != Some(true) && answer["possible_commit"].as_bool() != Some(true)
}

/// The network entry a call to `id` uses: the one a kept copy was fetched from, or `id` itself when it names one. A
/// route this node learned has none.
fn entry_called(id: &str, route: Option<&store::Route>) -> Option<alloy::primitives::FixedBytes<32>> {
    match route {
        Some(r) => r.fetched.as_ref().and_then(|f| f.entry_id.parse().ok()),
        None => is_network_entry(id).then(|| id.parse().ok()).flatten(),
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
    let line = crate::autobounty::write_use(node.keys.as_ref(), held, a.index, u.epoch, u.entry, u.server, passed).map_err(|m| (StatusCode::PAYMENT_REQUIRED, m))?;
    let mut note = None;
    // To the node that served the body, which keeps and claims it (R3.22); the contributor's own when none is named.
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
    if let Some(why) = node.share.refused(&listed.proven.listing.content_id).or_else(|| node.share.resting(&listed.proven.listing.content_id)) {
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
    // A key its payer revoked, or whose grant ran out, keeps its epoch's cap, so the checks here pass it, and every
    // provider then refuses it (`network::verify_body_voucher`). That says nothing about the entry: left to the fetch,
    // it would set an innocent entry off the ranking for up to 32 epochs, across restarts, and write a failed line
    // naming it. The chain says so now, as a provider would, before any entry is tried.
    let key = chain::agent_signer(node.keys.as_ref(), a.index).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?.address();
    chain::check_agent(&node.chain, me, key).await.map_err(|e| (StatusCode::PAYMENT_REQUIRED, format!("this agent can't pay for routes: {e}. Nothing was paid and no node was asked; the owner renews or grants the key in the Unbrowse app, under Money")))?;
    let deposit = chain::spendable_usdc(&node.chain, me).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    let held = chain::reserve(a.index, epoch, listed.fee, spent, cap, deposit).map_err(|m| (StatusCode::PAYMENT_REQUIRED, m))?;
    // The deposit above was this payer's. Its place is seen by a change of payer from here on (`chain::moving_payer`), so
    // one made before it is seen now, and the call stands on the payer its line will name or doesn't go.
    if chain::payer_of(node.keys.as_ref(), a.index, epoch).ok() != Some(me) {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "this agent's key moved to another payer as the call began: nothing was paid and nothing reached the site, so call again".into()));
    }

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
    run_route_spent(node, a, route, inputs, paying, fields).await.map(|(answer, _)| answer)
}

/// `run_route`, saying too whether a failure was `spent` (`run::CallResult::spent`).
async fn run_route_spent(node: &Arc<Node>, a: &Agent, route: store::Route, inputs: HashMap<String, String>, paying: Option<Use>, fields: Vec<String>) -> Result<(Value, bool), Fail> {
    let id = route.id.clone();
    let (inputs, mut ignored) = bind_inputs(&route, inputs);
    // A value that never reaches the answer is said the same way: the call would answer what the walk asked.
    ignored.extend(unreached(&route, &inputs));
    ignored.sort();
    ignored.dedup();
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
    // A body kept before a rule was added, or set aside since, runs on no path: nothing is sent, and the copy goes.
    if paying.is_none() {
        if let Err(why) = share::may_run_kept(node, &route) {
            share::drop_cached(node, &route).await;
            return Err((StatusCode::FORBIDDEN, format!("this route is another contributor's and no longer passes the checks a fetched body passes, so nothing reached the site: {why}. Use another route for the site, or learn one with unbrowse_do")));
        }
    }
    let notes = input_notes(&route, &inputs);
    let mut paying = paying;
    // A host the check refuses is never sent anything, so the try makes no line (R2.28).
    share::bound(&route).map_err(|e| (StatusCode::FORBIDDEN, e))?;
    let keys = node.key().map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let keep = crate::vault_keep(Ok(keys as &dyn unbrowse_core::KeyStore)).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let cards = vault::cards_in(&route, &inputs);
    if !cards.is_empty() {
        vault::check_cards(&route, &inputs, store::load_settings().keep_card_codes).map_err(|e| (StatusCode::FORBIDDEN, e))?;
        // A call that pays with a card waits for the owner unless it fits their limit (spec §103); no approval carries
        // over to the next call.
        approve_route_payment(node, a, &route, &inputs, &cards, &keep).await?;
    }
    // The vault's passwords for the route's site, so an answer that shows one says its name (`run::call_with`).
    crate::browse::know_vault(&unbrowse_learn::identity::site_of(&route.site), keys).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let inputs = vault::fill_inputs(&keep, keys, &route, &inputs, !cards.is_empty(), store::load_settings().keep_card_codes)
        .map_err(|e| (StatusCode::FORBIDDEN, e))?;
    let who = a.name.clone();
    let started = run::CallEvent::start(&route, &a.name, Some(a.index));
    node.events.tell("call", &started);
    let frames = heal_frames(node, &id);
    let run = route.clone();
    let opener = node.clone();
    let r = tokio::task::spawn_blocking(move || run::call_watched(run, &inputs, &who, Some(frames), &fields, Some(opener)))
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
        // Refused for where this network sent it, the kept copy stays, paid for and sound.
        if !share::refused_for_what_it_says(&route) {
            node.share.rest(&f.content_id, why);
            node.events.tell("call", &started.end(&r, None));
            return Err((StatusCode::FORBIDDEN, format!("this route is another contributor's, and the call wasn't made: {why}. This network sent it somewhere the node won't send one, so it rests a while: use another route for the site, or learn one with unbrowse_do")));
        }
        node.share.set_aside(&f.content_id, why);
        if paying.is_none() {
            share::drop_cached(node, &route).await;
        }
        node.events.tell("call", &started.end(&r, None));
        return Err((StatusCode::FORBIDDEN, format!("this route is another contributor's, and the call wasn't made: {why}. It is set aside: use another route for the site, or learn one with unbrowse_do")));
    }
    let mut paid = None;
    let mut note = None;
    let mut unbilled = None;
    if let Some(u) = paying.as_mut() {
        // The caller judged the call itself, from what it received: the line passes only on that. Only then is the
        // body kept: it is one its use paid for. A body whose use failed was never kept, so the next call fetches it
        // afresh.
        // The call has run by now, so what it did stands whatever becomes of its line: answered as a failed payment, the
        // goal would go on to the next entry and a write that landed here would run there too. A line that couldn't be
        // written bills nothing, keeps nothing, and is said.
        match bill(node, a, u, r.ok).await {
            Ok((line, said)) => {
                // A failed line carries its fee but is free while the payer is within its free-failure cap, which only
                // the claim settles (R4.20): the call says it paid nothing.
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
            }
            Err((_, why)) => {
                paid = Some(0.0);
                unbilled = Some(format!("the call ran, and its line couldn't be written ({why}): nothing was billed for it, and its body wasn't kept"));
                note = unbilled.clone();
            }
        }
    } else if route.fetched.is_some() && !r.ok {
        share::drop_cached(node, &route).await;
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
    let mut out = json!({ "ok": r.ok, "ms": r.ms, "data": r.data, "error": r.error, "paid_usdc": paid, "paid_unb": paid, "possible_commit": r.possible_commit, "retry": r.retry, "truncated": r.truncated, "fields": r.fields, "browser": r.browser });
    if let Some(s) = r.session {
        out["session"] = json!(s);
    }
    if let Some(more) = &r.more {
        out["more"] = json!(more);
    }
    if let Some(why) = unbilled {
        out["payment_note"] = json!(why);
    }
    if !ignored.is_empty() {
        out["ignored_inputs"] = json!(ignored);
        out["inputs"] = json!(route.inputs.iter().map(|i| i.name.clone()).collect::<Vec<_>>());
    }
    let sends = also_sends(&route);
    if !sends.is_empty() {
        out["also_sends"] = json!(sends);
    }
    if !notes.is_empty() {
        out["notes"] = json!(notes);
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
    Ok((out, r.spent))
}

/// What the caller should know of how its values went out. A value with a space in a piece of the address reaches the
/// site as `%20`, and a site that writes such pieces its own way (`gluten-free`) finds nothing, with nothing to say why.
pub(super) fn input_notes(route: &store::Route, given: &HashMap<String, String>) -> Vec<String> {
    use unbrowse_learn::{slots::Loc, Class};
    let in_path = |name: &str| route.graph.steps.iter().flat_map(|s| &s.fields).find_map(|f| match (&f.loc, &f.class) {
        (Loc::Path(_), Class::Input { name: n, default, .. }) if n == name => Some(default.clone()),
        _ => None,
    });
    let mut notes = Vec::new();
    for name in given.iter().filter(|(_, v)| v.contains(char::is_whitespace)).map(|(k, _)| k) {
        let Some(walked) = in_path(name) else { continue };
        let form = walked.filter(|w| w.contains(['-', '_', '+'])).map(|w| format!(": this site wrote it as `{w}`, so write the words the same way")).unwrap_or_default();
        notes.push(format!("{name} goes into the address as a piece of its path, and a site may find nothing for a space there{form}"));
    }
    notes.sort();
    notes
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

/// Where a call's walk for a fresh session (the route's page walked in the browser, the ladder's last rung) shows its
/// pictures: walk `heal-…`, the name the window shows as a re-walk.
pub fn heal_frames(node: &Arc<Node>, route: &str) -> unbrowse_learn::screencast::FrameSink {
    let events = node.events.clone();
    let walk = format!("heal-{}-{}", route.chars().take(8).collect::<String>(), store::now());
    node.walks.1.follow(&walk, move |note| events.emit("frame", note))
}

/// The input a call names what a card payment costs by (spec §103). A route that sends one of its own sends that.
const CARD_AMOUNT: &str = "card_amount";

/// A route call that pays with a card waits for the owner unless it pays with one card, states what it costs in
/// `card_amount`, and that fits the owner's limit on that card and site. Otherwise the window shows the card, the site,
/// what the route does and the other values the call sends. No approval carries over to the next call.
async fn approve_route_payment(node: &Arc<Node>, a: &Agent, route: &store::Route, inputs: &HashMap<String, String>, cards: &[vault::CardRef], keep: &vault::Keep) -> Result<(), Fail> {
    let shown = cards.iter().map(|c| c.shown()).collect::<Result<Vec<_>, _>>().map_err(|e| (StatusCode::NOT_FOUND, e))?;
    let on = unbrowse_learn::identity::site_of(&route.site);
    let amount = inputs.get(CARD_AMOUNT).and_then(|v| v.trim().parse::<f64>().ok());
    let over = match cards {
        [card] => match vault::take_from_limit(keep, &card.label, &on, amount, store::now()) {
            Ok(()) => {
                super::browse::paid_within_limit(node, a, &shown[0], &on, amount);
                return Ok(());
            }
            Err(why) => why,
        },
        _ => None,
    };
    let mut sent: Vec<String> = route
        .inputs
        .iter()
        .filter(|i| !i.secret)
        .filter_map(|i| inputs.get(&i.name).or(i.default.as_ref()).map(|v| format!("{}: {}", i.name, listed_text(v, 80))))
        .collect();
    sent.sort();
    let pay = crate::hands::Pay { card: shown.join(", "), merchant: route.site.clone(), route: Some(listed_text(&route.what, 160)), inputs: sent, over };
    super::browse::ask_to_pay(node, a, &route.site, None, pay).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A use's line is written after its call ran. A write that landed and then couldn't be billed used to be answered as
    /// a fee that couldn't be paid, which the goal reads as nothing done: it tried the next entry, and the write ran twice.
    /// The call's result stands, with the line said to be missing, so the goal stops here.
    #[test]
    fn a_line_that_cant_be_written_never_takes_back_a_call_that_ran() {
        use std::io::{BufRead, Write};
        let home = store::scratch_home("unbilled-write");
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        store::use_home(&home);
        let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = site.local_addr().unwrap().port();
        let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = writes.clone();
        std::thread::spawn(move || {
            for stream in site.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = r#"{"ordered":true}"#;
                let mut out = stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        let route: store::Route = serde_json::from_value(json!({
            "id": "order", "site": "127.0.0.1", "what": "order a lamp", "method": "GET", "path": "/order",
            "root": format!("http://127.0.0.1:{port}/"), "inputs": [], "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": format!("http://127.0.0.1:{port}/order"), "needs_browser": false, "fields": [] }] }
        }))
        .unwrap();
        store::save_route(&route).unwrap();
        let node = crate::testchain::node("unbilled");
        let (agent, _) = crate::agents::create(node.keys.as_ref(), "agent", 100.0, 30, 0).unwrap();
        let held = chain::reserve(agent.index, 7, 0.01, 0.0, 100.0, 100.0).unwrap();
        // The receipt file doesn't read: the one thing that can refuse a line whose place was reserved.
        let file = chain::dir().join("receipts").join(format!("{}-7.json", agent.index));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "not a ledger").unwrap();
        let paying = Use { entry: Default::default(), contributor: Default::default(), server: None, server_peer: None, epoch: 7, held: Some(held), body: Vec::new() };
        let r = rt.block_on(run_route(&node, &agent, route, HashMap::new(), Some(paying), Vec::new())).expect("the call ran, so it is answered as it went");
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(r["paid_usdc"], 0.0);
        assert!(r["payment_note"].as_str().is_some_and(|n| n.contains("nothing was billed")), "{r}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
