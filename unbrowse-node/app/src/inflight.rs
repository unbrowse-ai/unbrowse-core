//! The writes that must not go twice. Most of the node's writes are safe to make again: a line is spent once, a root
//! posted once, a fee set to a value, so whoever made one sends it again on its next pass if it can't tell what became
//! of it. A deposit, a registration, a stake and a bounty stake aren't: the chain takes a second one as a second one,
//! and a write can be out of the node's sight and still land. It may be waiting in the chain's pool past `RECEIPT_TIMEOUT`,
//! its RPC may have dropped the connection after taking it, or the node may have stopped. A read of the chain then shows
//! nothing changed, and a pass that trusted it would pay again.
//!
//! So such a write is signed first and kept here, its hash, its nonce and its signed bytes, before it goes out
//! (`once!`). Until its record is gone, nothing sends that write again: whoever would asks `settle`, which reads the
//! chain. A record stays until what the write was for is written down (`done`), so a node that stops between the
//! chain taking it and its own book counting it finds it on the next pass. Sending the kept bytes again can't make a
//! second write: the same signed transaction is one transaction, and any other at its nonce rules it out.
//!
//! One file per chain (`<chain>/sending.json`). A file that doesn't read stops these writes, never the rest: it is the
//! only thing that says whether one is out.

use std::sync::Mutex;

use alloy::consensus::TxEnvelope;
use alloy::eips::eip2718::Encodable2718;
use alloy::network::{Ethereum, TransactionBuilder};
use alloy::primitives::{Address, Bytes, B256};
use alloy::providers::Provider;
use alloy::rpc::types::{TransactionReceipt, TransactionRequest};
use serde::{Deserialize, Serialize};

use crate::rpc::{self, NodeWallet};
use crate::store;
use crate::sync::Locked;

/// A write that is out, or about to be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sending {
    /// What it is for, the same for every try: only one write of a key can be out.
    pub key: String,
    /// What the write is, as the owner is told.
    pub what: String,
    pub signer: Address,
    pub nonce: u64,
    pub tx: B256,
    /// The signed transaction: sent again as it is while the chain hasn't taken it.
    pub raw: Bytes,
    /// When it was signed, by this machine's clock.
    pub at: u64,
    /// What it moves, in the write's own token, for whoever counts it once it lands.
    #[serde(default)]
    pub amount: f64,
    /// The book that counts it, when one must before the record goes (`autostake`). Nobody's is `pass`'s to clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<String>,
    /// The node's own other transactions signed at its nonce since (`note_nonce`): once one of them is final, this
    /// write can never land, and only then is it let go.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<B256>,
    /// Whether the owner was told that its nonce went to a transaction the node didn't sign.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

/// What a kept write came to, by what the chain says of it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    /// In a final block, and it did what it says.
    Landed,
    /// In a final block, and it did nothing.
    Reverted,
    /// It can't land: another transaction took its nonce, or the RPC won't take its bytes, and it stayed that way.
    Gone,
    /// None of those yet.
    Waiting,
}

/// The rule, with the chain's answers as plain values. `mined` is the status of its own final receipt, `other_final`
/// whether another transaction the node signed at its nonce is final. Nothing else lets it go: an RPC that says the
/// nonce was taken, or that won't take its bytes, says nothing a lying RPC can't, and a write let go on its word would be
/// signed again at another nonce while the first is still held to land beside it.
pub fn seen(mined: Option<bool>, other_final: bool) -> Seen {
    match mined {
        Some(true) => Seen::Landed,
        Some(false) => Seen::Reverted,
        None if other_final => Seen::Gone,
        None => Seen::Waiting,
    }
}

/// Whether what an RPC answered to a signed write means it holds that nonce already: the write isn't refused, it may
/// be the one that took it.
pub fn holds_nonce(said: &str) -> bool {
    ["nonce too low", "replacement transaction underpriced", "already known", "already imported"].iter().any(|w| said.contains(w))
}

/// What `settle` found.
#[derive(Debug)]
pub enum Settled {
    /// No write of this key is out: it may be sent.
    Clear,
    /// The write landed, in this final receipt, and its record stays until whoever asked calls `done`.
    Landed(Sending, TransactionReceipt),
    /// It may still land: nothing of this key may be sent.
    Waiting(Sending),
}

/// One change to the file at a time.
static FILE: Mutex<()> = Mutex::new(());

fn path() -> std::path::PathBuf {
    crate::chain::dir().join("sending.json")
}

/// Every write kept. A file that doesn't read is an error: it is what says whether one is out.
pub fn all() -> Result<Vec<Sending>, String> {
    store::read_json_strict(&path(), &unbrowse_files::SENDING)
}

fn of(key: &str) -> Result<Option<Sending>, String> {
    Ok(all()?.into_iter().find(|s| s.key == key))
}

fn keep(s: Sending) -> Result<(), String> {
    let _one = FILE.locked();
    let mut kept = all()?;
    if let Some(there) = kept.iter().find(|k| k.key == s.key) {
        return Err(format!("{} is already out ({:#x}), so another wasn't sent", there.what, there.tx));
    }
    kept.push(s);
    store::write_json(&path(), &unbrowse_files::SENDING, &kept)
}

/// Lets go of the write of `key`, once what it was for is written down or it came to nothing.
pub fn done(key: &str) -> Result<(), String> {
    let _one = FILE.locked();
    let mut kept = all()?;
    let had = kept.len();
    kept.retain(|s| s.key != key);
    if kept.len() == had {
        return Ok(());
    }
    store::write_json(&path(), &unbrowse_files::SENDING, &kept)
}

/// Reads the chain for the write of `key`: what a caller does first, before it reads anything that write would change.
/// A write that came to nothing is let go here, and the owner told, so `Clear` is all the caller sees of it. One that
/// may still land is sent again as it was signed, in case the chain never had it.
pub async fn settle<P: Provider>(p: &P, key: &str) -> Result<Settled, String> {
    let Some(s) = of(key)? else { return Ok(Settled::Clear) };
    let receipt = match p.get_transaction_receipt(s.tx).await.map_err(|e| e.to_string())? {
        // A block that isn't final yet can still drop it, so it counts as waiting.
        Some(r) => match rpc::finalized(p, r).await {
            Ok(r) => Some(r),
            Err(_) => return Ok(Settled::Waiting(s)),
        },
        None => None,
    };
    // Another of the node's own transactions at its nonce, final, rules it out for good.
    let mut other_final = false;
    if receipt.is_none() {
        for h in &s.others {
            if let Some(r) = p.get_transaction_receipt(*h).await.map_err(|e| e.to_string())? {
                if rpc::finalized(p, r).await.is_ok() {
                    other_final = true;
                    break;
                }
            }
        }
    }
    if receipt.is_none() && !other_final {
        let taken = p.get_transaction_count(s.signer).latest().await.map_err(|e| e.to_string())? > s.nonce;
        if taken {
            // Its nonce went to a transaction the node didn't sign (the key used elsewhere), or the RPC says so: either
            // way nothing here proves this write can't land, so it is never signed again. The owner is told once.
            if !s.told {
                tell(&s, "waiting", "The chain says another transaction took this write's nonce, and none the node signed: it isn't sent again, since it may still land. If this wallet sent from somewhere else, remove its entry from sending.json once you've checked it never landed");
                mark_told(key)?;
            }
        } else {
            // Kept alive: the same signed bytes, which can land once at most.
            let _ = p.send_raw_transaction(&s.raw).await;
        }
    }
    match (seen(receipt.as_ref().map(|r| r.status()), other_final), receipt) {
        (Seen::Landed, Some(r)) => Ok(Settled::Landed(s, r)),
        (Seen::Waiting, _) => Ok(Settled::Waiting(s)),
        (_, _) => {
            done(key)?;
            tell(&s, "failed", "It never took effect: nothing moved, and the node sends it again if it is still wanted");
            Ok(Settled::Clear)
        }
    }
}

fn mark_told(key: &str) -> Result<(), String> {
    let _one = FILE.locked();
    let mut kept = all()?;
    kept.iter_mut().filter(|s| s.key == key).for_each(|s| s.told = true);
    store::write_json(&path(), &unbrowse_files::SENDING, &kept)
}

/// Records that the node signed transaction `tx` at `signer`'s `nonce`: a kept write at that nonce can then be let go
/// once `tx` is final, since the two can't both land. Called for every write the node sends (`rpc::send_write`).
pub fn note_nonce(signer: Address, nonce: u64, tx: B256) -> Result<(), String> {
    let _one = FILE.locked();
    let mut kept = all()?;
    let mut changed = false;
    for s in kept.iter_mut().filter(|s| s.signer == signer && s.nonce == nonce && s.tx != tx && !s.others.contains(&tx)) {
        s.others.push(tx);
        changed = true;
    }
    if changed {
        store::write_json(&path(), &unbrowse_files::SENDING, &kept)?;
    }
    Ok(())
}

fn tell(s: &Sending, result: &str, note: &str) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "Node".into(),
        site: String::new(),
        what: format!("Looked again at {}", s.what),
        kind: "bond".into(),
        result: result.into(),
        ms: None,
        unb: None,
        tx: Some(format!("{:#x}", s.tx)),
        note: Some(note.into()),
    });
}

/// Run with each claim pass: what became of each kept write nothing else is waiting on, so a record never outlives the
/// write and the owner hears what became of one the node lost sight of. One a book must count first is that book's.
pub async fn pass<P: Provider>(p: &P) {
    let Ok(kept) = all() else { return };
    for s in kept.into_iter().filter(|s| s.book.is_none()) {
        if let Ok(Settled::Landed(s, _)) = settle(p, &s.key).await {
            if done(&s.key).is_ok() {
                tell(&s, "done", "It landed after the node stopped waiting for it");
            }
        }
    }
}

/// `call` as a signed transaction of `me`'s, filled as the node's provider fills every write: the next nonce by the
/// RPC's pending count, its own gas estimate and its fee estimate.
async fn signed<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address, wallet: &NodeWallet) -> Result<(TxEnvelope, rpc::Priced), String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let p = &call.provider;
    let mut tx: TransactionRequest = call.as_ref().clone();
    tx.from = Some(me);
    // The chain the node runs on, which the RPC must agree it is (`rpc::same_chain`), never only its word.
    tx.chain_id = Some(rpc::same_chain(p).await?);
    tx.nonce = Some(p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?);
    let gas = p.estimate_gas(tx.clone()).await.map_err(|e| e.to_string())?;
    let priced = rpc::priced(p, gas).await?;
    tx.gas = Some(priced.gas);
    tx.max_fee_per_gas = Some(priced.max_fee);
    tx.max_priority_fee_per_gas = Some(priced.tip);
    let signed = <TransactionRequest as TransactionBuilder<Ethereum>>::build(tx, wallet).await.map_err(|e| e.to_string())?;
    Ok((signed, priced))
}

/// What `once!` does on the node's turn to write: signs `call`, keeps it, then sends it and waits, a bounded time, for
/// its receipt. Refused before it goes (no gas, a call that would revert, a file that can't be kept), nothing is kept.
/// Refused by the RPC, nothing was sent and the record goes. Anything else leaves the record for `settle`.
pub async fn send<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address, wallet: &NodeWallet, key: &str, amount: f64, book: Option<String>, what: &str) -> Result<TransactionReceipt, String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    if let Some(short) = crate::chain::short_of(call, me).await.map_err(|e| format!("{what}: {e}"))? {
        return Err(format!("{what}: {short}"));
    }
    let (signed, priced) = signed(call, me, wallet).await.map_err(|e| format!("{what}: {e}"))?;
    let spend = rpc::Spend::reserve(&priced).map_err(|e| format!("{what}: {e}"))?;
    let tx = *signed.tx_hash();
    let raw: Bytes = signed.encoded_2718().into();
    let nonce = alloy::consensus::Transaction::nonce(&signed);
    keep(Sending { key: key.into(), what: what.into(), signer: me, nonce, tx, raw: raw.clone(), at: store::now(), amount, book, others: Vec::new(), told: false })?;
    match call.provider.send_raw_transaction(&raw).await {
        Ok(pending) => {
            let receipt = pending.with_timeout(Some(rpc::RECEIPT_TIMEOUT)).get_receipt().await.map_err(|e| rpc::unsettled_error(what, e));
            spend.settle(receipt.as_ref().ok());
            receipt
        }
        Err(e) => match e.as_error_resp() {
            Some(r) if !holds_nonce(&r.message) => {
                spend.release();
                done(key)?;
                Err(format!("{what}: {}", r.message))
            }
            _ => Err(rpc::unsettled_error(what, e)),
        },
    }
}

/// Makes the kept write of `key` older by `secs`, for a test that can't wait for it.
#[cfg(test)]
pub fn age(key: &str, secs: u64) {
    let _one = FILE.locked();
    let mut kept = all().unwrap();
    kept.iter_mut().filter(|s| s.key == key).for_each(|s| s.at -= secs);
    store::write_json(&path(), &unbrowse_files::SENDING, &kept).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sending(key: &str) -> Sending {
        Sending { key: key.into(), what: "the deposit".into(), signer: Address::ZERO, nonce: 7, tx: B256::ZERO, raw: Bytes::new(), at: 1, amount: 5.0, book: None, others: Vec::new(), told: false }
    }

    /// A kept write is let go only on a final receipt of a transaction the node signed: its own (it landed or did
    /// nothing), or another of the node's at its nonce (it can never land). Time, a nonce an RPC says is taken, or bytes
    /// it won't take never let it go: on that word alone it would be signed again at a fresh nonce while the first can
    /// still land, and a lying RPC would get both.
    #[test]
    fn a_once_only_write_is_let_go_only_when_its_nonce_is_spent_by_the_node() {
        assert_eq!(seen(Some(true), false), Seen::Landed);
        assert_eq!(seen(Some(false), false), Seen::Reverted);
        assert_eq!(seen(None, false), Seen::Waiting, "no receipt of the node's own: whatever the RPC says of the nonce");
        assert_eq!(seen(None, true), Seen::Gone, "another of the node's transactions at its nonce is final");
    }

    /// Every transaction the node signs at a kept write's nonce is noted on it, once, and only on writes of that
    /// signer at that nonce.
    #[test]
    fn a_transaction_at_a_kept_nonce_is_noted_on_the_write() {
        let _home = store::scratch_home("sending-nonce");
        keep(sending("deposit")).unwrap();
        let other = B256::repeat_byte(9);
        note_nonce(Address::ZERO, 7, other).unwrap();
        note_nonce(Address::ZERO, 7, other).unwrap();
        note_nonce(Address::ZERO, 8, B256::repeat_byte(8)).unwrap();
        note_nonce(Address::repeat_byte(1), 7, B256::repeat_byte(7)).unwrap();
        assert_eq!(of("deposit").unwrap().unwrap().others, vec![other]);
    }

    /// An RPC that says it holds the nonce hasn't refused the write: that may be the write itself.
    #[test]
    fn an_rpc_that_holds_the_nonce_has_not_refused_the_write() {
        assert!(holds_nonce("already known") && holds_nonce("nonce too low: next nonce 8, tx nonce 7"));
        assert!(!holds_nonce("max fee per gas less than block base fee"));
    }

    /// Only one write of a key is kept, and the file that says so is never read as empty.
    #[test]
    fn a_key_holds_one_write_and_a_spoiled_file_stops_the_next() {
        let _home = store::scratch_home("sending");
        keep(sending("deposit")).unwrap();
        assert!(keep(sending("deposit")).is_err(), "a second of the same key");
        keep(sending("identity")).unwrap();
        done("deposit").unwrap();
        assert_eq!(all().unwrap().len(), 1);
        std::fs::write(path(), b"{ not json").unwrap();
        assert!(all().is_err() && keep(sending("deposit")).is_err());
    }
}
