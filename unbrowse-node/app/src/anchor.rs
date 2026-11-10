//! The finalized chain the node has followed itself (security round 3, R3-CHAIN-1). A receipt proven against its block
//! (`proof::prove`) shows the block holds the write, not that the block is the chain's: an RPC can make a block of its
//! own, at any height, whose header, transactions and receipts all agree. So a proven block must also be one the node
//! has seen the chain's finalized history pass through:
//!
//! - **Checkpoints.** From the first time it looks, the node keeps finalized heads (`Anchored`), each linked to the one
//!   before by every header between them, each of which it rehashes itself and checks names the one before as its
//!   parent (`walk_down`). A new head is taken only once those links reach the last checkpoint, and, when the owner
//!   names a second RPC, only once that RPC has the same block at the head's height. A gap too long to link starts a
//!   new run of checkpoints, and what fell in the gap is never anchored.
//! - **Anchoring.** A block is anchored when, walking down from a checkpoint above it by the parent hashes the node
//!   rehashes itself, the block at its height is that block (`anchored`). A block made by the RPC, however
//!   self-consistent, isn't on that walk: to put it there the RPC would have to have forged every header since the node
//!   began watching, and the second RPC every one too.
//!
//! The first checkpoint is the RPC's word (and the second RPC's) when the node first looked; what the node can't do
//! without verifying consensus itself is know that word was true. `docs/MONEY.md` says what that leaves.

use std::future::Future;

use alloy::primitives::B256;
use serde::{Deserialize, Serialize};

/// The most headers one link walks: a new head farther than this from the last checkpoint starts a new run, and the
/// gap is never anchored. About an hour of Arc's blocks.
pub const MAX_LINK: u64 = 10_000;
/// The most checkpoints kept: the oldest go first. At a checkpoint a pass, several days of them.
pub const MAX_CHECKPOINTS: usize = 8_192;

/// The finalized heads the node has linked, by chain: runs of checkpoints, oldest first, each run ascending and each
/// checkpoint linked to the one before it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Anchored {
    pub chain_id: u64,
    pub runs: Vec<Vec<(u64, B256)>>,
}

impl Anchored {
    /// The last checkpoint, if any.
    pub fn head(&self) -> Option<(u64, B256)> {
        self.runs.last().and_then(|r| r.last()).copied()
    }

    fn prune(&mut self) {
        let mut total: usize = self.runs.iter().map(Vec::len).sum();
        while total > MAX_CHECKPOINTS {
            let first = &mut self.runs[0];
            first.remove(0);
            total -= 1;
            if first.is_empty() {
                self.runs.remove(0);
            }
        }
    }
}

/// Where headers come from: by hash, as the RPC serves them. Whatever it serves is rehashed before it is used.
pub trait Headers {
    fn by_hash(&self, hash: B256) -> impl Future<Output = Result<Option<alloy::consensus::Header>, String>> + Send;
}

/// Walks from the block `hash`, at height `number`, down to height `to`, by parent hashes: every header on the way is
/// fetched by the hash the walk derived, rehashed here, and must be at the height the walk expects. The hash at `to`, as
/// the walk derives it. An error for a header that doesn't rehash to the hash it was asked by, a height out of place, or
/// a walk longer than `MAX_LINK`.
pub async fn walk_down<H: Headers>(src: &H, hash: B256, number: u64, to: u64) -> Result<B256, String> {
    if to > number {
        return Err(format!("block {to} is above {number}"));
    }
    if number - to > MAX_LINK {
        return Err(format!("{} blocks to link, more than {MAX_LINK}", number - to));
    }
    let (mut at, mut height) = (hash, number);
    while height > to {
        let h = src.by_hash(at).await?.ok_or_else(|| format!("the RPC has no block {at:#x}"))?;
        if h.hash_slow() != at {
            return Err(format!("the header the RPC gave for {at:#x} hashes otherwise"));
        }
        if h.number != height {
            return Err(format!("the header for {at:#x} says it is block {}, not {height}", h.number));
        }
        at = h.parent_hash;
        height -= 1;
    }
    Ok(at)
}

/// Takes the finalized head (`number`, `hash`) as the next checkpoint when the links from it reach the last one; one
/// too far to link starts a new run. `agreed` says whether a second RPC, when one must be asked, has the same block at
/// that height; a head it doesn't agree on is never taken. Whether the head was taken.
pub async fn extend<H: Headers>(chain: &mut Anchored, number: u64, hash: B256, agreed: bool, src: &H) -> Result<bool, String> {
    if !agreed {
        return Ok(false);
    }
    match chain.head() {
        None => chain.runs.push(vec![(number, hash)]),
        Some((m, _)) if number <= m => return Ok(false),
        Some((m, hm)) if number - m > MAX_LINK => {
            let _ = hm;
            chain.runs.push(vec![(number, hash)]);
        }
        Some((m, hm)) => {
            let derived = walk_down(src, hash, number, m).await?;
            if derived != hm {
                return Err(format!("the finalized block {number} ({hash:#x}) doesn't descend from block {m} ({hm:#x}), which the node had taken as final"));
            }
            chain.runs.last_mut().expect("a head has a run").push((number, hash));
        }
    }
    chain.prune();
    Ok(true)
}

/// Whether block `number` at `hash` is on the finalized chain the node has followed: the walk down from the lowest
/// checkpoint at or above it, in the same run, arrives at `hash` at that height. False for a block below every run,
/// above every checkpoint, or in a gap between runs.
pub async fn anchored<H: Headers>(chain: &Anchored, number: u64, hash: B256, src: &H) -> Result<bool, String> {
    for run in &chain.runs {
        let Some(&(start, _)) = run.first() else { continue };
        if number < start {
            continue;
        }
        let Some(&(c, hc)) = run.iter().find(|(n, _)| *n >= number) else { continue };
        return Ok(walk_down(src, hc, c, number).await? == hash);
    }
    Ok(false)
}

/// Headers as the node's RPC (or the second) serves them, each answer read within its bound (`proof::fetch`).
pub struct FromRpc(pub crate::proof::Url);

impl Headers for FromRpc {
    async fn by_hash(&self, hash: B256) -> Result<Option<alloy::consensus::Header>, String> {
        match crate::proof::fetch(&self.0, "eth_getBlockByHash", serde_json::json!([hash, false]), crate::proof::MAX_HEADER_BYTES).await? {
            crate::proof::Answer::Value(v) => serde_json::from_value::<alloy::rpc::types::Block>(v).map(|b| Some(b.header.inner)).map_err(|e| format!("a header doesn't read: {e}")),
            crate::proof::Answer::Null => Ok(None),
            crate::proof::Answer::Refused(e) => Err(e),
        }
    }
}

fn path() -> std::path::PathBuf {
    crate::chain::dir().join("headers.json")
}

/// One change to the checkpoints at a time in this process; `node.lock` keeps other processes off the folder.
static ADVANCING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Takes the chain's finalized head as a checkpoint, if it links (`extend`): on a chain reached over the network, only
/// with a second RPC named that has the same block there (`rpc::second_url`). A head that doesn't descend from the last
/// checkpoint, or whose header doesn't rehash, stops every write (`rpc::halt`).
pub async fn advance(chain_id: u64) -> Result<Anchored, String> {
    let _one = ADVANCING.lock().await;
    let url = crate::chain::url();
    let mut kept: Anchored = crate::store::read_json_strict(&path(), &unbrowse_files::HEADER_CHAIN)?;
    if kept.chain_id != chain_id {
        kept = Anchored { chain_id, runs: Vec::new() };
    }
    let head = match crate::proof::fetch(&url, "eth_getBlockByNumber", serde_json::json!(["finalized", false]), crate::proof::MAX_HEADER_BYTES).await? {
        crate::proof::Answer::Value(v) => serde_json::from_value::<alloy::rpc::types::Block>(v).map_err(|e| format!("the finalized header doesn't read: {e}"))?,
        _ => return Ok(kept),
    };
    let (number, hash) = (head.header.inner.number, head.header.inner.hash_slow());
    if hash != head.header.hash {
        let why = format!("the RPC's finalized header for block {number} doesn't hash to the hash it gives: the RPC is lying, or this build can't rehash this chain's headers (`arc_headers_rehash_in_this_build`), and either way nothing about its blocks can be proven");
        crate::rpc::halt(&why);
        return Err(why);
    }
    let agreed = match crate::rpc::second_url()? {
        Some(_) => match crate::rpc::second_agrees_on_block(number, hash).await {
            Ok(()) => true,
            // A second RPC behind waits; one that disagrees has stopped every write.
            Err(e) if e.contains("hasn't reached") || e.contains("didn't answer") => false,
            Err(e) => return Err(e),
        },
        None => crate::rpc::chain_is_here(),
    };
    match extend(&mut kept, number, hash, agreed, &FromRpc(url)).await {
        Ok(true) => {
            let _file = crate::store::hold_money_file(&path(), crate::store::MONEY_LOCK_WAIT)?;
            crate::store::write_json(&path(), &unbrowse_files::HEADER_CHAIN, &kept)?;
        }
        Ok(false) => {}
        Err(e) => {
            crate::rpc::halt(&e);
            return Err(e);
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Mem(HashMap<B256, alloy::consensus::Header>);

    impl Headers for Mem {
        async fn by_hash(&self, hash: B256) -> Result<Option<alloy::consensus::Header>, String> {
            Ok(self.0.get(&hash).cloned())
        }
    }

    /// A chain of `n` headers from height 0, each naming the one before as its parent; `salt` makes another chain.
    fn chain(n: u64, salt: u8) -> Vec<alloy::consensus::Header> {
        let mut out: Vec<alloy::consensus::Header> = Vec::new();
        for i in 0..n {
            let parent = out.last().map(|h| h.hash_slow()).unwrap_or_default();
            out.push(alloy::consensus::Header { number: i, parent_hash: parent, extra_data: vec![salt].into(), ..Default::default() });
        }
        out
    }

    /// A block an RPC made, however self-consistent, at any height, is never anchored: only one the walk down from a
    /// checkpoint the node linked itself arrives at. A head that doesn't descend from the last checkpoint is an
    /// error; one too far to link starts a new run, whose gap is never anchored; a head the second RPC doesn't agree on
    /// is never taken.
    #[tokio::test]
    async fn a_self_consistent_header_at_a_fake_height_is_not_anchored() {
        let real = chain(40, 1);
        let forged = chain(40, 2);
        let mut src: HashMap<B256, alloy::consensus::Header> = real.iter().map(|h| (h.hash_slow(), h.clone())).collect();
        src.extend(forged.iter().map(|h| (h.hash_slow(), h.clone())));
        let src = Mem(src);
        let mut a = Anchored { chain_id: 1, runs: Vec::new() };
        assert!(extend(&mut a, 10, real[10].hash_slow(), true, &src).await.unwrap(), "the first head, on first look");
        assert!(extend(&mut a, 30, real[30].hash_slow(), true, &src).await.unwrap(), "a head that descends from it");
        assert!(anchored(&a, 20, real[20].hash_slow(), &src).await.unwrap(), "a real block between them");
        assert!(!anchored(&a, 20, forged[20].hash_slow(), &src).await.unwrap(), "a forged block at the same height");
        assert!(!anchored(&a, 5, real[5].hash_slow(), &src).await.unwrap(), "a block before the node looked");
        assert!(!anchored(&a, 35, real[35].hash_slow(), &src).await.unwrap(), "a block past the last checkpoint");
        assert!(!extend(&mut a, 39, real[39].hash_slow(), false, &src).await.unwrap(), "a head the second RPC doesn't agree on");
        assert!(extend(&mut a, 39, forged[39].hash_slow(), true, &src).await.is_err(), "a head that doesn't descend from the last checkpoint");
        assert_eq!(a.head(), Some((30, real[30].hash_slow())), "and nothing of it was taken");
    }
}
