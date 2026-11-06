//! Signed listings and listing roots (protocol §2.3–2.4, R2.14–R2.19).
//!
//! A listing is the contributor's signed word that a body is theirs and on what terms: the route, the body's content
//! identifier (`recipe::content_id`), the contributor's identity, the version and the version it supersedes, and a
//! commitment to its terms (description, response shape, price). The owner key signs it as EIP-712 typed data under
//! Settlement's domain (`chain::domain`), so a signature holds on one chain and for one deployment only.
//!
//! Listing writes nothing to the chain (R2.15). Before a listing spreads, a root holding its leaf is posted (`postRoot`):
//! by its node, when it pays its own gas (R2.19), or by the rewards reserve's poster, which posts one root an interval
//! over every leaf sent to it (R2.20), so a wallet with no gas lists too (spec §76 item 2). The root's block proves the
//! listing existed by then. The node keeps each root's leaf list with its listings and serves each listing with its
//! leaf, its place in the root and its proof. The chain learns of a listing only at its first claim, which carries it
//! (`Listings.showAndClaim`, R2.18) and credits the body's entry, `chain::content_entry_id`, to its contributor.
//!
//! A reader keeps a listing when the signature is the contributor identity's key and the leaf is under a posted root
//! (R2.15). The chain need hold no entry for it: no claim may have shown it yet. When it holds one, the entry must be
//! credited to this listing's contributor, live, and for its site. The chain credits the earliest listing *shown*, so
//! one credited to another contributor is a copy's until its contributor contests it ([`contest`]), which only that
//! contributor's node has any reason to do while the credit isn't final.
//!
//! The leaf of a listing is `keccak256(keccak256(digest))`, the digest being the listing's EIP-712 signing hash
//! (`Listings.leafOf`). Listing roots are positional trees (`Listings.rootOf`): a leaf's index is the path its proof
//! climbs, so a proof shows where in its root a leaf sits, which orders copies in one root (R2.18).

use alloy::primitives::{keccak256, Address, FixedBytes, Signature};
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use unbrowse_core::KeyStore;

use crate::recipe::{self, Recipe};
use crate::{chain, erc8004, store};
use crate::sync::Locked;

mod typed {
    alloy::sol! {
        /// A listing as EIP-712 types it. Its own type under Settlement's domain, so its signature is never a voucher's.
        struct Listing { string routeId; string site; string contentId; string agentId; uint64 version; string supersedes; bytes32 terms; }
    }
}

/// How a listing is priced: by the contributor's detail fee on Settlement, one fee for every entry it lists, read at
/// call time, and never under `amount`, the listed price, in USDC's smallest unit as a decimal string: the least a use
/// pays, and what a check is held to (R6.29). The contract reads it from the terms in full (`FraudCourt.priceOf`),
/// which canonical JSON puts first in the price object. A listing with no amount, from before, lists no price a check
/// can be held to, and its terms hash as they always did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    pub kind: String,
    pub currency: String,
}

impl Default for Price {
    fn default() -> Self {
        Self { amount: None, kind: "detail_fee".into(), currency: "USDC".into() }
    }
}

impl Price {
    /// The detail fee, listed at `amount` units of USDC.
    pub fn listed(amount: alloy::primitives::U256) -> Self {
        Self { amount: Some(amount.to_string()), ..Self::default() }
    }

    /// The listed price in USDC's smallest unit, if the listing names one.
    pub fn units(&self) -> Option<alloy::primitives::U256> {
        self.amount.as_deref().and_then(|a| a.parse().ok())
    }
}

/// What a listing offers: the contributor's description (a claim, read as data, R2.22, R2.25), the response's shape
/// and the price schedule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terms {
    pub description: String,
    pub response: Option<Value>,
    pub price: Price,
}

/// A listing, signed by its contributor's owner key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedListing {
    pub route_id: String,
    /// The host the route calls: the on-chain entry's domain.
    pub site: String,
    pub content_id: String,
    /// The contributor's identity: its ERC-8004 `agentId` (decimal), or its wallet address on a devnet with no registry.
    pub agent_id: String,
    pub version: u64,
    /// The content identifier of the contributor's own version this one replaces.
    pub supersedes: Option<String>,
    pub terms: Terms,
    /// The owner key's signature over the digest, 65 bytes in hex.
    pub sig: String,
}

/// The most bytes a listing's response shape takes in its terms: listings travel many to a peer answer.
const MAX_SHAPE_BYTES: usize = 4096;

/// The shape as terms carry it: whole when small, else cut to the depth that fits, deeper values named only by kind.
pub fn bounded_shape(shape: Option<Value>) -> Option<Value> {
    fn cut(v: &Value, depth: usize) -> Value {
        match v {
            Value::Object(_) if depth == 0 => Value::String("object".into()),
            Value::Array(_) if depth == 0 => Value::String("array".into()),
            Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), cut(v, depth - 1))).collect()),
            Value::Array(xs) => Value::Array(xs.iter().map(|x| cut(x, depth - 1)).collect()),
            x => x.clone(),
        }
    }
    let shape = shape?;
    let fits = |v: &Value| recipe::canonical_json(v).len() <= MAX_SHAPE_BYTES;
    if fits(&shape) {
        return Some(shape);
    }
    (0..8).rev().map(|d| cut(&shape, d)).find(fits)
}

impl SignedListing {
    /// The terms in full, as their canonical bytes: what a check carries for the contract to read the price from.
    pub fn terms_bytes(&self) -> Vec<u8> {
        recipe::canonical_json(&serde_json::to_value(&self.terms).unwrap_or_default())
    }

    /// The commitment to the terms the signature covers: the hash of their canonical bytes.
    pub fn terms_hash(&self) -> FixedBytes<32> {
        keccak256(self.terms_bytes())
    }

    /// The EIP-712 digest the owner key signs.
    pub fn digest(&self, domain: &Eip712Domain) -> FixedBytes<32> {
        typed::Listing {
            routeId: self.route_id.clone(),
            site: self.site.clone(),
            contentId: self.content_id.clone(),
            agentId: self.agent_id.clone(),
            version: self.version,
            supersedes: self.supersedes.clone().unwrap_or_default(),
            terms: self.terms_hash(),
        }
        .eip712_signing_hash(domain)
    }

    /// The listing's leaf in a listing root.
    pub fn leaf(&self, domain: &Eip712Domain) -> FixedBytes<32> {
        keccak256(keccak256(self.digest(domain)))
    }

    /// The entry its body is paid under on the chain (`Listings.entryIdOf`).
    pub fn entry(&self) -> FixedBytes<32> {
        chain::content_entry_id(&self.content_id)
    }

    /// Whether it lists a skill: a skill names no site (R2.14, R4.9).
    pub fn is_skill(&self) -> bool {
        self.site.is_empty()
    }

    /// The key that signed it.
    pub fn signer(&self, domain: &Eip712Domain) -> Result<Address, String> {
        let bytes = hex::decode(self.sig.strip_prefix("0x").unwrap_or(&self.sig)).map_err(|_| "the listing's signature isn't hex")?;
        let sig = Signature::try_from(bytes.as_slice()).map_err(|e| format!("the listing's signature doesn't read: {e}"))?;
        sig.recover_address_from_prehash(&self.digest(domain)).map_err(|e| format!("the listing's signature doesn't recover: {e}"))
    }

    /// The same listing, signed by `key`.
    pub fn signed(mut self, key: &PrivateKeySigner, domain: &Eip712Domain) -> Result<SignedListing, String> {
        let sig = key.sign_hash_sync(&self.digest(domain)).map_err(|e| e.to_string())?;
        self.sig = format!("0x{}", hex::encode(sig.as_bytes()));
        Ok(self)
    }
}

/// What a contributor signs to withdraw its listing of a body (R2.16): the body's entry and content id, and when, after
/// a domain of its own and Settlement's EIP-712 domain separator, so no signature made for anything else, on any other
/// chain or deployment, reads as one.
pub fn withdrawal_digest(domain: &Eip712Domain, entry: FixedBytes<32>, content_id: &str, at: u64) -> FixedBytes<32> {
    keccak256([b"unbrowse/withdrawal/1".as_slice(), domain.separator().as_slice(), entry.as_slice(), content_id.as_bytes(), &at.to_be_bytes()].concat())
}

/// The withdrawal `key` signs, in hex.
pub fn sign_withdrawal(key: &PrivateKeySigner, domain: &Eip712Domain, entry: FixedBytes<32>, content_id: &str, at: u64) -> Result<String, String> {
    let sig = key.sign_hash_sync(&withdrawal_digest(domain, entry, content_id, at)).map_err(|e| e.to_string())?;
    Ok(format!("0x{}", hex::encode(sig.as_bytes())))
}

/// The key that signed a withdrawal, if it reads as one.
pub fn withdrawal_signer(sig: &str, domain: &Eip712Domain, entry: FixedBytes<32>, content_id: &str, at: u64) -> Result<Address, String> {
    let bytes = hex::decode(sig.strip_prefix("0x").unwrap_or(sig)).map_err(|_| "the withdrawal's signature isn't hex")?;
    let sig = Signature::try_from(bytes.as_slice()).map_err(|e| format!("the withdrawal's signature doesn't read: {e}"))?;
    sig.recover_address_from_prehash(&withdrawal_digest(domain, entry, content_id, at)).map_err(|e| format!("the withdrawal's signature doesn't recover: {e}"))
}

/// A listing as it spreads: with its leaf, the root holding it, its leaf's index there and the proof that it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proven {
    pub listing: SignedListing,
    pub leaf: FixedBytes<32>,
    pub root: FixedBytes<32>,
    /// The leaf's place in the root: the path its proof climbs (`Listings.rootOf`).
    #[serde(default)]
    pub index: u64,
    pub proof: Vec<FixedBytes<32>>,
}

/// The most levels a listing root's proof may climb (`Listings.MAX_DEPTH`).
pub const MAX_DEPTH: usize = 24;

impl Proven {
    /// Checks what needs no chain: the signature is `identity`'s key, and the leaf is this listing's and is at its
    /// index under the root. Returns the signer.
    pub fn check(&self, domain: &Eip712Domain, identity: Address) -> Result<Address, String> {
        let signer = self.listing.signer(domain)?;
        if signer != identity {
            return Err("the listing isn't signed by its contributor's key".into());
        }
        if self.leaf != self.listing.leaf(domain) {
            return Err("the leaf isn't this listing's".into());
        }
        if !climbs(self.root, self.leaf, self.index, &self.proof) {
            return Err("the listing isn't under the root it names".into());
        }
        Ok(signer)
    }

    /// The listing as `Listings.showAndClaim` takes it.
    pub fn shown(&self) -> Result<chain::ListingsDigest::Shown, String> {
        let l = &self.listing;
        Ok(chain::ListingsDigest::Shown {
            listing: chain::ListingsDigest::Listing {
                routeId: l.route_id.clone(),
                site: l.site.clone(),
                contentId: l.content_id.clone(),
                agentId: l.agent_id.clone(),
                version: l.version,
                supersedes: l.supersedes.clone().unwrap_or_default(),
                terms: l.terms_hash(),
            },
            sig: alloy::primitives::Bytes::from(hex::decode(l.sig.strip_prefix("0x").unwrap_or(&l.sig)).map_err(|_| "the listing's signature isn't hex")?),
            root: self.root,
            index: alloy::primitives::U256::from(self.index),
            proof: self.proof.clone(),
        })
    }
}

/// A positional Merkle tree over listing leaves, as `Listings.rootOf` climbs it: each pair hashed left then right, a
/// level's odd last node paired with zero. Returns the root and each leaf's proof, siblings from the leaf up.
pub fn positional(leaves: &[FixedBytes<32>]) -> (FixedBytes<32>, Vec<Vec<FixedBytes<32>>>) {
    let mut proofs: Vec<Vec<FixedBytes<32>>> = vec![Vec::new(); leaves.len()];
    if leaves.is_empty() {
        return (FixedBytes::ZERO, proofs);
    }
    let mut level: Vec<FixedBytes<32>> = leaves.to_vec();
    let mut at: Vec<usize> = (0..leaves.len()).collect();
    while level.len() > 1 {
        for (i, a) in at.iter_mut().enumerate() {
            let sib = *a ^ 1;
            proofs[i].push(level.get(sib).copied().unwrap_or(FixedBytes::ZERO));
            *a /= 2;
        }
        level = level.chunks(2).map(|c| keccak256([c[0].as_slice(), c.get(1).unwrap_or(&FixedBytes::ZERO).as_slice()].concat())).collect();
    }
    (level[0], proofs)
}

/// Whether `proof` climbs from `leaf` at `index` to `root` in a positional tree, as `Listings` checks it: at most
/// `MAX_DEPTH` levels, and an index no deeper than the proof, so one leaf can't be shown at two places.
pub fn climbs(root: FixedBytes<32>, leaf: FixedBytes<32>, index: u64, proof: &[FixedBytes<32>]) -> bool {
    if proof.len() > MAX_DEPTH || (proof.len() < 64 && index >> proof.len() != 0) {
        return false;
    }
    let mut i = index;
    let up = proof.iter().fold(leaf, |h, s| {
        let next = if i & 1 == 0 { keccak256([h.as_slice(), s.as_slice()].concat()) } else { keccak256([s.as_slice(), h.as_slice()].concat()) };
        i >>= 1;
        next
    });
    up == root
}

/// A listing this node read and checked against the chain.
#[derive(Clone, Debug)]
pub struct Verified {
    pub proven: Proven,
    /// The contributor's wallet: the key that signed, the identity's owner and, once a claim has shown a listing of
    /// the body, the entry's contributor.
    pub contributor: Address,
    /// What a use pays, in USDC: the contributor's fee on the chain, never under the price the listing lists.
    pub fee: f64,
    /// The same, in units of Settlement's USDC: what a voucher or line paying it is checked against.
    pub fee_units: alloy::primitives::U256,
    /// The block its root was first posted in: what orders copies of one body (R2.18).
    #[allow(dead_code)]
    pub root_block: u64,
    /// Whether a claim has shown a listing of the body yet: until one has, the chain holds no entry for it, and the
    /// first claim of a line on it carries this listing (`Listings.showAndClaim`).
    pub credited: bool,
}

impl Verified {
    /// The entry its body is paid under.
    pub fn entry(&self) -> FixedBytes<32> {
        self.proven.listing.entry()
    }
}

/// The wallet whose key speaks for an identity: on a chain with an ERC-8004 registry the identity's owner there; on a
/// devnet with none, the identity is the wallet itself.
pub async fn identity_key(chain: &chain::Chain, agent_id: &str) -> Result<Address, String> {
    match erc8004::registry_of(chain) {
        Some(net) => erc8004::owner_of(net.identity, agent_id).await,
        None => agent_id.parse().map_err(|_| format!("{agent_id} isn't a wallet address")),
    }
}

/// The identity this node lists under: its ERC-8004 `agentId` where the chain has a registry (registering it the first
/// time), else its wallet.
pub async fn own_identity(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str) -> Result<String, String> {
    match erc8004::registry_of(chain) {
        Some(_) => Ok(erc8004::ensure(chain, keys, name).await?.agent_id),
        None => Ok(format!("{:#x}", chain::owner_address(keys)?)),
    }
}

/// Who a node lists as, and the key it signs with (R2.14, spec §76.2 item 1): the owner's wallet's identity, signed by an
/// agent key of this node's that the wallet granted and that is live, when the node holds one, so every node under one
/// wallet lists, serves and earns under the wallet's one identity; else the node's own identity, signed by its own key.
pub struct Lister {
    pub agent_id: String,
    /// The wallet the identity's entries are credited to.
    pub wallet: Address,
    pub key: PrivateKeySigner,
}

pub async fn lister(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str) -> Result<Lister, String> {
    if let Some((w, index)) = granted(chain, keys).await? {
        let agent_id = match erc8004::registry_of(chain) {
            Some(_) => erc8004::identity_of(chain, w).await?,
            None => Some(format!("{w:#x}")),
        };
        // A wallet that holds no identity yet: the node lists under its own.
        if let Some(agent_id) = agent_id {
            return Ok(Lister { agent_id, wallet: w, key: chain::agent_signer(keys, index)? });
        }
    }
    let key = chain::owner_signer(keys)?;
    Ok(Lister { agent_id: own_identity(chain, keys, name).await?, wallet: key.address(), key })
}

/// The owner's wallet and the index of this node's agent key it granted, live, when there is one (`owner_nodes`). Only
/// the wallet the owner confirmed (`link::confirmed`): what is listed under a wallet earns for it, and neither the link
/// file nor `agents.json` is more than this user's other programs can write.
async fn granted(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<(Address, u32)>, String> {
    let Some(w) = crate::link::confirmed(keys) else { return Ok(None) };
    for a in crate::agents::list().into_iter().filter(|a| !a.revoked) {
        let Ok(k) = a.address.parse::<Address>() else { continue };
        if a.pays_from() != Some(w) {
            continue;
        }
        if chain::grant_of(chain, w, k).await?.is_some_and(|(_, e)| e == 0 || e > store::now()) {
            return Ok(Some((w, a.index)));
        }
    }
    Ok(None)
}

/// Who can write a route's entry on the chain, read from the entry as the chain has it: `(contributor, live)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EntryStep {
    /// Nothing to write: the chain already has it so, or holds no entry yet (R2.18).
    Nothing,
    /// This node's own key writes it.
    Node,
    /// The contract takes it from that wallet alone, and the node holds no key of a linked wallet: the owner sends it.
    Wallet(Address),
    /// The entry is another contributor's: nothing of this node's can write it.
    Theirs,
}

/// What it takes for an entry on the chain to read `live`, when this node's key is `me` and it lists under `wallet`.
pub fn entry_step(on_chain: Option<(Address, bool)>, live: bool, me: Address, wallet: Address) -> EntryStep {
    match on_chain {
        None => EntryStep::Nothing,
        Some((by, _)) if by != me && by != wallet => EntryStep::Theirs,
        Some((_, now)) if now == live => EntryStep::Nothing,
        Some((by, _)) if by == me => EntryStep::Node,
        Some((by, _)) => EntryStep::Wallet(by),
    }
}

/// What a pass does about a route whose mark and chain entry disagree (`local_live` against `on_chain`), so the two can't
/// stay apart: a crash between a chain write and the record leaves them so, and a payer's claim shows a listing the owner
/// delisted before any claim had credited it, live again (`Listings.showAndClaim`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mend {
    Nothing,
    /// The owner delisted it and the chain shows it live: delist it again. A wallet's entry is left to the wallet.
    Delist,
    /// The chain took it out of the live set: the route stops reading as listed.
    MarkDelisted,
    /// The credit moved to another contributor's earlier listing (`Listings.Credited`), so a use of the entry pays them
    /// and this node's lines for it are refused: the route stops reading as listed, and the owner is told who holds it.
    Moved(Address),
}

pub fn mend(local_live: bool, on_chain: Option<(Address, bool)>, me: Address, wallet: Address) -> Mend {
    match on_chain {
        Some((by, true)) if !local_live && by == me => Mend::Delist,
        Some((by, false)) if local_live && (by == me || by == wallet) => Mend::MarkDelisted,
        Some((by, true)) if local_live && by != me && by != wallet => Mend::Moved(by),
        _ => Mend::Nothing,
    }
}

/// The wallet this node's listings are credited to (`lister`): the owner's wallet when the node lists under it, else
/// its own. Registers nothing.
pub async fn lister_wallet(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Result<Address, String> {
    if let Some((w, _)) = granted(chain, keys).await? {
        if erc8004::registry_of(chain).is_none() || erc8004::identity_of(chain, w).await?.is_some() {
            return Ok(w);
        }
    }
    chain::owner_address(keys)
}

/// Checks a listing read from another node, or this node's own (R2.15): its signature is its contributor identity's
/// key and its leaf is at its place under a posted root. The chain need hold no entry for it: a listing is learned on
/// chain only at its first claim (R2.18), so a listing no claim has shown yet is good, and unclaimed. When the chain
/// holds the body's entry, it must be credited to this listing's contributor, live and for the site it names: a reader
/// holds to the chain's credit, the earliest listing shown, and a listing that is really earlier moves it by [`contest`].
pub async fn verify(chain: &chain::Chain, p: &Proven) -> Result<Verified, String> {
    let d = chain.deployed()?;
    let domain = chain::domain(&d);
    let key = identity_key(chain, &p.listing.agent_id).await?;
    let signer = p.listing.signer(&domain)?;
    let contributor = key;
    let entry = chain::entry_by_hash(chain, p.listing.entry()).await?;
    // The identity's wallet signed it, or a key the wallet granted (R2.14). The grant must be authorised, unexpired
    // and unrevoked when the listing's first claim shows it (spec §76.2 item 1): the chain judged that when it credited
    // the entry, so a listing already credited to this contributor stands on any key the wallet ever granted, and only
    // a listing no claim has shown yet needs a grant live now, which its first claim will need.
    if signer != key {
        let credited = entry.as_ref().is_some_and(|(by, _)| *by == contributor);
        let grant = chain::agent_terms(chain, key, signer).await?.map(|(_, expiry, revoked, _)| (expiry, revoked));
        if !signer_grant_stands(credited, grant, store::now()) {
            return Err("the listing isn't signed by its contributor's key or a key its wallet granted".into());
        }
    }
    p.check(&domain, signer)?;
    let root_block = chain::root_block(chain, p.root).await?;
    if root_block == 0 {
        return Err("the listing is in no posted root".into());
    }
    let credited = match entry {
        None => false,
        Some((by, entry)) => {
            if by != contributor {
                return Err("the body's entry is credited to another contributor's listing".into());
            }
            if !entry.live {
                return Err("the entry is delisted".into());
            }
            let site = if p.listing.is_skill() { FixedBytes::ZERO } else { chain::domain_hash(&p.listing.site) };
            if entry.domain_hash != site {
                return Err("the entry is for another site".into());
            }
            true
        }
    };
    if !credited {
        sut_reachable!("a listing no claim has shown yet was read and kept", &serde_json::json!({ "content": p.listing.content_id }));
    }
    let (fee, fee_units) = price(chain, contributor, &p.listing).await?;
    Ok(Verified { proven: p.clone(), contributor, fee, fee_units, root_block, credited })
}

/// Whether an agent key's grant lets a listing it signed stand (R2.14, spec §76.2 item 1), given whether the chain
/// already credits the listing's entry to the granting wallet and the grant as the chain holds it (expiry in unix
/// seconds, 0 for none, and whether revoked; `None` for a key the wallet never granted). The grant must be live when
/// the listing's first claim shows it: once credited, the chain judged that, so a later expiry or revocation never
/// takes the listing away; before then, only a grant live at `now` stands, since only it will pass that first claim.
fn signer_grant_stands(credited: bool, grant: Option<(u64, bool)>, now: u64) -> bool {
    match grant {
        None => false,
        Some(_) if credited => true,
        Some((expiry, revoked)) => !revoked && (expiry == 0 || expiry > now),
    }
}

/// What a use of `listing` by `contributor` pays: the contributor's fee on the chain (`feeOf`), never under the price
/// the listing lists (R6.29). A wallet that lists with no gas never set a fee, so its listed price is the price; one
/// that lowers its fee below the listed price still lists that price, and a use at it is a check.
pub async fn price(chain: &chain::Chain, contributor: Address, listing: &SignedListing) -> Result<(f64, alloy::primitives::U256), String> {
    let d = chain.deployed()?;
    let fee = chain::fee_of_wallet(chain, contributor).await?;
    let units = fee.max(listing.terms.price.units().unwrap_or_default());
    Ok((d.usdc_f(units), units))
}

// ---- this node's own listings ----

/// One listing this node signed, with the root it was posted under once it is.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kept {
    pub listing: SignedListing,
    pub leaf: FixedBytes<32>,
    #[serde(default)]
    pub root: Option<FixedBytes<32>>,
}

/// A root this node posted, with its leaf list.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Posted {
    pub root: FixedBytes<32>,
    pub leaves: Vec<FixedBytes<32>>,
    pub block: u64,
    pub tx: String,
}

/// This node's listings and the roots it posted for them, for one deployment of Settlement.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Book {
    pub listings: Vec<Kept>,
    pub roots: Vec<Posted>,
}

/// Listings are signed under one deployment's domain, so each deployment has its own book: a devnet made afresh, or
/// another network, starts with none.
fn book_path(d: &chain::Deployment) -> std::path::PathBuf {
    store::home().join(format!("listings-{}-{:#x}.json", d.chain_id, d.settlement))
}

/// Held while the book is read and written back.
static BOOK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The bodies this node lists under any deployment it keeps a book for. Bodies live in one store per home whatever the
/// chain, so a node moved to another network still serves, and still pins, what it lists on the one it left.
pub fn listed_bodies() -> std::collections::HashSet<String> {
    let Ok(files) = std::fs::read_dir(store::home()) else { return Default::default() };
    files
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("listings-"))
        .flat_map(|f| store::read_json::<Book>(&f.path(), &unbrowse_files::LISTINGS).listings)
        .map(|k| k.listing.content_id)
        .collect()
}

pub fn load_book(chain: &chain::Chain) -> Book {
    chain.deployed().map(|d| store::read_json(&book_path(&d), &unbrowse_files::LISTINGS)).unwrap_or_default()
}

/// Writes `book` as this node's for the chain's deployment, as `publish` leaves it: a test that needs listings of the
/// node's own without posting them.
#[cfg(test)]
pub(crate) fn keep_book(chain: &chain::Chain, book: &Book) {
    store::write_json(&book_path(&chain.deployed().unwrap()), &unbrowse_files::LISTINGS, book).unwrap();
}

impl Book {
    /// The version a listing of `content_id` for `route_id` takes, and the one it supersedes: the next after this
    /// node's latest for the route, or `None` when the latest already lists that very body.
    pub fn next_version(&self, route_id: &str, content_id: &str) -> Option<(u64, Option<String>)> {
        match self.latest(route_id) {
            Some(k) if k.listing.content_id == content_id => None,
            Some(k) => Some((k.listing.version + 1, Some(k.listing.content_id.clone()))),
            None => Some((1, None)),
        }
    }

    /// The newest version this node signed for a route.
    pub fn latest(&self, route_id: &str) -> Option<&Kept> {
        self.listings.iter().filter(|k| k.listing.route_id == route_id).max_by_key(|k| k.listing.version)
    }

    /// The newest version of each route, once its root is posted: what the node serves.
    pub fn current(&self) -> Vec<Proven> {
        let mut routes: Vec<&str> = self.listings.iter().map(|k| k.listing.route_id.as_str()).collect();
        routes.sort();
        routes.dedup();
        routes.into_iter().filter_map(|r| self.proven(self.latest(r)?)).collect()
    }

    /// A kept listing with its place and proof, from its root's leaf list.
    pub fn proven(&self, k: &Kept) -> Option<Proven> {
        let root = k.root?;
        let posted = self.roots.iter().find(|p| p.root == root)?;
        let at = posted.leaves.iter().position(|l| *l == k.leaf)?;
        let (r, proofs) = positional(&posted.leaves);
        (r == root).then(|| Proven { listing: k.listing.clone(), leaf: k.leaf, root, index: at as u64, proof: proofs[at].clone() })
    }

    /// The newest listing of this node's own of the body `entry` is paid under, once its root is posted.
    /// Whether this deployment's book holds a listing of `entry`, proven under a root yet or not.
    pub fn holds(&self, entry: FixedBytes<32>) -> bool {
        self.listings.iter().any(|k| k.listing.entry() == entry)
    }

    pub fn of_entry(&self, entry: FixedBytes<32>) -> Option<Proven> {
        self.listings.iter().filter(|k| k.listing.entry() == entry).filter_map(|k| self.proven(k)).max_by_key(|p| p.listing.version)
    }
}

/// Whether a listing of this node's at `mine`, in the chain's order (its root's block, its leaf's place in that root),
/// should take its body's credit from `by`, credited at `credited` (R2.18): nothing else's credit is this node's to move.
pub(crate) fn contests(by: Address, me: Address, mine: (u64, u64), credited: (u64, u64)) -> bool {
    by != Address::ZERO && by != me && mine < credited
}

/// Takes back the credit of every body of this node's that the chain credits to a later listing, a copy someone showed
/// first (R2.18, `Listings.correctCredit`). A copy paid for a window of `CREDIT_FINAL_EPOCHS` becomes final, and readers
/// hold to the chain's credit, so nothing but this brings the original back. The moves it made.
pub async fn contest(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Result<u32, String> {
    let mut moved = 0;
    for p in load_book(chain).current() {
        let (by, block, leaf) = chain::place_of(chain, p.listing.entry()).await?;
        let me = identity_key(chain, &p.listing.agent_id).await?;
        let mine = (chain::root_block(chain, p.root).await?, p.index);
        if contests(by, me, mine, (block, leaf)) && chain::correct_credit(chain, keys, &p).await?.is_some() {
            moved += 1;
        }
    }
    Ok(moved)
}

// ---- listings this node read from others, kept for the claims that first show them ----

/// The listings this node fetched bodies under, by entry, for one deployment: a payer's first claim of a line on an
/// entry no claim has credited yet carries the listing (`Listings.showAndClaim`, R2.18), and a payer holds the proof
/// of the listing it paid under (spec §76 item 2).
fn known_path(d: &chain::Deployment) -> std::path::PathBuf {
    store::home().join(format!("known-listings-{}-{:#x}.json", d.chain_id, d.settlement))
}

static KNOWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Keeps a listing this node read and checked, the newest version of its contributor's listing of its route: listings
/// of one body are one entry and only accumulate (R2.16), so each is kept beside the others of its entry.
pub fn remember(chain: &chain::Chain, p: &Proven) {
    let Ok(d) = chain.deployed() else { return };
    let _one = KNOWN.locked();
    let path = known_path(&d);
    let mut all: std::collections::BTreeMap<String, Proven> = store::read_json(&path, &unbrowse_files::KNOWN_LISTINGS);
    let key = format!("{:#x}/{}/{}", p.listing.entry(), p.listing.agent_id, p.listing.route_id);
    if all.get(&key).is_none_or(|k| k.listing.version <= p.listing.version) {
        all.insert(key, p.clone());
        let _ = store::write_json(&path, &unbrowse_files::KNOWN_LISTINGS, &all);
    }
}

/// An entry of route `key` (`chain::route_key`) whose signed listing this node read and kept, the newest version: what
/// a verifier checks a route it stakes on through, once the listings it read this run are gone (a restart). Every
/// entry is a body's (`Listings.entryIdOf`), so the route key itself names none.
pub fn known_entry_on(d: &chain::Deployment, key: FixedBytes<32>) -> Option<FixedBytes<32>> {
    let all: std::collections::BTreeMap<String, Proven> = store::read_json(&known_path(d), &unbrowse_files::KNOWN_LISTINGS);
    all.values().filter(|p| chain::route_key(&p.listing.route_id).ok() == Some(key)).max_by_key(|p| p.listing.version).map(|p| p.listing.entry())
}

/// The signed listing this node holds for `entry`: its own newest listing of the body, else one it read and kept.
pub fn held_listing(chain: &chain::Chain, entry: FixedBytes<32>) -> Option<Proven> {
    held_listing_at(&chain.deployed().ok()?, entry)
}

/// The site and words of every entry this node holds a listing of, read as `held_listing_at` reads one entry: its own
/// newest listing of the body, else the newest it read and kept.
pub fn held_names(d: &chain::Deployment) -> std::collections::HashMap<FixedBytes<32>, (String, String)> {
    let known: std::collections::BTreeMap<String, Proven> = store::read_json(&known_path(d), &unbrowse_files::KNOWN_LISTINGS);
    let book: Book = store::read_json(&book_path(d), &unbrowse_files::LISTINGS);
    let mut read: Vec<SignedListing> = known.into_values().map(|p| p.listing).collect();
    read.sort_by_key(|l| l.version);
    let mut own: Vec<SignedListing> = book.listings.into_iter().map(|k| k.listing).collect();
    own.sort_by_key(|l| l.version);
    read.into_iter().chain(own).map(|l| (l.entry(), (l.site, l.terms.description))).collect()
}

/// Every listing of `entry` this node read and kept, whoever's.
pub fn known_of(d: &chain::Deployment, entry: FixedBytes<32>) -> Vec<Proven> {
    let all: std::collections::BTreeMap<String, Proven> = store::read_json(&known_path(d), &unbrowse_files::KNOWN_LISTINGS);
    all.into_values().filter(|p| p.listing.entry() == entry).collect()
}

/// `held_listing`, for the deployment `d`.
pub fn held_listing_at(d: &chain::Deployment, entry: FixedBytes<32>) -> Option<Proven> {
    let book: Book = store::read_json(&book_path(d), &unbrowse_files::LISTINGS);
    book.of_entry(entry).or_else(|| {
        let all: std::collections::BTreeMap<String, Proven> = store::read_json(&known_path(d), &unbrowse_files::KNOWN_LISTINGS);
        all.into_values().filter(|p| p.listing.entry() == entry).max_by_key(|p| p.listing.version)
    })
}

/// Signs a listing of `recipe` for `route_id` (a new version when the route's body changed, R2.6) and keeps its body to
/// serve, writing nothing to the chain for it (R2.15). A root holding it is posted before anything spreads it: by this
/// node (R2.19), or, when it sends its leaves to the reserve's poster (`reserve::endpoint`), by the poster at its next
/// root (R2.20), and until then the listing waits, unspread. Listing the same body again changes nothing. Returns the
/// listing as it now spreads, or `None` while it waits for the reserve's root. `fee` prices it when the wallet has set
/// no fee on the chain, as a wallet that lists with no gas hasn't.
pub async fn publish(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str, route_id: &str, description: &str, recipe: &Recipe, fee: f64) -> Result<Option<Proven>, String> {
    publish_as(chain, keys, name, route_id, description, recipe, fee, false).await
}

/// `publish`, for a route its owner delisted and lists again: even the same body takes a new version. A node that
/// heard the withdrawal holds the version withdrawn, and only a later one tells it the listing is back (R2.16).
pub async fn republish(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str, route_id: &str, description: &str, recipe: &Recipe, fee: f64) -> Result<Option<Proven>, String> {
    publish_as(chain, keys, name, route_id, description, recipe, fee, true).await
}

/// The version a listing of `content_id` on `terms` takes for `route_id`, and the one it supersedes, or `None` when
/// the latest already says all of it. `again` is a listing withdrawn and now put back.
fn next_listing(book: &Book, route_id: &str, content_id: &str, terms: &Terms, again: bool) -> Option<(u64, Option<String>)> {
    book.next_version(route_id, content_id).or_else(|| {
        let k = book.latest(route_id)?;
        // The same body on terms that changed (a listing from before listed no price) is listed again as a new version.
        (again || k.listing.terms != *terms).then(|| (k.listing.version + 1, Some(k.listing.content_id.clone())))
    })
}

#[allow(clippy::too_many_arguments)] // Two callers, each `publish`'s own arguments and whether it lists again.
async fn publish_as(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str, route_id: &str, description: &str, recipe: &Recipe, fee: f64, again: bool) -> Result<Option<Proven>, String> {
    let d = chain.deployed()?;
    let domain = chain::domain(&d);
    let bytes = recipe::canonical(recipe);
    let content_id = recipe::save_body(&bytes)?;
    // A recipe calls a site, so it lists as a route, naming its site, never as a skill (a listing with no site): a
    // skill that calls a site is fraud (R6.15 (c), spec §76.2 item 7).
    if recipe.site.trim().is_empty() {
        return Err("a recipe calls a site, so it lists as a route naming that site, never as a skill".into());
    }
    let who = lister(chain, keys, name).await?;
    let agent_id = who.agent_id.clone();
    // The listed price: the least a use pays and what a check is held to (R6.29). The fee on the chain when the wallet
    // set one, else `fee`: a wallet that sends no transaction prices its routes in its listings alone.
    let on_chain = d.usdc_f(chain::fee_of_wallet(chain, who.wallet).await?);
    let fee = if on_chain > 0.0 { on_chain } else { fee };
    let price = if fee > 0.0 { Price::listed(d.fee_units(fee)) } else { Price::default() };
    let terms = Terms { description: description.into(), response: bounded_shape(recipe.response.clone()), price };
    let _held = BOOK.lock().await;
    let mut book: Book = store::read_json_strict(&book_path(&d), &unbrowse_files::LISTINGS)?;
    if let Some((version, supersedes)) = next_listing(&book, route_id, &content_id, &terms, again) {
        let listing = SignedListing {
            route_id: route_id.into(),
            site: recipe.site.clone(),
            content_id,
            agent_id,
            version,
            supersedes,
            terms,
            sig: String::new(),
        }
        .signed(&who.key, &domain)?;
        let leaf = listing.leaf(&domain);
        book.listings.push(Kept { listing, leaf, root: None });
        store::write_json(&book_path(&d), &unbrowse_files::LISTINGS, &book)?;
    }
    post_pending(chain, keys, &mut book).await?;
    store::write_json(&book_path(&d), &unbrowse_files::LISTINGS, &book)?;
    let latest = book.latest(route_id).ok_or("the listing wasn't kept")?;
    Ok(book.proven(latest))
}

/// Puts every listing not yet under a posted root under one: sends their leaves to the reserve's poster when this node
/// uses it, and takes any root it has posted holding them; else posts one root over them itself and records it with its
/// leaf list. A post that failed before is made again here, with whatever was signed since.
async fn post_pending(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), book: &mut Book) -> Result<(), String> {
    let leaves: Vec<FixedBytes<32>> = book.listings.iter().filter(|k| k.root.is_none()).map(|k| k.leaf).collect();
    if leaves.is_empty() {
        return Ok(());
    }
    if let Some(at) = crate::reserve::endpoint() {
        crate::reserve::send(chain, keys, &at, &leaves).await?;
        adopt(chain, book, &crate::reserve::fetch_roots(&at, 0).await?).await;
        return Ok(());
    }
    let (root, _) = positional(&leaves);
    let (tx, block) = chain::post_root(chain, keys, root).await?;
    for k in book.listings.iter_mut().filter(|k| k.root.is_none()) {
        k.root = Some(root);
    }
    book.roots.push(Posted { root, leaves, block, tx });
    Ok(())
}

/// Takes, from `roots` someone else posted, each one holding a listing of the book's that has no root yet: its leaf
/// list makes the root it names, and the chain has it posted. Returns the listings it put under a root.
async fn adopt(chain: &chain::Chain, book: &mut Book, roots: &[Posted]) -> Vec<FixedBytes<32>> {
    let mut placed = Vec::new();
    for r in roots {
        if !book.listings.iter().any(|k| k.root.is_none() && r.leaves.contains(&k.leaf)) || positional(&r.leaves).0 != r.root {
            continue;
        }
        let Ok(block) = chain::root_block(chain, r.root).await else { continue };
        if block == 0 {
            continue;
        }
        for k in book.listings.iter_mut().filter(|k| k.root.is_none() && r.leaves.contains(&k.leaf)) {
            k.root = Some(r.root);
            placed.push(k.leaf);
        }
        if !book.roots.iter().any(|p| p.root == r.root) {
            book.roots.push(Posted { root: r.root, leaves: r.leaves.clone(), block, tx: r.tx.clone() });
        }
    }
    placed
}

/// The roots that now hold this node's listings waiting for one: each such listing is recorded under its root and
/// returned, ready to spread (`reserve::tick`). A listing can outlive its poster: sent to one that has since gone, it
/// would wait for good, shown as listed and spread by no one. With no poster left the node posts its own root
/// (`post_pending`), as it would have from the start (R2.19).
pub async fn adopt_reserve_roots(chain: &chain::Chain, keys: &(dyn KeyStore + Sync)) -> Result<Vec<Proven>, String> {
    let Ok(d) = chain.deployed() else { return Ok(vec![]) };
    let _held = BOOK.lock().await;
    let mut book: Book = store::read_json_strict(&book_path(&d), &unbrowse_files::LISTINGS)?;
    let waiting: Vec<FixedBytes<32>> = book.listings.iter().filter(|k| k.root.is_none()).map(|k| k.leaf).collect();
    if waiting.is_empty() {
        return Ok(vec![]);
    }
    let Some(at) = crate::reserve::endpoint() else {
        post_pending(chain, keys, &mut book).await?;
        store::write_json(&book_path(&d), &unbrowse_files::LISTINGS, &book)?;
        return Ok(book.listings.iter().filter(|k| waiting.contains(&k.leaf)).filter_map(|k| book.proven(k)).collect());
    };
    // A leaf the poster lost (a restart before it posted) is sent again: the poster takes each once.
    crate::reserve::send(chain, keys, &at, &waiting).await?;
    let placed = adopt(chain, &mut book, &crate::reserve::fetch_roots(&at, 0).await?).await;
    store::write_json(&book_path(&d), &unbrowse_files::LISTINGS, &book)?;
    Ok(book.listings.iter().filter(|k| placed.contains(&k.leaf)).filter_map(|k| book.proven(k)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node moves a credit only off someone else, and only from a listing the chain orders first (R2.18).
    #[test]
    fn a_node_contests_only_a_later_listing_of_someone_else() {
        let (me, them) = (Address::repeat_byte(1), Address::repeat_byte(2));
        assert!(contests(them, me, (10, 4), (11, 0)), "an earlier root");
        assert!(contests(them, me, (10, 1), (10, 2)), "one root, an earlier leaf");
        assert!(!contests(them, me, (10, 2), (10, 2)), "the same place");
        assert!(!contests(them, me, (11, 0), (10, 9)), "a later root: this listing is the copy");
        assert!(!contests(me, me, (10, 0), (11, 0)), "its own credit");
        assert!(!contests(Address::ZERO, me, (10, 0), (0, 0)), "no credit yet: its first claim credits it");
    }

    fn wallets() -> (Address, Address, Address) {
        (Address::repeat_byte(1), Address::repeat_byte(2), Address::repeat_byte(3))
    }

    /// A delist or a relist goes to whoever the chain takes it from, and never reads as done by a key the chain refuses.
    #[test]
    fn an_entry_is_written_by_the_key_the_chain_takes_it_from() {
        let (me, wallet, other) = wallets();
        assert_eq!(entry_step(Some((me, true)), false, me, wallet), EntryStep::Node);
        assert_eq!(entry_step(Some((wallet, true)), false, me, wallet), EntryStep::Wallet(wallet), "a wallet's entry stays live until the wallet says");
        assert_eq!(entry_step(Some((me, false)), true, me, wallet), EntryStep::Node);
        assert_eq!(entry_step(Some((wallet, false)), true, me, wallet), EntryStep::Wallet(wallet));
        assert_eq!(entry_step(Some((other, false)), true, me, wallet), EntryStep::Theirs);
        assert_eq!(entry_step(Some((wallet, false)), false, me, wallet), EntryStep::Nothing, "already so");
        assert_eq!(entry_step(None, false, me, wallet), EntryStep::Nothing, "no claim credited it yet");
    }

    /// The owner's delist stands when a claim brings the entry back, and a record never reads listed past what the chain
    /// says of this node's own entry.
    #[test]
    fn a_routes_mark_and_its_entry_are_brought_back_together() {
        let (me, wallet, other) = wallets();
        assert_eq!(mend(false, Some((me, true)), me, wallet), Mend::Delist, "shown live by a claim after the owner delisted it");
        assert_eq!(mend(false, Some((wallet, true)), me, wallet), Mend::Nothing, "the node can't send a wallet's");
        assert_eq!(mend(true, Some((me, false)), me, wallet), Mend::MarkDelisted);
        assert_eq!(mend(true, Some((wallet, false)), me, wallet), Mend::MarkDelisted);
        assert_eq!(mend(true, Some((other, false)), me, wallet), Mend::Nothing);
        assert_eq!(mend(true, Some((other, true)), me, wallet), Mend::Moved(other), "an earlier listing took the credit");
        assert_eq!(mend(false, Some((other, true)), me, wallet), Mend::Nothing, "already reads as not listed");
        assert_eq!(mend(true, Some((me, true)), me, wallet), Mend::Nothing);
        assert_eq!(mend(true, None, me, wallet), Mend::Nothing, "no claim credited it yet");
    }

    /// An agent key's grant is judged live at the listing's first claim (R2.14): a credited listing keeps standing when
    /// its signer's grant later expires or is revoked; an unclaimed one needs the grant live now; a key the wallet never
    /// granted never stands.
    #[test]
    fn a_grant_is_judged_live_at_the_first_claim_not_at_every_read() {
        let now = 1_000;
        assert!(signer_grant_stands(true, Some((500, false)), now), "credited, since expired");
        assert!(signer_grant_stands(true, Some((0, true)), now), "credited, since revoked");
        assert!(!signer_grant_stands(false, Some((500, false)), now), "unclaimed, expired");
        assert!(!signer_grant_stands(false, Some((0, true)), now), "unclaimed, revoked");
        assert!(signer_grant_stands(false, Some((2_000, false)), now) && signer_grant_stands(false, Some((0, false)), now), "unclaimed, live");
        assert!(!signer_grant_stands(true, None, now) && !signer_grant_stands(false, None, now), "never granted");
    }

    /// A body listed again after its withdrawal takes a new version: a node that heard the withdrawal reads a later
    /// one as the listing put back, and the same version as the listing it already took back (R2.16).
    #[test]
    fn a_listing_put_back_takes_a_new_version_of_the_same_body() {
        let terms = Terms { description: "search".into(), response: None, price: Price::default() };
        let listing = SignedListing { route_id: "r1".into(), site: "shop.example".into(), content_id: "sha256:ab".into(), agent_id: "7".into(), version: 2, supersedes: None, terms: terms.clone(), sig: String::new() };
        let book = Book { listings: vec![Kept { listing, leaf: FixedBytes::ZERO, root: None }], ..Book::default() };
        assert_eq!(next_listing(&book, "r1", "sha256:ab", &terms, false), None, "listing it again changes nothing");
        assert_eq!(next_listing(&book, "r1", "sha256:ab", &terms, true), Some((3, Some("sha256:ab".into()))));
    }

    /// A withdrawal recovers to the key that signed it, and only for the entry, body and time it names.
    #[test]
    fn a_withdrawal_recovers_to_its_signer_only_for_what_it_names() {
        let key = PrivateKeySigner::random();
        let domain = chain::domain(&chain::Deployment::default());
        let (entry, other) = (FixedBytes::<32>::repeat_byte(1), FixedBytes::<32>::repeat_byte(2));
        let sig = sign_withdrawal(&key, &domain, entry, "sha256:aa", 100).unwrap();
        assert_eq!(withdrawal_signer(&sig, &domain, entry, "sha256:aa", 100), Ok(key.address()));
        for (e, c, at) in [(other, "sha256:aa", 100), (entry, "sha256:bb", 100), (entry, "sha256:aa", 101)] {
            assert_ne!(withdrawal_signer(&sig, &domain, e, c, at).ok(), Some(key.address()), "{e} {c} {at}");
        }
        assert!(withdrawal_signer("0xzz", &domain, entry, "sha256:aa", 100).is_err());
    }

    fn domain(chain_id: u64, settlement: Address) -> Eip712Domain {
        chain::domain(&chain::Deployment { chain_id, settlement, ..Default::default() })
    }

    fn listing(version: u64) -> SignedListing {
        SignedListing {
            route_id: "a1b2c3".into(),
            site: "shop.example".into(),
            content_id: format!("sha256:{}", "ab".repeat(32)),
            agent_id: "42".into(),
            version,
            supersedes: None,
            terms: Terms { description: "Search the shop".into(), response: Some(serde_json::json!({ "items": [{ "id": "number" }] })), price: Price::default() },
            sig: String::new(),
        }
    }

    fn proven_alone(l: SignedListing, d: &Eip712Domain) -> Proven {
        let leaf = l.leaf(d);
        Proven { listing: l, leaf, root: leaf, index: 0, proof: vec![] }
    }

    /// A verifier checks a route it stakes on through an entry of it whose listing this node read and kept: the newest
    /// version's, found again after a restart, and none for a route it read nothing of (the route key names no entry,
    /// since every entry is a body's).
    #[test]
    fn a_kept_listing_names_the_entry_a_staked_route_is_checked_through() {
        let home = store::scratch_home("known-entry");
        let dep = chain::Deployment { chain_id: 31337, settlement: Address::repeat_byte(0x11), ..Default::default() };
        let d = chain::domain(&dep);
        let key = PrivateKeySigner::random();
        let route = chain::route_key("a1b2c3").unwrap();
        assert_eq!(known_entry_on(&dep, route), None, "nothing read yet");
        let mut all = std::collections::BTreeMap::new();
        for (v, body) in [(1u64, "ab"), (2, "cd")] {
            let mut l = listing(v);
            l.content_id = format!("sha256:{}", body.repeat(32));
            let p = proven_alone(l.signed(&key, &d).unwrap(), &d);
            all.insert(format!("{:#x}", p.listing.entry()), p);
        }
        let mut other = listing(1);
        other.route_id = "ffeedd".into();
        other.content_id = format!("sha256:{}", "ef".repeat(32));
        let other = proven_alone(other.signed(&key, &d).unwrap(), &d);
        all.insert(format!("{:#x}", other.listing.entry()), other.clone());
        store::write_json(&known_path(&dep), &unbrowse_files::KNOWN_LISTINGS, &all).unwrap();
        let newest = chain::content_entry_id(&format!("sha256:{}", "cd".repeat(32)));
        assert_eq!(known_entry_on(&dep, route), Some(newest), "the newest version's body");
        assert_ne!(known_entry_on(&dep, route), Some(route));
        assert_eq!(known_entry_on(&dep, chain::route_key("ffeedd").unwrap()), Some(other.listing.entry()));
        assert_eq!(known_entry_on(&dep, chain::route_key("000000").unwrap()), None);
        let _ = std::fs::remove_dir_all(home);
    }

    /// A signed listing checks against its contributor's key; changing any field it carries, or checking it on another
    /// chain or deployment, fails.
    #[test]
    fn a_listing_with_any_field_changed_fails_its_signature() {
        let key = PrivateKeySigner::random();
        let d = domain(5042002, Address::repeat_byte(0x11));
        let signed = listing(1).signed(&key, &d).unwrap();
        assert_eq!(signed.signer(&d).unwrap(), key.address());
        assert_eq!(proven_alone(signed.clone(), &d).check(&d, key.address()).unwrap(), key.address());
        let changes: Vec<Box<dyn Fn(&mut SignedListing)>> = vec![
            Box::new(|l| l.route_id.push('x')),
            Box::new(|l| l.site = "other.example".into()),
            Box::new(|l| l.content_id = format!("sha256:{}", "cd".repeat(32))),
            Box::new(|l| l.agent_id = "43".into()),
            Box::new(|l| l.version = 2),
            Box::new(|l| l.supersedes = Some("sha256:00".into())),
            Box::new(|l| l.terms.description.push('!')),
            Box::new(|l| l.terms.response = None),
            Box::new(|l| l.terms.price.currency = "UNB".into()),
        ];
        for change in changes {
            let mut l = signed.clone();
            change(&mut l);
            assert_ne!(l.signer(&d).ok(), Some(key.address()));
            let mut p = proven_alone(signed.clone(), &d);
            change(&mut p.listing);
            assert!(p.check(&d, key.address()).is_err());
        }
        assert_ne!(signed.signer(&domain(1, Address::repeat_byte(0x11))).ok(), Some(key.address()), "another chain");
        assert_ne!(signed.signer(&domain(5042002, Address::repeat_byte(0x22))).ok(), Some(key.address()), "another deployment");
        assert!(proven_alone(signed, &d).check(&d, PrivateKeySigner::random().address()).is_err(), "someone else's identity");
    }

    /// A listing spreads with the root its node posted and its proof from the leaf list kept with it; the proof holds
    /// for each listing under the root and for no listing outside it.
    #[test]
    fn a_listing_is_proven_under_the_root_its_node_posted() {
        let key = PrivateKeySigner::random();
        let d = domain(31337, Address::repeat_byte(0x11));
        let mut book = Book::default();
        for (i, r) in ["r1", "r2", "r3"].into_iter().enumerate() {
            let mut l = listing(1);
            l.route_id = r.into();
            l.content_id = format!("sha256:{:064x}", i);
            let l = l.signed(&key, &d).unwrap();
            let leaf = l.leaf(&d);
            book.listings.push(Kept { listing: l, leaf, root: None });
        }
        let leaves: Vec<_> = book.listings.iter().map(|k| k.leaf).collect();
        let (root, _) = positional(&leaves);
        book.listings.iter_mut().for_each(|k| k.root = Some(root));
        book.roots.push(Posted { root, leaves, block: 9, tx: "0x".into() });
        let current = book.current();
        assert_eq!(current.len(), 3);
        for p in &current {
            assert_eq!(p.root, root);
            p.check(&d, key.address()).unwrap();
        }
        // Moved under another root, or with another listing's proof, it fails.
        let mut wrong = current[0].clone();
        wrong.proof = current[1].proof.clone();
        assert!(wrong.check(&d, key.address()).is_err());
        let mut other_root = current[0].clone();
        other_root.root = FixedBytes::repeat_byte(7);
        assert!(other_root.check(&d, key.address()).is_err());
        // Signed but not yet under a posted root: not served.
        let mut l = listing(1);
        l.route_id = "r4".into();
        let l = l.signed(&key, &d).unwrap();
        let leaf = l.leaf(&d);
        book.listings.push(Kept { listing: l, leaf, root: None });
        assert_eq!(book.current().len(), 3);
    }

    /// Positional roots climb as `Listings.rootOf` does: each pair left then right, a level's odd node with zero, a
    /// leaf's index its path; a proof at another index, past its depth, or for another leaf fails.
    #[test]
    fn a_positional_proof_climbs_to_its_root_from_its_place() {
        let leaves: Vec<FixedBytes<32>> = (0..5u8).map(FixedBytes::repeat_byte).collect();
        let (root, proofs) = positional(&leaves);
        let pair = |a: FixedBytes<32>, b: FixedBytes<32>| keccak256([a.as_slice(), b.as_slice()].concat());
        let l1 = [pair(leaves[0], leaves[1]), pair(leaves[2], leaves[3]), pair(leaves[4], FixedBytes::ZERO)];
        let l2 = [pair(l1[0], l1[1]), pair(l1[2], FixedBytes::ZERO)];
        assert_eq!(root, pair(l2[0], l2[1]), "built by hand");
        for (i, p) in proofs.iter().enumerate() {
            assert!(climbs(root, leaves[i], i as u64, p), "leaf {i}");
            assert!(!climbs(root, leaves[i], (i as u64 + 1) % 5, p), "leaf {i} at another place");
        }
        assert!(!climbs(root, leaves[0], 8, &proofs[0]), "an index past the proof's depth");
        assert!(!climbs(root, FixedBytes::repeat_byte(9), 0, &proofs[0]), "another leaf");
        let (one, none) = positional(&leaves[..1]);
        assert_eq!((one, none[0].len()), (leaves[0], 0), "one leaf is its own root");
    }

    /// A new body for a route of the node's own is a new version that records the one it supersedes; the same body
    /// again is no new listing.
    #[test]
    fn a_changed_body_is_a_new_version_superseding_the_last() {
        let mut book = Book::default();
        assert_eq!(book.next_version("r1", "sha256:aa"), Some((1, None)));
        let mut l = listing(1);
        l.route_id = "r1".into();
        l.content_id = "sha256:aa".into();
        book.listings.push(Kept { listing: l.clone(), leaf: FixedBytes::ZERO, root: None });
        assert_eq!(book.next_version("r1", "sha256:aa"), None);
        assert_eq!(book.next_version("r1", "sha256:bb"), Some((2, Some("sha256:aa".into()))));
        l.version = 2;
        l.content_id = "sha256:bb".into();
        book.listings.push(Kept { listing: l, leaf: FixedBytes::ZERO, root: None });
        assert_eq!(book.latest("r1").unwrap().listing.content_id, "sha256:bb");
        assert_eq!(book.next_version("r2", "sha256:aa"), Some((1, None)), "versions are per route");
    }

    #[test]
    fn a_large_response_shape_is_cut_to_fit_the_terms() {
        let small = serde_json::json!({ "a": { "b": "string" } });
        assert_eq!(bounded_shape(Some(small.clone())), Some(small));
        let wide: serde_json::Map<String, Value> = (0..400).map(|i| (format!("field_{i}"), serde_json::json!({ "x": "string", "y": "number" }))).collect();
        let deep = serde_json::json!({ "data": Value::Object(wide) });
        let cut = bounded_shape(Some(deep)).unwrap();
        assert!(recipe::canonical_json(&cut).len() <= MAX_SHAPE_BYTES);
        assert_eq!(cut, serde_json::json!({ "data": "object" }));
    }
}
