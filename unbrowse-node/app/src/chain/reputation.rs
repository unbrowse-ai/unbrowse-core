//! What the chain shows about entries and their uses (spec §5), read once and kept, for `rank::reputation`.

use super::*;

// ---- reputation: what the chain shows about entries and their uses (spec §5) ----

/// The chain's record for `rank::reputation`, kept between reads: each read takes only the blocks finalized since the
/// last one, so a pick never rereads the whole chain.
#[derive(Default)]
pub(super) struct UseRecord {
    /// The Settlement it was read from: another deployment starts over.
    settlement: Address,
    /// The last block read.
    to: u64,
    epoch_length: u64,
    platform: Address,
    /// Each entry's latest listing: contributor, domain, description, (block, log index).
    listed: std::collections::HashMap<FixedBytes<32>, (Address, String, String, (u64, u64))>,
    /// Each entry's delistings, and each wallet's leavings, by block.
    delisted: std::collections::HashMap<FixedBytes<32>, Vec<u64>>,
    left: std::collections::HashMap<Address, Vec<u64>>,
    fees: std::collections::HashMap<Address, U256>,
    uses: Vec<crate::rank::reputation::Use>,
    /// Failed lines claimed past their payer's free-failure cap: paid as passed ones, but no pass of the entry.
    failures: Vec<crate::rank::reputation::Failure>,
    keys: std::collections::BTreeSet<(Address, Address)>,
    sent: std::collections::BTreeSet<(Address, Address)>,
    /// Each wallet whose USDC sends have been read, and up to which block.
    sends_read: std::collections::HashMap<Address, u64>,
    stamps: std::collections::HashMap<u64, u64>,
}

/// One claimed line into the record: a use that passed, or, for a failed line claimed past its payer's free-failure
/// cap (paid like a passed one, R4.22, and marked failed by its event), a failure of the entry, never a pass (R5.2).
fn record_claim(r: &mut UseRecord, ev: &LeanSettlement::Claimed, amount: f64, epoch: u64) {
    if ev.passed {
        r.uses.push(crate::rank::reputation::Use { entry: ev.entryId, payer: ev.payer, agent: ev.agent, amount, epoch });
    } else {
        r.failures.push(crate::rank::reputation::Failure { entry: ev.entryId, payer: ev.payer, epoch });
    }
}

pub(super) static RECORD: tokio::sync::Mutex<Option<UseRecord>> = tokio::sync::Mutex::const_new(None);

/// The block every node reading this chain agrees on: its finalized block, or its head on a chain whose RPC names
/// none (a block there is final as it is made).
pub(super) async fn agreed_block(p: &impl Provider) -> Result<u64, String> {
    match p.get_block_by_number(alloy::eips::BlockNumberOrTag::Finalized).await {
        Ok(Some(b)) => Ok(b.header.number),
        _ => p.get_block_number().await.map_err(|e| e.to_string()),
    }
}

/// The epoch block `n` was made in, as Settlement counts epochs: its timestamp over the epoch's length.
pub(super) async fn epoch_of_block(p: &impl Provider, r: &mut UseRecord, n: u64, stamp: Option<u64>) -> Result<u64, String> {
    let t = match stamp.or_else(|| r.stamps.get(&n).copied()) {
        Some(t) => t,
        None => p.get_block_by_number(n.into()).await.map_err(|e| e.to_string())?.ok_or_else(|| format!("block {n} isn't on the chain"))?.header.timestamp,
    };
    r.stamps.insert(n, t);
    Ok(t / r.epoch_length.max(1))
}

/// What the chain shows for reputation, up to the block every node agrees on: entries as listed, delisted and left;
/// each claimed line, every one paid from its payer's deposit; each agent key a wallet authorised; and
/// USDC sent between wallets Settlement knows (payers and contributors), the edges an audit can link payers by (R6.13).
/// Failure reports and canary sets have no place on the chain yet, so none are read.
pub async fn reputation_history(d: &Deployment) -> Result<crate::rank::reputation::History, String> {
    use alloy::sol_types::SolEvent;
    use crate::rank::reputation::{History, Link, Listed, Use};
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    // The record is taken out while it is read into and put back only once the read is whole: a read that fails
    // halfway leaves none, and the next one starts over rather than count a line twice.
    let mut held = RECORD.lock().await;
    let mut kept = match held.take() {
        Some(r) if r.settlement == d.settlement => r,
        _ => {
            let epoch_length = s.epochLength().call().await.map_err(|e| e.to_string())?;
            let platform = s.platform().call().await.map_err(|e| e.to_string())?;
            UseRecord { settlement: d.settlement, to: d.block.saturating_sub(1), epoch_length, platform, ..UseRecord::default() }
        }
    };
    let r = &mut kept;
    let to = agreed_block(&p).await?;
    if to > r.to {
        let from = r.to + 1;
        // An entry is listed on the chain when a claim first shows its signed listing (`Listings.Credited`); its site
        // and description come from the listing this node holds for it, when it holds one.
        for (id, contributor, at) in credited(&p, d, from, Some(to)).await? {
            let (site, what) = crate::listing::held_listing_at(d, id).map(|l| (l.listing.site, l.listing.terms.description)).unwrap_or_default();
            r.listed.insert(id, (contributor, site, what, at));
        }
        let wanted = vec![
            LeanSettlement::EntryDelisted::SIGNATURE_HASH,
            LeanSettlement::Left::SIGNATURE_HASH,
            LeanSettlement::FeeSet::SIGNATURE_HASH,
            LeanSettlement::Claimed::SIGNATURE_HASH,
            LeanSettlement::AgentAuthorized::SIGNATURE_HASH,
        ];
        let mut found = logs(&p, alloy::rpc::types::Filter::new().address(d.settlement).event_signature(wanted), from, Some(to)).await?;
        found.sort_by_key(|l| (l.block_number, l.log_index));
        for l in found {
            let block = l.block_number.unwrap_or(from);
            if let Ok(ev) = LeanSettlement::EntryDelisted::decode_log(&l.inner) {
                r.delisted.entry(ev.entryId).or_default().push(block);
            } else if let Ok(ev) = LeanSettlement::Left::decode_log(&l.inner) {
                r.left.entry(ev.identity).or_default().push(block);
            } else if let Ok(ev) = LeanSettlement::FeeSet::decode_log(&l.inner) {
                r.fees.insert(ev.contributor, ev.fee);
            } else if let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) {
                let epoch = epoch_of_block(&p, r, block, l.block_timestamp).await?;
                record_claim(r, &ev, d.usdc_f(ev.amount), epoch);
            } else if let Ok(ev) = LeanSettlement::AgentAuthorized::decode_log(&l.inner) {
                r.keys.insert((ev.payer, ev.agent));
            }
        }
        // USDC sent between the wallets Settlement knows. A wallet seen for the first time has its sends read from
        // Settlement's first block; the rest only over the new blocks.
        let known: std::collections::BTreeSet<Address> =
            r.uses.iter().map(|u| u.payer).chain(r.listed.values().map(|e| e.0)).filter(|a| *a != d.settlement && *a != d.pool).collect();
        let mut fresh: Vec<Address> = Vec::new();
        let mut again: Vec<Address> = Vec::new();
        for a in &known {
            match r.sends_read.get(a) {
                None => fresh.push(*a),
                Some(_) => again.push(*a),
            }
        }
        let transfer = USDC::Transfer::SIGNATURE_HASH;
        for (who, start) in [(fresh, d.block), (again, from)] {
            for chunk in who.chunks(64) {
                let senders: Vec<FixedBytes<32>> = chunk.iter().map(|a| a.into_word()).collect();
                let filter = alloy::rpc::types::Filter::new().address(d.usdc).event_signature(transfer).topic1(senders);
                for l in logs(&p, filter, start, Some(to)).await? {
                    if let Ok(ev) = USDC::Transfer::decode_log(&l.inner) {
                        if known.contains(&ev.to) && ev.from != ev.to {
                            r.sent.insert((ev.from, ev.to));
                        }
                    }
                }
                for a in chunk {
                    r.sends_read.insert(*a, to);
                }
            }
        }
        r.to = to;
    }

    let mut h = History { canary_operator: Some(r.platform), ..History::default() };
    let mut ids: Vec<_> = r.listed.keys().copied().collect();
    ids.sort();
    for id in ids {
        let (contributor, domain, description, at) = r.listed[&id].clone();
        // It stopped being live at its first delisting or leaving after this listing.
        let ended = r.delisted.get(&id).into_iter().flatten().chain(r.left.get(&contributor).into_iter().flatten()).copied().filter(|b| *b >= at.0).min();
        let listed_epoch = epoch_of_block(&p, r, at.0, None).await?;
        let ended_epoch = match ended {
            Some(b) => Some(epoch_of_block(&p, r, b, None).await?),
            None => None,
        };
        h.entries.push(Listed {
            id,
            contributor,
            site: unbrowse_learn::identity::site_of(&domain),
            what: description,
            fee: d.usdc_f(r.fees.get(&contributor).copied().unwrap_or_default()),
            listed_at: at,
            listed_epoch,
            ended_epoch,
        });
    }
    h.uses = r.uses.clone();
    h.failures = r.failures.clone();
    h.links = r.keys.iter().map(|&(wallet, agent)| Link::Key { wallet, agent }).chain(r.sent.iter().map(|&(from, to)| Link::Sent { from, to })).collect();
    *held = Some(kept);
    Ok(h)
}

/// Every route's standings now (`rank::reputation::standings`), from the chain's own record, with nobody verified as
/// a person: no proof of personhood is chosen yet (R1.34). It takes the deployment, not the chain, so a pick can leave
/// it reading in the background when it can't wait for it.
pub async fn standings(d: Deployment) -> Result<crate::rank::reputation::Standings, String> {
    let h = reputation_history(&d).await?;
    let p = ProviderBuilder::new().connect_http(url());
    let now = LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(|e| e.to_string())?;
    Ok(crate::rank::reputation::standings(&h, now, &crate::rank::reputation::NoProofYet))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failed line claimed past the cap pays like a passed one, but the ranking reads it as a failure of the entry,
    /// never as a pass.
    #[test]
    fn a_claimed_failed_line_counts_as_a_failure_not_a_pass() {
        let line = |passed: bool| LeanSettlement::Claimed {
            payer: Address::repeat_byte(1),
            agent: Address::repeat_byte(2),
            entryId: FixedBytes::repeat_byte(3),
            amount: U256::from(10_000),
            index: U256::from(0),
            passed,
        };
        let mut r = UseRecord::default();
        record_claim(&mut r, &line(true), 0.01, 5);
        record_claim(&mut r, &line(false), 0.01, 5);
        assert_eq!(r.uses.len(), 1, "one pass");
        assert_eq!(r.failures, vec![crate::rank::reputation::Failure { entry: FixedBytes::repeat_byte(3), payer: Address::repeat_byte(1), epoch: 5 }]);
    }
}
