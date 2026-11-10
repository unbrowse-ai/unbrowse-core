//! What the node can know of its own writes from the chain without taking one RPC's word for it (security round 2,
//! R2-CHAIN-1). A receipt an RPC hands back is only the RPC's word; a receipt proven here is the chain's, short of a
//! forged chain of headers:
//!
//! - the block's header, as the RPC gives its fields, hashes to the block the receipt names (`Header::hash_slow`), so
//!   its roots are the block's;
//! - the block's transactions hash to the header's `transactionsRoot`, and one of them is the very bytes the node
//!   signed, by their hash, which the node made itself;
//! - the block's receipts hash to the header's `receiptsRoot`, and the receipt at that transaction's place says whether
//!   it ran and how much gas it took (the difference of the cumulative gas there and before it).
//!
//! What it costs is then the node's own sum: that gas at the fee it signed, against the header's base fee. When an
//! owner names a second RPC (`check_rpc`), the block hash at that height is read there too, so a forged header has to be
//! forged by both. A chain whose headers this build can't rehash (`HEADERS`) has nothing proven, and the node falls back
//! to the slower rules `inflight` keeps for a write it can't prove.

use std::sync::RwLock;

use alloy::consensus::{proofs, Transaction as _, TxEnvelope, TxReceipt};
use alloy::eips::eip2718::Encodable2718;
use alloy::eips::BlockNumberOrTag;
use alloy::primitives::{keccak256, B256, U256};
use alloy::providers::Provider;
use alloy::rpc::types::BlockTransactions;

use crate::sync::Shared;

/// A write of the node's, proven in a final block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proven {
    /// Whether it ran (`status`), from the receipt at its place.
    pub ran: bool,
    pub gas_used: u64,
    /// What it cost, in the chain's native units: its gas at the fee it was signed at against the block's base fee.
    /// `None` when the fee it was signed at isn't known here (a transaction of the node's it didn't price itself).
    pub cost: Option<U256>,
    pub block: u64,
    pub block_hash: B256,
}

/// The rule, on values already read: whether `header`, `txs` and `receipts`, as an RPC gave them, are the block
/// `claimed` and hold the node's transaction `ours`, and what it did. `signed` is the most fee a unit and the tip it was
/// signed at. An error is an answer that contradicts itself: a header that doesn't hash to its block, roots that don't
/// cover its lists, a transaction that isn't there.
pub fn prove(header: &alloy::consensus::Header, claimed: B256, txs: &[TxEnvelope], receipts: &[alloy::consensus::ReceiptEnvelope], ours: B256, signed: Option<(u128, u128)>) -> Result<Proven, String> {
    if header.hash_slow() != claimed {
        return Err("the block's header doesn't hash to the block the RPC names".into());
    }
    if proofs::calculate_transaction_root(txs) != header.transactions_root {
        return Err("the block's transactions don't hash to its header's transactions root".into());
    }
    let at = txs.iter().position(|t| keccak256(t.encoded_2718()) == ours).ok_or("the block doesn't hold the transaction the node signed")?;
    if receipts.len() != txs.len() || proofs::calculate_receipt_root(receipts) != header.receipts_root {
        return Err("the block's receipts don't hash to its header's receipts root".into());
    }
    let before = if at == 0 { 0 } else { receipts[at - 1].cumulative_gas_used() };
    let gas_used = receipts[at].cumulative_gas_used().checked_sub(before).ok_or("the block's receipts count gas backwards")?;
    let base = u128::from(header.base_fee_per_gas.unwrap_or(0));
    let cost = signed.map(|(max_fee, tip)| U256::from(gas_used) * U256::from(max_fee.min(base.saturating_add(tip))));
    Ok(Proven { ran: receipts[at].status(), gas_used, cost, block: header.number, block_hash: claimed })
}

/// Whether this chain's headers rehash here, by the chain the node signs on: learned from a block of the chain the first
/// time it is asked, and kept for the process. `false`: nothing on this chain can be proven by this build.
static HEADERS: RwLock<Option<(u64, bool)>> = RwLock::new(None);

/// What `prove_on` found.
#[derive(Clone, Debug, PartialEq)]
pub enum Inclusion {
    /// The write is in a final block, and this is what it did.
    Proven(Proven),
    /// What the proof needs isn't to be had here (the chain's headers don't rehash in this build, or its RPC serves no
    /// block receipts): only the RPC's word is.
    Unprovable(String),
}

/// Proves the node's transaction `ours`, mined in block `number` per its receipt, against what the RPC `p` serves of
/// that block (and, when the owner names one, what a second RPC says its hash is). An error is an answer that
/// contradicts itself or the second RPC: the writes stop (`rpc::halt`).
pub async fn prove_on<P: Provider>(p: &P, ours: B256, number: u64, signed: Option<(u128, u128)>) -> Result<Inclusion, String> {
    let chain = p.get_chain_id().await.map_err(|e| e.to_string())?;
    let known = *HEADERS.reading();
    let rehashes = match known {
        Some((c, ok)) if c == chain => ok,
        _ => {
            let Some(b) = p.get_block_by_number(BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())? else {
                return Ok(Inclusion::Unprovable("the RPC has no latest block".into()));
            };
            let ok = b.header.inner.hash_slow() == b.header.hash;
            *HEADERS.writing() = Some((chain, ok));
            ok
        }
    };
    if !rehashes {
        return Ok(Inclusion::Unprovable("this chain's block headers don't rehash in this build".into()));
    }
    let Some(block) = p.get_block_by_number(number.into()).full().await.map_err(|e| e.to_string())? else {
        return Ok(Inclusion::Unprovable(format!("the RPC has no block {number}")));
    };
    let BlockTransactions::Full(full) = &block.transactions else {
        return Ok(Inclusion::Unprovable("the RPC gave the block without its transactions".into()));
    };
    let txs: Vec<TxEnvelope> = full.iter().map(|t| t.inner.inner().clone()).collect();
    let receipts = match p.get_block_receipts(number.into()).await {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(Inclusion::Unprovable(format!("the RPC has no receipts for block {number}"))),
        Err(e) if e.as_error_resp().is_some() => return Ok(Inclusion::Unprovable(format!("the RPC serves no block receipts: {e}"))),
        Err(e) => return Err(e.to_string()),
    };
    let receipts: Vec<_> = receipts.into_iter().map(|r| r.inner.into_primitives_receipt()).collect();
    let proven = prove(&block.header.inner, block.header.hash, &txs, &receipts, ours, signed).map_err(|e| format!("block {number}: {e}"))?;
    crate::rpc::second_agrees_on_block(number, proven.block_hash).await?;
    Ok(Inclusion::Proven(proven))
}

/// The fee `tx` was signed at: its most a unit and its tip, for a write of the node's own.
pub fn signed_fee(tx: &TxEnvelope) -> (u128, u128) {
    (tx.max_fee_per_gas(), tx.max_priority_fee_per_gas().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::consensus::{Receipt, ReceiptEnvelope, ReceiptWithBloom, SignableTransaction, TxEip1559};
    use alloy::network::TxSignerSync;
    use alloy::primitives::{Address, Bloom, TxKind};
    use alloy::signers::local::PrivateKeySigner;

    fn signed(nonce: u64) -> TxEnvelope {
        let key = PrivateKeySigner::random();
        let mut tx = TxEip1559 { chain_id: 1337, nonce, gas_limit: 100_000, max_fee_per_gas: 50, max_priority_fee_per_gas: 2, to: TxKind::Call(Address::repeat_byte(7)), ..Default::default() };
        let sig = key.sign_transaction_sync(&mut tx).unwrap();
        TxEnvelope::Eip1559(tx.into_signed(sig))
    }

    fn receipt(ran: bool, cumulative: u64) -> ReceiptEnvelope {
        ReceiptEnvelope::Eip1559(ReceiptWithBloom { receipt: Receipt { status: ran.into(), cumulative_gas_used: cumulative, logs: vec![] }, logs_bloom: Bloom::ZERO })
    }

    /// A block as a chain makes it: its header over its transactions and receipts.
    fn block(txs: &[TxEnvelope], receipts: &[ReceiptEnvelope]) -> alloy::consensus::Header {
        alloy::consensus::Header {
            number: 9,
            base_fee_per_gas: Some(20),
            transactions_root: proofs::calculate_transaction_root(txs),
            receipts_root: proofs::calculate_receipt_root(receipts),
            ..Default::default()
        }
    }

    /// A receipt the node acts on is the block's: proven against the header's roots, at the place of the very bytes
    /// the node signed, with its cost the node's own sum. A receipt an RPC made up (another status, less gas, another
    /// transaction's place, a header with other roots, a block of another hash) proves nothing, and the write it was for
    /// is neither let go nor its gas given back on it.
    #[test]
    fn unproved_rpc_receipt_cannot_clear_once_or_refund_gas_reservation() {
        let (a, ours) = (signed(0), signed(1));
        let txs = vec![a, ours.clone()];
        let receipts = vec![receipt(true, 21_000), receipt(false, 71_000)];
        let header = block(&txs, &receipts);
        let me = keccak256(ours.encoded_2718());
        let p = prove(&header, header.hash_slow(), &txs, &receipts, me, Some(signed_fee(&ours))).unwrap();
        assert_eq!((p.ran, p.gas_used, p.cost), (false, 50_000, Some(U256::from(50_000u64 * 22))), "it reverted, took 50,000 gas, at the base fee of 20 and its tip of 2");

        let said_it_ran = vec![receipt(true, 21_000), receipt(true, 71_000)];
        assert!(prove(&header, header.hash_slow(), &txs, &said_it_ran, me, None).is_err(), "a receipt that says it ran");
        let said_cheap = vec![receipt(true, 21_000), receipt(false, 21_001)];
        assert!(prove(&header, header.hash_slow(), &txs, &said_cheap, me, None).is_err(), "a receipt that says it cost nothing");
        let forged = block(&txs, &said_it_ran);
        assert!(prove(&forged, header.hash_slow(), &txs, &said_it_ran, me, None).is_err(), "a header made to fit, under the real block's hash");
        assert!(prove(&forged, forged.hash_slow(), &txs, &said_it_ran, me, None).is_ok(), "only a header of its own hash fits it, which the second RPC and the chain's own hashes then refute");
        assert!(prove(&header, header.hash_slow(), &txs, &receipts, keccak256(b"another"), None).is_err(), "a transaction the block doesn't hold");
        assert!(prove(&header, B256::repeat_byte(1), &txs, &receipts, me, None).is_err(), "a block of another hash");
    }
}
