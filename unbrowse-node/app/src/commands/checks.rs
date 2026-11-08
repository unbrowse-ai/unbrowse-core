//! Checks (R6.27): a paid fetch of another identity's entry on a route this node stakes on, claimed at once.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;

use crate::node::{Node, St};
use crate::{agents, api, autostake, chain, listing, share, store};

/// What a check did: the paid fetch's line, and the claim that put it on chain (R6.27, R6.29).
#[derive(Serialize)]
pub(crate) struct Checked {
    pub(crate) route: String,
    pub(crate) entry: String,
    pub(crate) claim: Option<String>,
    pub(crate) stake: chain::RouteStake,
}

/// Checks route `id` now (R6.27): a paid fetch of another identity's entry on it, at least at the price its signed
/// listing lists, made by this node's first agent key and submitted by this node itself at once through the checks'
/// `check`, carrying that listing and its terms, so no payee can hold the check back (R6.29).
pub(crate) async fn check_route(node: St<'_>, id: String, inputs: HashMap<String, String>) -> Result<Checked, String> {
    run_check_with(node, &id, inputs).await
}

async fn run_check(node: &Arc<Node>, id: &str) -> Result<Checked, String> {
    run_check_with(node, id, HashMap::new()).await
}

async fn run_check_with(node: &Arc<Node>, id: &str, inputs: HashMap<String, String>) -> Result<Checked, String> {
    let key = chain::route_key(id)?;
    run_check_through_with(node, id, check_through(node, &autostake::load()?, key), inputs).await
}

/// The entry route `key` is checked through: the one the agent picked, else a body listed for the route whose signed
/// listing this node read, this run or kept from before (every entry is a body's, `Listings.entryIdOf`), else the
/// route key itself, which names an entry only when nothing else is known and is refused as none.
fn check_through(node: &Node, book: &autostake::Book, key: alloy::primitives::FixedBytes<32>) -> alloy::primitives::FixedBytes<32> {
    book.picks
        .get(&format!("{key:#x}"))
        .and_then(|p| p.entry.parse().ok())
        .or_else(|| node.share.entry_on(key))
        .or_else(|| node.chain.deployed().ok().and_then(|d| listing::known_entry_on(&d, key)))
        .unwrap_or(key)
}

/// A check of route `id` through entry `through` (R6.27).
pub(crate) async fn run_check_through(node: &Arc<Node>, id: &str, through: alloy::primitives::FixedBytes<32>) -> Result<Checked, String> {
    run_check_through_with(node, id, through, HashMap::new()).await
}

async fn run_check_through_with(node: &Arc<Node>, id: &str, through: alloy::primitives::FixedBytes<32>, inputs: HashMap<String, String>) -> Result<Checked, String> {
    let entry = format!("{through:#x}");
    let me = chain::owner_address(node.key()?)?;
    // An entry no claim has credited yet (every new listing, R2.18) is credited from its signed, rooted listing first:
    // anyone may (`Listings.show`), and the check needs an entry on the chain to pay and to record.
    let (contributor, ev) = match chain::entry_by_hash(&node.chain, through).await? {
        Some(found) => found,
        None => {
            let listed = share::listing_of(node, through)
                .await
                .map_err(|e| format!("no live entry on that route to check through: search the route's site first, so this node reads its listing ({e})"))?;
            // Refused before the show's gas is spent, as it is again below for a credited entry.
            if listed.contributor == me || listed.contributor == listing::lister_wallet(&node.chain, node.key()?).await? {
                return Err("the route's entry is this node's own: a check pays another identity's entry (§73.5 item 2)".into());
            }
            chain::show_listing(&node.chain, node.key()?, &listed.proven).await?;
            chain::entry_by_hash(&node.chain, through).await?.ok_or("the entry's listing was shown, and the chain still holds no entry for it")?
        }
    };
    if contributor == me || contributor == listing::lister_wallet(&node.chain, node.key()?).await? {
        return Err("the route's entry is this node's own: a check pays another identity's entry (§73.5 item 2)".into());
    }
    if !ev.live {
        return Err("the route's entry is delisted".into());
    }
    // The key that lasts longest (zero never expires): one that has expired pays nobody, and a provider refuses it.
    let a = agents::list()
        .into_iter()
        .filter(|a| !a.revoked)
        .max_by_key(|a| if a.expires == 0 { u64::MAX } else { a.expires })
        .ok_or("no agent key to pay with: make one first")?;
    // The entry's signed listing: the check carries it, and the fetch pays at least the price it lists.
    let listed = share::listing_of(node, through).await?;
    let ran = api::call_entry(node, &a, &entry, inputs, "", true, Vec::new()).await.map_err(|(_, m)| m)?;
    // A use that failed is a failed line, never a check: say so rather than answer a check with nothing claimed.
    if ran["ok"] == serde_json::Value::Bool(false) {
        return Err(format!("the check's call failed, so it checked nothing: {}", ran["error"].as_str().unwrap_or("the route failed")));
    }
    let epoch = chain::current_epoch(&node.chain).await?;
    let claim = chain::check_lines(&node.chain, node.key()?, a.index, epoch, through, &listed.proven.listing).await?;
    let stake = chain::route_stake(&node.chain, node.key()?, id).await?;
    Ok(Checked { route: id.to_string(), entry, claim, stake })
}

/// The verifier (R6.27): a route this node stakes on is checked while its stake there isn't counting
/// (`chain::check_due`). One check is all it needs, so this spends nothing on a route already counted (spec §91). Runs
/// with each claim pass.
pub(crate) async fn verify_pass(node: &Arc<Node>) {
    let Ok(epoch) = chain::current_epoch(&node.chain).await else { return };
    for id in store::load_stakes() {
        let Ok(st) = chain::route_stake(&node.chain, match node.key() { Ok(k) => k, Err(_) => return }, &id).await else { continue };
        if !chain::check_due(&st) {
            continue;
        }
        // The route's entry, by its key: the owner may have named the route by its id or by the key itself.
        let Ok(key) = chain::route_key(&id) else { continue };
        let Ok(mut book) = autostake::load() else { return };
        // Checked through the entry the agent picked, if it picked the route, else one of the route's this node read.
        let through = check_through(node, &book, key);
        // A check pays the fee, never under the listed price (R6.29).
        let price = match share::listing_of(node, through).await {
            Ok(v) => v.fee,
            _ => continue,
        };
        // A route the agent picked spends the check budget (§74.1 item 5).
        let rk = format!("{key:#x}");
        if book.picks.contains_key(&rk) {
            if !book.check_fits(epoch, price, store::load_settings().check_budget()) {
                continue;
            }
            *book.check_spent.entry(epoch).or_default() += price;
            let _ = store::write_json(&store::home().join("auto-stake.json"), &unbrowse_files::AUTO_STAKE, &book);
        }
        match run_check(node, &id).await {
            Ok(c) => store::log_activity(&store::Activity {
                at: store::now(),
                who: "verifier".into(),
                site: String::new(),
                what: format!("Checked route {id}"),
                kind: "stake".into(),
                result: "done".into(),
                ms: None,
                unb: None,
                tx: c.claim,
                note: Some("its stake counts from the next epoch's close, until it is taken off".into()),
            }),
            Err(e) => store::log_activity(&store::Activity {
                at: store::now(),
                who: "verifier".into(),
                site: String::new(),
                what: format!("Couldn't check route {id}"),
                kind: "stake".into(),
                result: "failed".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some(e),
            }),
        }
    }
}
