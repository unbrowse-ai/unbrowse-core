//! Signed listings and listing roots (protocol §2.3–2.4, R2.14–R2.19).
//!
//! A listing is the contributor's signed word that a body is theirs and on what terms: the route, the body's content
//! identifier (`recipe::content_id`), the contributor's identity, the version and the version it supersedes, and a
//! commitment to its terms (description, response shape, price). The owner key signs it as EIP-712 typed data under
//! Settlement's domain (`chain::domain`), so a signature holds on one chain and for one deployment only.
//!
//! Before a listing spreads, its node posts a root holding its leaf (`postRoot`, R2.19): the root's block proves the
//! listing existed by then. The node keeps each root's leaf list with its listings and serves each listing with its
//! leaf, its proof and its root. A reader keeps a listing only when the signature is the contributor identity's key, the
//! leaf is under a posted root, and the on-chain entry is live and the same contributor's (R2.15).
//!
//! The leaf of a listing is `keccak256(keccak256(digest))`, the digest being the listing's EIP-712 signing hash:
//! OpenZeppelin's double-hashed leaf over `abi.encode(digest)`, in the sorted-pair trees `chain::proves` checks.

use alloy::primitives::{keccak256, Address, FixedBytes, Signature};
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use unbrowse_core::KeyStore;

use crate::recipe::{self, Recipe};
use crate::{chain, erc8004, store};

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

/// A listing as it spreads: with its leaf, the root holding it and the proof that it does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proven {
    pub listing: SignedListing,
    pub leaf: FixedBytes<32>,
    pub root: FixedBytes<32>,
    pub proof: Vec<FixedBytes<32>>,
}

impl Proven {
    /// Checks what needs no chain: the signature is `identity`'s key, and the leaf is this listing's and is under the
    /// root. Returns the signer.
    pub fn check(&self, domain: &Eip712Domain, identity: Address) -> Result<Address, String> {
        let signer = self.listing.signer(domain)?;
        if signer != identity {
            return Err("the listing isn't signed by its contributor's key".into());
        }
        if self.leaf != self.listing.leaf(domain) {
            return Err("the leaf isn't this listing's".into());
        }
        if !chain::proves(self.root, self.leaf, &self.proof) {
            return Err("the listing isn't under the root it names".into());
        }
        Ok(signer)
    }
}

/// A listing this node read and checked against the chain.
#[derive(Clone, Debug)]
pub struct Verified {
    pub proven: Proven,
    /// The contributor's wallet: the key that signed, the identity's owner and the entry's contributor.
    pub contributor: Address,
    /// The contributor's detail fee now, in USDC.
    pub fee: f64,
    /// The block its root was first posted in: what orders copies of one body (R2.18, not built yet).
    #[allow(dead_code)]
    pub root_block: u64,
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

/// Checks a listing read from another node (R2.15): its signature is its contributor identity's key, its leaf is under
/// a posted root, and the entry it lists is live on the chain, the same contributor's and for the site it names.
pub async fn verify(chain: &chain::Chain, p: &Proven) -> Result<Verified, String> {
    let domain = chain::domain(&chain.deployed()?);
    let key = identity_key(chain, &p.listing.agent_id).await?;
    let contributor = p.check(&domain, key)?;
    let root_block = chain::root_block(chain, p.root).await?;
    if root_block == 0 {
        return Err("the listing is in no posted root".into());
    }
    let (by, entry) = chain::entry_by_hash(chain, chain::entry_id(&p.listing.route_id)).await?.ok_or("the chain holds no entry for the listing")?;
    if by != contributor {
        return Err("the entry is another contributor's".into());
    }
    if !entry.live {
        return Err("the entry is delisted".into());
    }
    if entry.domain_hash != chain::domain_hash(&p.listing.site) {
        return Err("the entry is for another site".into());
    }
    // A use pays the fee the chain has now, never under the price the listing lists (R6.29): a contributor that lowers
    // its fee below it still lists that price, and a use at it is a check.
    let decimals = chain.deployed()?.usdc_decimals;
    let listed = p.listing.terms.price.units().map(|u| chain::usdc_f(u, decimals)).unwrap_or(0.0);
    Ok(Verified { proven: p.clone(), contributor, fee: entry.fee.max(listed), root_block })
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

pub fn load_book(chain: &chain::Chain) -> Book {
    chain.deployed().map(|d| store::read_json(&book_path(&d))).unwrap_or_default()
}

/// Writes `book` as this node's for the chain's deployment, as `publish` leaves it: a test that needs listings of the
/// node's own without posting them.
#[cfg(test)]
pub(crate) fn keep_book(chain: &chain::Chain, book: &Book) {
    store::write_json(&book_path(&chain.deployed().unwrap()), book).unwrap();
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

    /// A kept listing with its proof, from its root's leaf list.
    pub fn proven(&self, k: &Kept) -> Option<Proven> {
        let root = k.root?;
        let posted = self.roots.iter().find(|p| p.root == root)?;
        let at = posted.leaves.iter().position(|l| *l == k.leaf)?;
        let (r, proofs) = chain::merkle(&posted.leaves);
        (r == root).then(|| Proven { listing: k.listing.clone(), leaf: k.leaf, root, proof: proofs[at].clone() })
    }
}

/// Signs a listing of `recipe` for `route_id` (a new version when the route's body changed, R2.6), keeps its body to
/// serve, and posts a root holding it before anything spreads it (R2.19). Listing the same body again changes nothing.
/// Returns the listing as it now spreads.
pub async fn publish(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str, route_id: &str, description: &str, recipe: &Recipe) -> Result<Proven, String> {
    let d = chain.deployed()?;
    let domain = chain::domain(&d);
    let bytes = recipe::canonical(recipe);
    let content_id = recipe::save_body(&bytes)?;
    let agent_id = own_identity(chain, keys, name).await?;
    // The fee now is the listed price: the least a use pays and what a check is held to (R6.29).
    let fee = chain::fee_of(chain, keys).await?;
    let price = if fee > 0.0 { Price::listed(d.fee_units(fee)) } else { Price::default() };
    let terms = Terms { description: description.into(), response: bounded_shape(recipe.response.clone()), price };
    let _held = BOOK.lock().await;
    let mut book: Book = store::read_json_strict(&book_path(&d))?;
    // The same body on terms that changed (a listing from before listed no price) is listed again as a new version.
    let next = book.next_version(route_id, &content_id).or_else(|| {
        let k = book.latest(route_id)?;
        (k.listing.terms != terms).then(|| (k.listing.version + 1, Some(k.listing.content_id.clone())))
    });
    if let Some((version, supersedes)) = next {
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
        .signed(&chain::owner_signer(keys)?, &domain)?;
        let leaf = listing.leaf(&domain);
        book.listings.push(Kept { listing, leaf, root: None });
        store::write_json(&book_path(&d), &book)?;
    }
    post_pending(chain, keys, &mut book).await?;
    store::write_json(&book_path(&d), &book)?;
    let latest = book.latest(route_id).ok_or("the listing wasn't kept")?;
    book.proven(latest).ok_or_else(|| "the listing's root isn't posted".into())
}

/// Posts one root over every listing not yet under a posted root, and records it with its leaf list. A post that
/// failed before is made again here, with whatever was signed since.
async fn post_pending(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), book: &mut Book) -> Result<(), String> {
    let leaves: Vec<FixedBytes<32>> = book.listings.iter().filter(|k| k.root.is_none()).map(|k| k.leaf).collect();
    if leaves.is_empty() {
        return Ok(());
    }
    let (root, _) = chain::merkle(&leaves);
    let (tx, block) = chain::post_root(chain, keys, root).await?;
    for k in book.listings.iter_mut().filter(|k| k.root.is_none()) {
        k.root = Some(root);
    }
    book.roots.push(Posted { root, leaves, block, tx });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        Proven { listing: l, leaf, root: leaf, proof: vec![] }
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
        let (root, _) = chain::merkle(&leaves);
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
