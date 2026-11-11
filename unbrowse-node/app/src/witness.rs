//! Domain proofs by HTTP witnesses (R4.15, roadmap item 8, after ACME's HTTP-01). A chain can't fetch a URL, so bonded
//! nodes fetch a site's file at `https://<domain>/.well-known/unbrowse-escrow` and say on the chain what they found
//! there; `Domains.sol` draws them, counts them, holds their answer deposits and pays them. This module is both sides of it:
//!
//! - **The witness duty**, in every node's background pass ([`pass`]): with UNB the owner locked in `Domains` as its
//!   pledge (`lock`, the owner command `witness_lock`; `open.witness-backing` answered by a pledge of the witness's own
//!   UNB), it enlists as a witness, pledging all of it (R4.15 item 2): the draw weighs it by that pledge. For each
//!   request that drew it, it fetches the file once, commits to the wallet it names (or to none) within the round's
//!   first epoch, its answer deposit (`domain.stake` of its weight at the request) taken from the UNB it locked, and
//!   reveals it in the second, so the duty sets no allowance. UNB the owner asks back (`witness_unlock`,
//!   `Domains.requestUnlock`) leaves every draw requested after at once, and the duty withdraws it to the wallet once
//!   Domains' wait is over (`withdrawUnlocked`). The requester's node draws and settles the round, once the whole seed
//!   window (`SEED_BLOCKS`) is mined;
//!   any witness does once the requester has left it stalled (`STALLED_BLOCKS`, `stalled_past_reveal`). The duty takes its
//!   answer deposits back once a binding has seasoned, when nothing can overturn it any more. It fetches public hosts only, over HTTPS, with no redirect followed
//!   (R2.12's rule, `Egress::Foreign`), at most `FETCHES_PER_PASS` files a pass and one per domain, and reads at most
//!   `MAX_BODY` bytes. A transport failure is no answer at all, never "none": a witness that couldn't reach the site
//!   doesn't know what it serves. The owner turns it off in Settings (`witness`), and then the node takes itself off
//!   the list.
//! - **The site owner's side** ([`prove_http`], `unbrowse-node domain prove-http <domain>`): the file to serve, whether
//!   the site serves it now, and the request, which the node sends and then tracks as one of its own rounds. Each pass
//!   also reads every domain the owner asked for: one an HTTP binding gave to another wallet before it seasoned is said
//!   to the owner, who may pay for a re-check by fresh witnesses ([`recheck`], `domain_recheck`); the node never spends
//!   on one by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use alloy::primitives::{keccak256, Address, FixedBytes, U256};
use alloy::providers::Provider;
use alloy::signers::SignerSync;
use alloy::sol_types::SolValue;
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;
use unbrowse_learn::egress::{Egress, Resolver};

use crate::chain::{self, Deployment, Domains, LeanSettlement};
use crate::rpc::ProviderBuilder;
use crate::{store, Node};
#[cfg(test)]
use crate::sync::Locked;

/// Where a site serves the wallet its escrow is paid to (R4.15).
pub const PATH: &str = "/.well-known/unbrowse-escrow";
/// The most of the file a witness reads: a line names the wallet, and nothing longer is needed.
pub const MAX_BODY: usize = 4096;
/// Files a node fetches as a witness in one pass, at most, and rounds it looks at.
pub const FETCHES_PER_PASS: usize = 8;
pub const ROUNDS_PER_PASS: u64 = 32;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Every witness drawn for a round, as the round's masks have them.
const ALL: u8 = 0b1_1111;
/// A round's requester draws and settles it as soon as it can; anyone else only once it has stalled this long, so the
/// witnesses don't all race to send the same write. Blocks past the seed block, and past the reveal window an hour of
/// an epoch of `length` blocks: the round's windows are counted in blocks, as epochs are (R1.28).
const STALLED_BLOCKS: u64 = 64;
fn stalled_past_reveal(length: u64) -> u64 {
    length / 24
}

/// What a site serves at `PATH`: the line a witness reads.
pub fn file_for(wallet: Address) -> String {
    format!("wallet={wallet:#x}\n")
}

/// The wallet a served file names: a line `wallet=0x` and 40 hex digits, the form a DNSSEC record takes (R4.14). A file
/// that names two wallets names none.
pub fn wallet_in(body: &str) -> Option<Address> {
    let mut found = None;
    for line in body.lines() {
        let Some(hex) = line.trim().strip_prefix("wallet=0x") else { continue };
        if hex.len() != 40 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let w: Address = format!("0x{hex}").parse().ok()?;
        if found.is_some_and(|f| f != w) {
            return None;
        }
        found = Some(w);
    }
    found
}

/// A domain in the one form the chain keys it by (`FixedDNSSEC.canonicalDomain`): ASCII lowercase, no trailing dot,
/// labels of letters, digits, `-` and `_`.
pub fn canonical(domain: &str) -> Result<String, String> {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = !d.is_empty()
        && d.len() <= 253
        && d.split('.').all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    if ok { Ok(d) } else { Err(format!("{domain} isn't a domain name in ASCII (an internationalised name goes in its punycode form)")) }
}

/// The origin a witness fetches a domain's file from, and the rule the fetch runs under: the domain itself over HTTPS,
/// to public addresses only. A test may serve every domain from loopback instead; no build but a test has the switch.
fn origin(domain: &str) -> (String, Egress) {
    #[cfg(test)]
    if let Some(o) = tests::ORIGIN.locked().clone() {
        return (o, Egress::Own);
    }
    (format!("https://{domain}"), Egress::Foreign)
}

pub fn url_for(domain: &str) -> String {
    format!("{}{PATH}", origin(domain).0)
}

/// What a site serves now: the wallet its file names, or none (any other answer, a missing file, a file naming no wallet
/// or two). An error when the site couldn't be reached, or the fetch was refused, which is no answer.
pub async fn fetch(domain: &str) -> Result<Option<Address>, String> {
    let (origin, egress) = origin(domain);
    let url: url::Url = format!("{origin}{PATH}").parse().map_err(|e| format!("{domain}: {e}"))?;
    egress.request(&url)?;
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(Resolver(egress)))
        .user_agent(concat!("Unbrowse-witness/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut resp = client.get(url.as_str()).send().await.map_err(|e| format!("{url}: {e}"))?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{url}: {e}"))? {
        body.extend_from_slice(&chunk);
        if body.len() >= MAX_BODY {
            body.truncate(MAX_BODY);
            break;
        }
    }
    Ok(wallet_in(&String::from_utf8_lossy(&body)))
}

// ---- the duty's own record ----

/// What a witness keeps between passes: the last round it has looked at, the rounds still open to it, the answer it
/// committed to in each (which it must reveal as it was), and the rounds its owner asked for.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Duty {
    pub cursor: u64,
    pub open: Vec<u64>,
    pub answers: BTreeMap<u64, Address>,
    #[serde(default)]
    pub own: Vec<u64>,
    /// The domains the owner asked to bind to this wallet, kept for good: each pass reads whether a binding took one
    /// (`watch_own`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub domains: BTreeSet<String>,
    /// The domains whose binding to another wallet the owner was told of, with that wallet, so it is said once.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub told: BTreeMap<String, Address>,
}

fn duty_path(me: Address) -> std::path::PathBuf {
    chain::dir().join(format!("witness-{me:#x}.json"))
}

fn load(me: Address) -> Duty {
    store::read_json(&duty_path(me), &unbrowse_files::WITNESS)
}

fn keep(me: Address, d: &Duty) -> Result<(), String> {
    store::write_json(&duty_path(me), &unbrowse_files::WITNESS, d)
}

/// The salt a witness hides its answer with: its own signature over the round, so it is the same every time it is
/// made and needs no keeping, and nobody else can make it.
fn salt(signer: &alloy::signers::local::PrivateKeySigner, domains: Address, id: u64) -> Result<FixedBytes<32>, String> {
    let what = keccak256(("unbrowse/witness-salt", domains, U256::from(id)).abi_encode());
    let sig = signer.sign_hash_sync(&what).map_err(|e| e.to_string())?;
    Ok(keccak256(sig.as_bytes()))
}

/// Sends a write, once a call of it says it would go through: a round another node already moved on is left alone.
macro_rules! try_send {
    ($call:expr, $what:expr) => {{
        let call = $call;
        if call.call().await.is_ok() {
            let r = crate::rpc::mined!(call, $what);
            if !r.status() {
                return Err(format!("{} was reverted", $what));
            }
            true
        } else {
            false
        }
    }};
}

/// The round's state, as `Domains.State` numbers it.
const WAITING: u8 = 1;
const DRAWN: u8 = 2;
const DONE: u8 = 3;

/// One duty at a time on a wallet's file: a pass reads it, works through its rounds and writes it back, so a request
/// the owner sends during a pass would otherwise be written over and its round never tracked.
static DUTY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What a node does next with a drawn round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Commit,
    Reveal,
    Settle,
    Wait,
}

/// Whether a round, as a witness read it (`state`, the seats whose deposit it still `held`), is over for the seat `bit`:
/// done, with nothing of that seat's held.
fn round_let_go(state: u8, held: u8, bit: u8) -> bool {
    state == DONE && held & bit == 0
}

/// A drawn round's next step for a node: `bit` is its witness bit, zero when it wasn't drawn; `mine` whether it asked
/// for the round. A witness past its commit window has no answer left to give, so nothing of its own holds the round up:
/// it settles a stalled round like any other witness, and a round with a silent seat doesn't stay drawn for good. `now`
/// and the windows are block numbers (R1.28), and `stalled` the blocks past the reveal window a round is left stalled.
fn turn(bit: u8, committed: u8, revealed: u8, mine: bool, now: u64, commit_end: u64, reveal_end: u64, stalled: u64) -> Turn {
    if bit != 0 && committed & bit == 0 && now < commit_end {
        return Turn::Commit;
    }
    if committed & bit != 0 && revealed & bit == 0 && (now >= commit_end || committed == ALL) && now < reveal_end {
        return Turn::Reveal;
    }
    if (mine && (now >= reveal_end || revealed == ALL)) || now >= reveal_end + stalled {
        return Turn::Settle;
    }
    Turn::Wait
}

/// One pass of the witness duty for the wallet `keys` holds (see the module's notes): enlisting or leaving the list as
/// `on` says, then every open round it can move. The writes it made.
pub async fn tick(keys: &(dyn KeyStore + Sync), d: &Deployment, on: bool) -> Result<u32, String> {
    if d.domains == Address::ZERO {
        return Ok(0);
    }
    let signer = chain::owner_signer(keys)?;
    let me = signer.address();
    let read = ProviderBuilder::new().connect_http(chain::url());
    let p = chain::as_signer(signer.clone()).await?;
    let dm = Domains::new(d.domains, &p);
    let mut writes = 0;
    let e = |e: alloy::contract::Error| e.to_string();

    let w = dm.witnessOf(me).call().await.map_err(e)?;
    let mut enlisted = w.on;
    // What it pledges is the UNB the owner locked in Domains and hasn't asked back, all of it (`witness_lock`).
    let leaving = dm.leaving(me).call().await.map_err(e)?;
    if on {
        let pledged = dm.pledgedOf(me).call().await.map_err(e)?.saturating_sub(leaving);
        let usable = !dm.answerDeposit(pledged).call().await.map_err(e)?.is_zero();
        if usable && repledge(w.on, w.pledge, pledged) && try_send!(dm.enlist(pledged), "enlisting as a domain witness") {
            enlisted = true;
            writes += 1;
        } else if w.on && !usable && try_send!(dm.unenlist(), "leaving the domain witnesses") {
            // Nothing locked to answer from: it comes off the list until the owner locks some.
            enlisted = false;
            writes += 1;
        }
    } else if enlisted && try_send!(dm.unenlist(), "leaving the domain witnesses") {
        writes += 1;
    }

    // Its answer deposits come out of what it locked, so Domains needs no allowance of the wallet's UNB for them; one an
    // older node set for that is taken back. An answer deposit is still money a commit moves, held like a stake's:
    // where such a write can't be signed (`rpc::once_allowed`), no commit goes, while reveals, settles and releases
    // (which only give back) go on.
    let may_commit = crate::rpc::once_allowed().is_ok();
    chain::take_back_allowance(&p, d.domains, d.unb, me).await?;
    let _one = DUTY.lock().await;
    let _file = store::hold_money_file(&duty_path(me), store::MONEY_LOCK_WAIT)?;
    let mut duty = load(me);
    let total = dm.rounds().call().await.map_err(e)?;
    // A node that starts watching late doesn't read the whole history: rounds older than a pass's worth are others'.
    if duty.cursor == 0 {
        duty.cursor = total.saturating_sub(ROUNDS_PER_PASS);
    }
    let mut added = 0;
    while duty.cursor < total && added < ROUNDS_PER_PASS {
        duty.cursor += 1;
        added += 1;
        duty.open.push(duty.cursor);
    }
    let head = read.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.ok_or("no head block")?;
    let number = head.header.number;
    let stalled_after = stalled_past_reveal(d.blocks_per_epoch());
    // UNB the owner asked back comes to the wallet once Domains' wait is over: the owner's word, carried out on the pass.
    if !leaving.is_zero() && withdraw_due(number, dm.leavesAt(me).call().await.map_err(e)?) {
        let call = dm.withdrawUnlocked();
        if call.call().await.is_ok() {
            let r = crate::rpc::mined!(call, "withdrawing UNB asked back from the witness pledge");
            if !r.status() {
                return Err("withdrawing UNB asked back from the witness pledge was reverted".into());
            }
            writes += 1;
            let tx = format!("{:#x}", r.transaction_hash);
            chain::log("Withdrew the UNB you asked back from your domain witness pledge", "witness", Some(chain::unb_f(leaving)), &tx, None);
        }
    }
    let seed_window = dm.SEED_BLOCKS().call().await.map_err(e)?;
    let mut fetched = BTreeSet::new();
    let mut still = Vec::new();
    // `duty.open` stands until the pass is over: an answer is written to the file mid-pass, with every round still in it.
    for id in duty.open.clone() {
        let r = dm.roundOf(U256::from(id)).call().await.map_err(e)?;
        let state: u8 = r.state;
        let k = r.witnesses.iter().position(|w| *w == me);
        let bit = k.map(|k| 1u8 << k).unwrap_or(0);
        let mine = r.by == me || duty.own.contains(&id);
        let rid = U256::from(id);
        match state {
            WAITING => {
                let due = draw_due(mine, enlisted, number, r.seedBlock, seed_window);
                if due && try_send!(dm.draw(rid), "drawing a domain request's witnesses") {
                    writes += 1;
                }
                still.push(id);
            }
            DRAWN => {
                if k.is_none() && !mine {
                    continue;
                }
                match turn(bit, r.committed, r.revealed, mine, number, r.commitEnd, r.revealEnd, stalled_after) {
                    Turn::Commit if may_commit => {
                        // An answer already kept may be on the chain from a commit whose receipt never came: it is the
                        // only one that can be revealed, so it is sent again and never fetched anew.
                        let kept = duty.answers.get(&id).copied();
                        let answer = match kept {
                            Some(a) => Some(a),
                            None if fetched.len() < FETCHES_PER_PASS && fetched.insert(r.domain.clone()) => match fetch(&r.domain).await {
                                Ok(found) => Some(found.unwrap_or_default()),
                                Err(why) => {
                                    eprintln!("witness: {} gave no answer: {why}", r.domain);
                                    None
                                }
                            },
                            None => None,
                        };
                        if let Some(found) = answer {
                            let c = dm.commitment(rid, me, found, salt(&signer, d.domains, id)?).call().await.map_err(e)?;
                            // On the file before the write goes out: a commit that lands with no answer kept can never be
                            // revealed, which loses the fee and, a majority short, burns the requester's deposit.
                            duty.answers.insert(id, found);
                            keep(me, &duty)?;
                            if try_send!(dm.commit(rid, c), "committing a domain witness's answer") {
                                writes += 1;
                            }
                        }
                    }
                    Turn::Reveal => {
                        if let Some(found) = duty.answers.get(&id).copied() {
                            if try_send!(dm.reveal(rid, found, salt(&signer, d.domains, id)?), "revealing a domain witness's answer") {
                                writes += 1;
                            }
                        }
                    }
                    Turn::Settle => {
                        if try_send!(dm.settle(rid), "settling a domain request") {
                            writes += 1;
                        }
                    }
                    Turn::Commit | Turn::Wait => {}
                }
                still.push(id);
            }
            DONE => {
                // Its answer deposit stays until the binding seasons; once nothing can overturn it, it comes back.
                if bit != 0 && r.held & bit != 0 {
                    if try_send!(dm.release(rid), "taking a domain witness's answer deposit back") {
                        writes += 1;
                    } else {
                        still.push(id);
                    }
                }
                // A round this wallet has a stake in (its seat, its answer, its own request) is let go of, answer and
                // all, only when a witness reads it done with nothing of this wallet's held (R7 sweep): one RPC that
                // says so would otherwise make it forget an answer or a deposit still owed back.
                if !still.contains(&id) {
                    let ours = bit != 0 || mine || duty.answers.contains_key(&id);
                    let seen = if ours { crate::rpc::call_witnessed(&p, d.domains, &Domains::roundOfCall { id: rid }).await? } else { None };
                    if !ours || seen.is_some_and(|w| round_let_go(w.state, w.held, bit)) {
                        duty.answers.remove(&id);
                    } else {
                        still.push(id);
                    }
                }
            }
            _ => {}
        }
    }
    duty.open = still;
    // The domains the owner asked for: one a binding gave to another wallet is said, once.
    if let Err(e) = watch_own(&read, d, me, &mut duty).await {
        eprintln!("witness: reading the bindings of your domains: {e}");
    }
    keep(me, &duty)?;
    Ok(writes)
}

/// Whether the duty enlists again, pledging `pledged`, the UNB the owner locked and hasn't asked back: when it isn't on
/// the list, or when that has doubled. A pledge above what stays locked costs nothing: a draw weighs the wallet at the
/// smaller (`Domains.weightAt`), so the answer deposits each commit takes from the lock need no new enlisting. A client
/// choice, as every node's duty is.
pub(crate) fn repledge(on: bool, pledge: U256, pledged: U256) -> bool {
    if pledged.is_zero() {
        return false;
    }
    !on || pledged >= pledge * U256::from(2u8)
}

/// Whether a round still waiting for its draw is drawn by this node at block `now`: the whole seed window from `seed`
/// (`window` blocks, `Domains.SEED_BLOCKS`) must be mined, as `draw` refuses before. Its requester (`mine`) draws as soon
/// as it can; an `enlisted` witness only once it has stalled `STALLED_BLOCKS` past that.
fn draw_due(mine: bool, enlisted: bool, now: u64, seed: u64, window: u64) -> bool {
    let ready = seed.saturating_add(window);
    (mine && now >= ready) || (enlisted && now >= ready.saturating_add(STALLED_BLOCKS))
}

/// Whether UNB asked back from the pledge may be withdrawn at block `now`: from `Domains.leavesAt` on.
fn withdraw_due(now: u64, leaves_at: u64) -> bool {
    leaves_at != 0 && now >= leaves_at
}

/// Locks `unb` of the owner's UNB in Domains as its witness pledge (`Domains.lock`): approved exactly to the deployment's
/// domain proofs, taken back after, and never sent twice while one may still land.
pub async fn lock(chain_: &chain::Chain, keys: &(dyn KeyStore + Sync), unb: f64) -> Result<String, String> {
    use crate::inflight::{self, Settled};
    let d = chain_.deployed()?;
    if !(unb > 0.0) || !unb.is_finite() {
        return Err("lock some UNB above zero".into());
    }
    let signer = chain::owner_signer(keys)?;
    let me = signer.address();
    let p = chain::as_signer(signer).await?;
    let dm = Domains::new(d.domains, &p);
    let key = "witness lock".to_string();
    match inflight::settle(&p, &key).await? {
        Settled::Clear => {}
        Settled::Waiting(s) => return Err(format!("an earlier lock ({:#x}) isn't mined yet, so nothing more was sent", s.tx)),
        Settled::Landed(_, r) => {
            inflight::done(&key)?;
            return Err(format!("an earlier lock landed ({:#x}); ask again for more", r.transaction_hash));
        }
    }
    crate::rpc::once_allowed()?;
    let units = chain::unb_units(unb);
    chain::approve(&p, &d, d.domains, d.unb, me, units).await?;
    let call = dm.lock(units);
    let watch = (d.domains, dm.pledgedOf(me).calldata().clone());
    let sent: Result<_, String> = async { Ok(crate::rpc::once!(call, &key, unb, None, watch, "locking UNB as a witness pledge")) }.await;
    if sent.as_ref().err().is_none_or(|e| !crate::rpc::unsettled(e)) {
        chain::take_back_allowance(&p, d.domains, d.unb, me).await?;
    } else {
        chain::note_pending_reset(d.domains, d.unb, "the lock it was for may still land")?;
    }
    let r = sent?;
    inflight::done(&key)?;
    if !r.status() {
        return Err("locking the pledge was reverted".into());
    }
    let tx = format!("{:#x}", r.transaction_hash);
    chain::log("Locked UNB as your domain witness pledge", "witness", Some(unb), &tx, Some("The witness duty pledges all of it; only an answer deposit is ever at risk".into()));
    Ok(tx)
}

/// Asks `unb` of the owner's witness pledge back (`Domains.requestUnlock`): it weighs in no draw requested from now on,
/// and the duty withdraws it to the wallet on its pass once Domains' wait (`UNLOCK_BLOCKS`, past every round requested
/// before) is over. Asking again moves the wait for all of it. Asking twice asks for twice as much, which Domains
/// refuses past what is locked, so a resend can't take more than the owner asked for and is not kept as one that must
/// not go twice.
pub async fn unlock(chain_: &chain::Chain, keys: &(dyn KeyStore + Sync), unb: f64) -> Result<String, String> {
    if !(unb > 0.0) || !unb.is_finite() {
        return Err("ask back some UNB above zero".into());
    }
    let d = chain_.deployed()?;
    let p = chain::as_signer(chain::owner_signer(keys)?).await?;
    let dm = Domains::new(d.domains, &p);
    let call = dm.requestUnlock(chain::unb_units(unb));
    call.call().await.map_err(|e| format!("that much can't be asked back (more than is locked and not already asked back): {e}"))?;
    let r = crate::rpc::mined!(call, "asking UNB back from a witness pledge");
    if !r.status() {
        return Err("asking the pledge back was reverted".into());
    }
    let tx = format!("{:#x}", r.transaction_hash);
    let wait = dm.UNLOCK_BLOCKS().call().await.map(|b| b.to::<u64>()).unwrap_or(0);
    let note = format!("It leaves the draws now; the node withdraws it to your wallet on its pass {wait} blocks from now (Domains' wait, past every round already requested)");
    chain::log("Asked UNB back from your domain witness pledge", "witness", Some(unb), &tx, Some(note));
    Ok(tx)
}

/// Whether a domain the owner asked for (to bind to `mine`) was taken by an HTTP binding that can still be re-checked:
/// bound by witnesses (`http`) to another wallet, not seasoned, and with no re-check under way. A DNSSEC proof is
/// never re-checked: a newer proof replaces it.
pub(crate) fn recheck_due(http: bool, seasoned: bool, checking: bool, bound_to: Address, mine: Address) -> bool {
    http && !seasoned && !checking && bound_to != Address::ZERO && bound_to != mine
}

/// Reads each domain the owner asked for, and tells the owner once of one an HTTP binding gave to another wallet while a
/// re-check can still overturn it. Spends nothing: a re-check is the owner's word (`domain_recheck`).
async fn watch_own(p: &impl Provider, d: &Deployment, me: Address, duty: &mut Duty) -> Result<bool, String> {
    let dm = Domains::new(d.domains, p);
    let e = |e: alloy::contract::Error| e.to_string();
    let mut changed = false;
    for domain in duty.domains.clone() {
        let b = dm.bindingOf(domain.clone()).call().await.map_err(e)?;
        let site = dm.siteOf(domain.clone()).call().await.map_err(e)?;
        if !recheck_due(b.http, b.seasoned, b.checking, site.wallet, me) {
            changed |= duty.told.remove(&domain).is_some();
            continue;
        }
        if duty.told.get(&domain) == Some(&site.wallet) {
            continue;
        }
        let said = format!(
            "Witnesses bound {domain}, which you asked to bind to this wallet, to {:#x}. Until the binding seasons a re-check by fresh witnesses can overturn it: `unbrowse-node domain recheck {domain}` (it deposits UNB and the witnesses' fees in USDC, what they don't take coming back)",
            site.wallet
        );
        store::tell_once(&chain::dir().join(format!("domain-taken-{}", keccak256(domain.as_bytes()))), &said);
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "Node".into(),
            site: domain.clone(),
            what: "A witness binding gave your domain to another wallet".into(),
            kind: "witness".into(),
            result: "declined".into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(said),
        });
        duty.told.insert(domain, site.wallet);
        changed = true;
    }
    Ok(changed)
}

/// What a re-check of `domain`'s binding deposits, in UNB and USDC, as `Domains.recheck` reckons it: `RECHECK` times
/// the largest answer deposit a first witness still holds (of its weight at the request, `depositsOf`), and the
/// re-check's witnesses' fees.
async fn recheck_cost(p: &impl Provider, d: &Deployment, domain: &str) -> Result<(U256, U256), String> {
    let dm = Domains::new(d.domains, p);
    let e = |e: alloy::contract::Error| e.to_string();
    let b = dm.bindingOf(domain.to_string()).call().await.map_err(e)?;
    let r = dm.roundOf(U256::from(b.round)).call().await.map_err(e)?;
    let weights = dm.depositsOf(U256::from(b.round)).call().await.map_err(e)?.pledges;
    let mut most = U256::ZERO;
    for (i, weight) in weights.iter().enumerate() {
        if r.held & (1 << i) == 0 {
            continue;
        }
        most = most.max(dm.answerDeposit(U256::from(*weight)).call().await.map_err(e)?);
    }
    let unb = dm.RECHECK().call().await.map_err(e)? * most;
    let usdc = dm.witnessFee().call().await.map_err(e)? * dm.WITNESSES().call().await.map_err(e)?;
    Ok((unb, usdc))
}

/// Pays for a re-check of `domain`'s HTTP binding by fresh witnesses (R4.15 step 5, `Domains.recheck`), on the owner's
/// word. The UNB deposit and the USDC fees are approved to the deployment's domain proofs for at most what the re-check
/// can take (`recheck_cost`), taken back after, and the write is never sent twice while one may still land.
pub async fn recheck(node: &Node, domain: &str) -> Result<String, String> {
    recheck_on(&node.chain, node.key()?, domain).await
}

async fn recheck_on(chain_: &chain::Chain, keys: &(dyn KeyStore + Sync), domain: &str) -> Result<String, String> {
    use crate::inflight::{self, Settled};
    let d = chain_.deployed()?;
    let domain = canonical(domain)?;
    let signer = chain::owner_signer(keys)?;
    let me = signer.address();
    let p = chain::as_signer(signer).await?;
    let dm = Domains::new(d.domains, &p);
    let b = dm.bindingOf(domain.clone()).call().await.map_err(|e| e.to_string())?;
    if !b.http {
        return Err(format!("{domain} isn't bound by HTTP witnesses: only such a binding is re-checked"));
    }
    if b.seasoned {
        return Err(format!("{domain}'s binding has seasoned: nothing overturns it now"));
    }
    if b.checking {
        return Err(format!("a re-check of {domain} is already under way"));
    }
    let key = format!("domain recheck {:#x}", keccak256(domain.as_bytes()));
    match inflight::settle(&p, &key).await? {
        Settled::Clear => {}
        Settled::Waiting(s) => return Err(format!("an earlier re-check of {domain} ({:#x}) isn't mined yet, so nothing more was sent", s.tx)),
        Settled::Landed(_, r) => {
            inflight::done(&key)?;
            return Ok(format!("{:#x}", r.transaction_hash));
        }
    }
    crate::rpc::once_allowed()?;
    let (unb, usdc) = recheck_cost(&p, &d, &domain).await?;
    if !unb.is_zero() {
        chain::approve(&p, &d, d.domains, d.unb, me, unb).await?;
    }
    if !usdc.is_zero() {
        chain::approve(&p, &d, d.domains, d.usdc, me, usdc).await?;
    }
    let call = dm.recheck(domain.clone());
    let watch = (d.domains, dm.bindingOf(domain.clone()).calldata().clone());
    let sent: Result<_, String> = async { Ok(crate::rpc::once!(call, &key, chain::unb_f(unb), None, watch, "paying for a domain re-check")) }.await;
    for (token, amount) in [(d.unb, unb), (d.usdc, usdc)] {
        if amount.is_zero() {
            continue;
        }
        if sent.as_ref().err().is_none_or(|e| !crate::rpc::unsettled(e)) {
            chain::take_back_allowance(&p, d.domains, token, me).await?;
        } else {
            chain::note_pending_reset(d.domains, token, "the re-check it was for may still land")?;
        }
    }
    let r = sent?;
    inflight::done(&key)?;
    if !r.status() {
        return Err("the re-check was reverted".into());
    }
    let tx = format!("{:#x}", r.transaction_hash);
    chain::log("Paid for a re-check of a domain's binding", "witness", Some(chain::unb_f(unb)), &tx, Some(format!("{domain}: fresh witnesses fetch its file again")));
    Ok(tx)
}

/// The background pass's part: the node's own wallet's duty, while its owner has it on.
pub async fn pass(node: &Arc<Node>) {
    let (Ok(keys), Ok(d)) = (node.key(), node.chain.deployed()) else { return };
    if let Err(e) = tick(keys, &d, store::load_settings().witness).await {
        eprintln!("witness: {e}");
    }
}

// ---- the site owner's side ----

/// What `domain prove-http` answers: the file to serve and where, what the site serves now, the deposit, and the
/// request once it is sent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainProof {
    pub domain: String,
    pub wallet: String,
    pub url: String,
    pub file: String,
    /// The wallet the site's file names now, if it names one.
    pub served: Option<String>,
    /// Why the site's file couldn't be read, when it couldn't.
    pub unreachable: Option<String>,
    /// The request's deposit, in USDC (`domain.deposit`): returned less the witnesses' fees once bound.
    pub deposit_usdc: f64,
    pub request: Option<u64>,
    pub tx: Option<String>,
    pub next: String,
}

/// Sends the request for `domain` to be bound to the wallet `keys` holds, paying the deposit: its round id. The node
/// tracks it from here (`tick`).
pub async fn request(chain_: &chain::Chain, keys: &(dyn KeyStore + Sync), domain: &str) -> Result<(u64, String), String> {
    let d = chain_.deployed()?;
    let signer = chain::owner_signer(keys)?;
    let me = signer.address();
    let p = chain::as_signer(signer).await?;
    let dm = Domains::new(d.domains, &p);
    let deposit = deposit_units(&d).await?;
    if !deposit.is_zero() {
        chain::approve(&p, &d, d.domains, d.usdc, me, deposit).await?;
    }
    let call = dm.requestDomain(domain.to_string(), me);
    let sent: Result<_, String> = async { Ok(crate::rpc::mined!(call, "asking for the domain by HTTP witnesses")) }.await;
    // What the request didn't pull goes back once its fate is known.
    if !deposit.is_zero() && sent.as_ref().err().is_none_or(|e| !crate::rpc::unsettled(e)) {
        chain::take_back_allowance(&p, d.domains, d.usdc, me).await?;
    } else if !deposit.is_zero() {
        // The request may still land and pull it; the allowance is owed back all the same, before the next.
        chain::note_pending_reset(d.domains, d.usdc, "the request it was for may still land")?;
    }
    let r = sent?;
    if !r.status() {
        return Err("the domain request was reverted".into());
    }
    let tx = format!("{:#x}", r.transaction_hash);
    let id = dm.openOf(keccak256(domain.as_bytes())).call().await.map_err(|e| e.to_string())?;
    let _one = DUTY.lock().await;
    let _file = store::hold_money_file(&duty_path(me), store::MONEY_LOCK_WAIT)?;
    let mut duty = load(me);
    duty.own.push(id);
    duty.open.push(id);
    duty.domains.insert(domain.to_string());
    keep(me, &duty)?;
    chain::log("Asked for a domain by HTTP witnesses", "deposit", Some(-d.usdc_f(deposit)), &tx, Some(format!("{domain}: five witnesses fetch its file; three naming this wallet bind it (R4.15)")));
    Ok((id, tx))
}

/// A request's deposit, in USDC's smallest unit (`domain.deposit`, fixed at deployment).
async fn deposit_units(d: &Deployment) -> Result<U256, String> {
    let read = ProviderBuilder::new().connect_http(chain::url());
    Domains::new(d.domains, &read).deposit().call().await.map_err(|e| e.to_string())
}

/// `domain prove-http <domain>`: what to serve, whether it is served, and, with `send`, the request.
pub async fn prove_http(node: &Arc<Node>, domain: String, send: bool) -> Result<DomainProof, String> {
    prove_on(&node.chain, node.key()?, domain, send).await
}

async fn prove_on(chain_: &chain::Chain, keys: &(dyn KeyStore + Sync), domain: String, send: bool) -> Result<DomainProof, String> {
    let d = chain_.deployed()?;
    let me = chain::owner_address(keys)?;
    let domain = canonical(&domain)?;
    let (served, unreachable) = match fetch(&domain).await {
        Ok(w) => (w, None),
        Err(e) => (None, Some(e)),
    };
    let deposit = d.usdc_f(deposit_units(&d).await?);
    let mut out = DomainProof {
        domain: domain.clone(),
        wallet: format!("{me:#x}"),
        url: url_for(&domain),
        file: file_for(me),
        served: served.map(|w| format!("{w:#x}")),
        unreachable,
        deposit_usdc: deposit,
        request: None,
        tx: None,
        next: String::new(),
    };
    if !send {
        out.next = if served == Some(me) {
            format!("The site serves this wallet. Send the request with --send: {deposit} USDC, returned less the witnesses' fees once the domain is bound")
        } else {
            format!("Serve the file at {}, then send the request with --send ({deposit} USDC)", out.url)
        };
        return Ok(out);
    }
    if served != Some(me) {
        return Err(format!("{} doesn't serve this wallet yet: serve `{}` there first, or the witnesses find another answer and the deposit is lost", out.url, out.file.trim()));
    }
    let (id, tx) = request(chain_, keys, &domain).await?;
    out.request = Some(id);
    out.tx = Some(tx);
    out.next = format!("Request {id} is sent. The node draws its witnesses and settles it; `unbrowse-node domain status {domain}` follows it. Keep the file served until it is bound and through its {}-epoch window", d.escrow_wait);
    Ok(out)
}

/// A round, as `domain status` shows it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainRound {
    pub id: u64,
    pub recheck: bool,
    pub state: String,
    pub witnesses: Vec<String>,
    pub committed: u32,
    pub revealed: u32,
    pub named: u32,
    /// The blocks the commit and reveal windows end at (R1.28).
    pub commit_end: u64,
    pub reveal_end: u64,
}

/// What `domain status` answers: who the domain's wallet is and how it was proven, its escrow, and its open round.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainStatus {
    pub domain: String,
    pub wallet: Option<String>,
    /// `dnssec`, `http` or `none`.
    pub proven_by: String,
    pub release_at: Option<u64>,
    pub escrow_usdc: f64,
    pub backlog_usdc: f64,
    pub checking: bool,
    pub seasoned: bool,
    pub round: Option<DomainRound>,
}

pub async fn status(node: &Arc<Node>, domain: String) -> Result<DomainStatus, String> {
    status_on(&node.chain, domain).await
}

async fn status_on(chain_: &chain::Chain, domain: String) -> Result<DomainStatus, String> {
    let d = chain_.deployed()?;
    let domain = canonical(&domain)?;
    let read = ProviderBuilder::new().connect_http(chain::url());
    let dm = Domains::new(d.domains, &read);
    let e = |e: alloy::contract::Error| e.to_string();
    let site = dm.siteOf(domain.clone()).call().await.map_err(e)?;
    let b = dm.bindingOf(domain.clone()).call().await.map_err(e)?;
    let h = keccak256(domain.as_bytes());
    let escrow = LeanSettlement::new(d.settlement, &read).escrow(h).call().await.map_err(e)?;
    let mut id = dm.openOf(h).call().await.map_err(e)?;
    if id == 0 {
        id = b.round;
    }
    let round = if id == 0 {
        None
    } else {
        let r = dm.roundOf(U256::from(id)).call().await.map_err(e)?;
        let state: u8 = r.state;
        Some(DomainRound {
            id,
            recheck: r.isRecheck,
            state: match state {
                WAITING => "waiting",
                DRAWN => "drawn",
                DONE => "done",
                _ => "none",
            }
            .into(),
            witnesses: r.witnesses.iter().filter(|w| !w.is_zero()).map(|w| format!("{w:#x}")).collect(),
            committed: r.committed.count_ones(),
            revealed: r.revealed.count_ones(),
            named: r.named.count_ones(),
            commit_end: r.commitEnd,
            reveal_end: r.revealEnd,
        })
    };
    let proven = !site.wallet.is_zero();
    Ok(DomainStatus {
        domain,
        wallet: proven.then(|| format!("{:#x}", site.wallet)),
        proven_by: if !proven { "none" } else if b.http { "http" } else { "dnssec" }.into(),
        release_at: proven.then_some(site.releaseAt),
        escrow_usdc: d.usdc_f(escrow),
        backlog_usdc: d.usdc_f(b.backlog),
        checking: b.checking,
        seasoned: b.seasoned,
        round,
    })
}

// ---- `unbrowse-node domain` ----

pub fn cli(args: &[String]) -> i32 {
    let usage = "usage: unbrowse-node domain prove-http <domain> [--send] | domain status <domain> | domain recheck <domain> | domain witness [on|off] | domain lock <unb> | domain unlock <unb>";
    let send = |cmd: &str, a: serde_json::Value| match crate::owner_call(cmd, a) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["prove-http", domain, rest @ ..] if rest.is_empty() || rest == ["--send"] => {
            match crate::owner_call("domain_prove_http", serde_json::json!({ "domain": domain, "send": !rest.is_empty() })) {
                Ok(v) => {
                    let p: DomainProof = match serde_json::from_value(v) {
                        Ok(p) => p,
                        Err(e) => {
                            eprintln!("{e}");
                            return 1;
                        }
                    };
                    println!("Serve this at {}:\n\n{}", p.url, p.file);
                    match (&p.served, &p.unreachable) {
                        (Some(w), _) => println!("It serves {w} now."),
                        (None, Some(why)) => println!("It couldn't be read: {why}"),
                        (None, None) => println!("It serves no wallet now."),
                    }
                    println!("The request: requestDomain(\"{}\", {}), with a deposit of {} USDC.", p.domain, p.wallet, p.deposit_usdc);
                    println!("{}", p.next);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        ["status", domain] => match crate::owner_call("domain_status", serde_json::json!({ "domain": domain })) {
            Ok(v) => {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        ["recheck", domain] => send("domain_recheck", serde_json::json!({ "domain": domain })),
        ["lock", unb] => send("witness_lock", serde_json::json!({ "unb": unb.parse::<f64>().ok() })),
        ["unlock", unb] => send("witness_unlock", serde_json::json!({ "unb": unb.parse::<f64>().ok() })),
        ["witness"] => {
            let on = store::load_settings().witness;
            println!("{}", if on { "on: the node answers the domain requests that draw its wallet" } else { "off: the node is no domain witness" });
            0
        }
        ["witness", v @ ("on" | "off")] => {
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.witness = *v == "on";
            if let Err(e) = store::save_settings(&s) {
                eprintln!("{e}");
                return 1;
            }
            println!("{}", if s.witness { "on: from the next pass the node enlists as a domain witness" } else { "off: from the next pass the node leaves the witness list; answers it already gave keep their deposits until they settle or season" });
            0
        }
        _ => {
            eprintln!("{usage}");
            2
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Where a test serves every domain's file from, in place of the domain over HTTPS.
    pub(crate) static ORIGIN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    /// An answer deposit is money a commit moves: where that write can't be signed, as a stake can't with one RPC on a
    /// chain over the network, no allowance is set for it (audit R5, approvals).
    /// A round is let go of, with its answer, only on a witnessed reading that it is done and holds nothing of this
    /// seat's: done with a deposit still held keeps it (R7 sweep).
    #[test]
    fn a_round_is_let_go_only_when_a_witness_reads_it_done_and_paid_back() {
        assert!(round_let_go(DONE, 0, 1));
        assert!(round_let_go(DONE, 2, 1), "another seat's deposit");
        assert!(!round_let_go(DONE, 1, 1), "this seat's deposit still held");
        assert!(!round_let_go(DONE - 1, 0, 1), "not done");
    }

    /// A round is drawn only once its whole seed window is mined (`Domains.draw` refuses before): at once by its
    /// requester, and by another enlisted witness only once it has stalled. UNB asked back is withdrawn from
    /// `leavesAt` on, and never before anything was asked back.
    #[test]
    fn a_draw_waits_for_the_seed_window_and_a_withdrawal_for_its_wait() {
        let (seed, window) = (100, 16);
        assert!(!draw_due(true, true, 115, seed, window), "a hash of the window not mined yet");
        assert!(draw_due(true, false, 116, seed, window), "the requester, once the window is mined");
        assert!(!draw_due(false, true, 116, seed, window), "another witness leaves it to the requester");
        assert!(draw_due(false, true, 116 + STALLED_BLOCKS, seed, window), "until it has stalled");
        assert!(!draw_due(false, false, u64::MAX, seed, window), "a node neither asking nor enlisted never draws");
        assert!(!withdraw_due(500, 0), "nothing asked back");
        assert!(!withdraw_due(499, 500));
        assert!(withdraw_due(500, 500));
        assert!(crate::rpc::may_write(false, false, crate::rpc::Signs::Once).is_err(), "the gate a commit's answer deposit passes refuses one RPC over the network");
    }

    #[test]
    fn a_file_names_one_wallet_or_none() {
        let a: Address = "0x00000000000000000000000000000000000000aa".parse().unwrap();
        let b: Address = "0x00000000000000000000000000000000000000bb".parse().unwrap();
        assert_eq!(wallet_in(&file_for(a)), Some(a));
        assert_eq!(wallet_in(&format!("# the site's wallet\n  {}\nother=1", file_for(a).trim())), Some(a));
        assert_eq!(wallet_in(&format!("{}{}", file_for(a), file_for(a))), Some(a), "the same wallet twice is one");
        assert_eq!(wallet_in(&format!("{}{}", file_for(a), file_for(b))), None, "two wallets name none");
        assert_eq!(wallet_in("wallet=0x1234"), None);
        assert_eq!(wallet_in("<html>not found</html>"), None);
    }

    #[test]
    fn a_domain_is_keyed_as_the_chain_keys_it() {
        assert_eq!(canonical("Shop.Example.").unwrap(), "shop.example");
        assert!(canonical("shop..example").is_err());
        assert!(canonical("shöp.example").is_err());
    }

    /// A witness goes to the domain itself, over HTTPS, and never to a name the public DNS doesn't answer for or an
    /// address inside the owner's network (R2.12): those are refused before anything is sent, which is no answer.
    #[tokio::test]
    async fn a_witness_fetches_only_public_hosts_over_https() {
        assert!(ORIGIN.locked().is_none());
        assert_eq!(url_for("shop.example"), "https://shop.example/.well-known/unbrowse-escrow");
        for private in ["localhost", "127.0.0.1", "10.0.0.1", "printer.lan", "[::1]"] {
            assert!(fetch(private).await.is_err(), "{private} is refused");
        }
    }

    /// Serves `body` at every path on loopback until the test ends: the site's file.
    fn serve(body: String) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        port
    }

    /// The duty pledges again only when it must or when it gains much (a client choice): off the list, a pledge more
    /// than is locked, or what is locked doubled; never with nothing locked.
    #[test]
    fn the_duty_repledges_only_when_it_must_or_gains_much() {
        let u = |x: u64| U256::from(x);
        assert!(repledge(false, u(0), u(10)), "off the list, with UNB locked");
        assert!(!repledge(false, u(0), u(0)), "nothing locked: no witness");
        assert!(!repledge(true, u(10), u(8)), "less locked than pledged, as after a commit: a draw weighs the smaller");
        assert!(!repledge(true, u(10), u(12)), "a little more locked: kept");
        assert!(repledge(true, u(10), u(20)), "doubled");
    }

    /// The owner is told of a domain of its own only when an HTTP binding gave it to another wallet and a re-check can
    /// still overturn it: not for its own wallet, a DNSSEC proof, a seasoned binding, or one already being re-checked.
    #[test]
    fn a_re_check_is_due_only_for_an_unseasoned_http_binding_to_another_wallet() {
        let (me, other) = (Address::repeat_byte(1), Address::repeat_byte(2));
        assert!(recheck_due(true, false, false, other, me));
        assert!(!recheck_due(true, false, false, me, me), "bound to this wallet");
        assert!(!recheck_due(false, false, false, other, me), "a DNSSEC proof is replaced by a newer proof, never re-checked");
        assert!(!recheck_due(true, true, false, other, me), "seasoned: nothing overturns it");
        assert!(!recheck_due(true, false, true, other, me), "a re-check is under way");
        assert!(!recheck_due(true, false, false, Address::ZERO, me), "nobody holds it");
    }

    /// A witness that gave no answer in time can still settle: it isn't held at its own missed commit (MONEY-04). Each
    /// duty falls in its own window, and a round nobody drew it for is only ever settled.
    #[test]
    fn each_turn_of_a_drawn_round_falls_in_its_window() {
        let (ce, re, stalled) = (100, 200, stalled_past_reveal(chain::DEVNET_EPOCH_BLOCKS));
        let turn_at = |bit, committed, revealed, mine, now| turn(bit, committed, revealed, mine, now, ce, re, stalled);
        assert_eq!(turn_at(1, 0, 0, false, 50), Turn::Commit, "drawn, in the commit window");
        assert_eq!(turn_at(1, 1, 0, false, 50), Turn::Wait, "committed, others still may");
        assert_eq!(turn_at(1, ALL, 0, false, 50), Turn::Reveal, "everyone committed: the reveal opens early");
        assert_eq!(turn_at(1, 1, 0, false, 150), Turn::Reveal, "the commit window is over");
        assert_eq!(turn_at(1, 1, 1, false, 150), Turn::Wait, "revealed");
        assert_eq!(turn_at(1, 0, 0, false, 150), Turn::Wait, "missed its commit, the reveal window runs");
        assert_eq!(turn_at(1, 0, 0, false, 200 + stalled), Turn::Settle, "missed its commit and the round stalled");
        assert_eq!(turn_at(1, 1, 0, false, 200 + stalled), Turn::Settle, "committed, never revealed, stalled");
        assert_eq!(turn_at(0, 0, 0, true, 200), Turn::Settle, "the requester settles at the window's end");
        assert_eq!(turn_at(0, ALL, ALL, true, 150), Turn::Settle, "the requester settles once all have revealed");
        assert_eq!(turn_at(0, ALL, 0, false, 150), Turn::Wait, "not its round");
    }

    /// One process, one Anvil: a site serves its file on loopback (the test's own origin, which no other build has),
    /// five witness nodes lock UNB in Domains and enlist pledging it, the site's owner sends its request, and the witnesses' passes draw,
    /// fetch, commit, reveal and settle it. The domain is bound to the site's wallet; each witness is paid its fee and
    /// the owner its deposit less them; after the window a claimed line held in escrow pays the
    /// site's share to its wallet. `cargo test -p unbrowse-node-app witnesses_bind_a_site -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn witnesses_bind_a_site_served_on_loopback_and_its_share_is_paid() {
        use crate::chain::*;
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("witness-anvil");
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        assert_ne!(d.domains, Address::ZERO);
        let wallet = || {
            let k = unbrowse_core::MemoryStore::default();
            unbrowse_core::load_or_create(&k).unwrap();
            k
        };
        let read = ProviderBuilder::new().connect_http(url());
        let dm = Domains::new(d.domains, &read);
        let s = LeanSettlement::new(d.settlement, &read);

        let site = wallet();
        let site_addr = owner_address(&site).unwrap();
        let port = serve(file_for(site_addr));
        *ORIGIN.locked() = Some(format!("http://127.0.0.1:{port}"));

        // Five witness nodes: each locks UNB in Domains as its pledge, and its first pass enlists it, pledging all of
        // it.
        let ws: Vec<_> = (0..5).map(|_| wallet()).collect();
        for w in &ws {
            faucet(&chain, w, 2_000_000.0).await.unwrap();
            lock(&chain, w, 50_000.0).await.unwrap();
        }
        for w in &ws {
            tick(w, &d, true).await.unwrap();
            let me = owner_address(w).unwrap();
            let on = dm.witnessOf(me).call().await.unwrap();
            assert!(on.on && on.pledge == unb_units(50_000.0), "enlisted, pledging what it locked");
        }
        assert_eq!(dm.ticketCount().call().await.unwrap(), U256::from(5));

        // The site's owner asks, as `domain prove-http --send` does.
        faucet(&chain, &site, 10_000.0).await.unwrap();
        let usdc = USDC::new(d.usdc, &read);
        let held_before = usdc.balanceOf(site_addr).call().await.unwrap();
        // What `domain prove-http` and `domain status` answer is what their schemas say.
        let types = crate::apischema::types();
        let schema = |name: &str| crate::apischema::r(name);
        let shown = prove_on(&chain, &site, "Shop.Example".into(), false).await.unwrap();
        assert_eq!(shown.served, Some(format!("{site_addr:#x}")), "the site serves its wallet");
        crate::apischema::check(&schema("DomainProof"), &serde_json::to_value(&shown).unwrap(), &types).unwrap();
        let sent = prove_on(&chain, &site, "shop.example".into(), true).await.unwrap();
        crate::apischema::check(&schema("DomainProof"), &serde_json::to_value(&sent).unwrap(), &types).unwrap();
        let id = sent.request.expect("the request's round");
        let p = ProviderBuilder::new().connect_http(url());
        // Past the seed window (`SEED_DELAY` and `SEED_BLOCKS` after the request), so the requester's node can draw.
        let _: serde_json::Value = p.raw_request("anvil_mine".into(), (U256::from(30u64),)).await.unwrap();
        // The passes: the owner's node draws, each witness fetches and commits, then reveals, and the owner's node
        // settles.
        for _ in 0..4 {
            tick(&site, &d, false).await.unwrap();
            for w in &ws {
                tick(w, &d, true).await.unwrap();
            }
        }
        let r = dm.roundOf(U256::from(id)).call().await.unwrap();
        assert_eq!(r.state, DONE, "settled");
        assert_eq!(r.named, ALL, "every witness found the site's wallet");
        let st = dm.siteOf("shop.example".into()).call().await.unwrap();
        assert_eq!(st.wallet, site_addr);
        let status = status_on(&chain, "shop.example".into()).await.unwrap();
        crate::apischema::check(&schema("DomainStatus"), &serde_json::to_value(&status).unwrap(), &types).unwrap();
        assert_eq!((status.proven_by.as_str(), status.round.map(|r| r.id)), ("http", Some(id)));
        assert!(dm.bindingOf("shop.example".into()).call().await.unwrap().http);
        let fee = dm.witnessFee().call().await.unwrap();
        assert_eq!(usdc.balanceOf(site_addr).call().await.unwrap(), held_before - fee * U256::from(5), "the USDC deposit back, less five fees");
        let unb = UNB::new(d.unb, &read);
        let mut pledges = Vec::new();
        for w in &ws {
            let a = owner_address(w).unwrap();
            let stake = dm.answerDeposit(dm.witnessOf(a).call().await.unwrap().pledge).call().await.unwrap();
            assert!(!stake.is_zero());
            assert_eq!(dm.locked(a).call().await.unwrap(), stake, "its answer deposit, a share of its pledge, held until the binding seasons");
            let pledged = dm.pledgedOf(a).call().await.unwrap();
            assert_eq!(pledged, unb_units(50_000.0) - stake, "taken from what it locked");
            assert_eq!(unb.allowance(a, d.domains).call().await.unwrap(), U256::ZERO, "no allowance: the deposit comes from the lock");
            pledges.push((pledged, stake, unb.balanceOf(a).call().await.unwrap()));
        }

        // A line claimed on the domain during the window is held in its escrow; after the window it is released to
        // the site's wallet; once the binding seasons the witnesses' passes take their answer deposits back.
        let contributor = wallet();
        let payer = wallet();
        faucet(&chain, &contributor, 1_000.0).await.unwrap();
        set_fee(&chain, &contributor, 1.0, None).await.unwrap();
        list_entry(&chain, &contributor, "site-route", "shop.example", "Search items").await.unwrap();
        faucet(&chain, &payer, 1_000.0).await.unwrap();
        deposit(&chain, &payer, 20.0).await.unwrap();
        authorize(&chain, &payer, 0, 100.0, 0).await.unwrap();
        let epoch = current_epoch(&chain).await.unwrap();
        let payer_key = owner_signer(&payer).unwrap();
        let agent = agent_signer(&payer, 0).unwrap();
        let line = LeanSettlement::Line { index: U256::ZERO, entryId: test_entry("site-route"), amount: d.fee_units(1.0), passed: true, holders: vec![], bounty: U256::ZERO };
        let leaf = line_leaf(&line);
        let v = LeanSettlement::Voucher { payer: payer_key.address(), agent: agent.address(), epoch, cumulative: d.fee_units(1.0), lines: 1, passedLines: 1, receiptsRoot: leaf };
        let sig = agent.sign_hash_sync(&voucher_digest(&d, &v)).unwrap();
        let pp = as_signer(payer_key).await.unwrap();
        async {
            let s = LeanSettlement::new(d.settlement, &pp);
            let c = s.claimBatch(vec![v], vec![alloy::primitives::Bytes::from(sig.as_bytes().to_vec())], vec![line], vec![vec![]]);
            let c = match crate::chain::gas::swap_limit(&c).await { Some(g) => c.gas(g), None => c };
            let _ = crate::rpc::mined!(c, "claiming");
            Ok::<(), String>(())
        }
        .await
        .unwrap();
        let usdc_before = usdc.balanceOf(site_addr).call().await.unwrap();
        assert_eq!(s.escrow(keccak256(b"shop.example")).call().await.unwrap(), d.fee_units(0.3), "held through the window");
        chain::mine_epochs(&p, chain::DEVNET_EPOCH_BLOCKS, d.escrow_wait + 1).await.unwrap();
        let sp = as_signer(owner_signer(&site).unwrap()).await.unwrap();
        async {
            let _ = crate::rpc::mined!(Domains::new(d.domains, &sp).releaseEscrow("shop.example".into()), "releasing the escrow");
            Ok::<(), String>(())
        }
        .await
        .unwrap();
        assert_eq!(usdc.balanceOf(site_addr).call().await.unwrap() - usdc_before, d.fee_units(0.3), "the site's 30%, paid to its bound wallet");
        // Once the binding seasons, the witnesses' passes take their answer deposits back, to their wallets.
        let seasoning = dm.SEASONING().call().await.unwrap();
        chain::mine_epochs(&p, chain::DEVNET_EPOCH_BLOCKS, seasoning).await.unwrap();
        for (w, (pledged, stake, held)) in ws.iter().zip(pledges.iter().copied()) {
            let a = owner_address(w).unwrap();
            tick(w, &d, true).await.unwrap();
            assert_eq!(dm.locked(a).call().await.unwrap(), U256::ZERO, "its deposit back once the binding seasons");
            assert_eq!(unb.balanceOf(a).call().await.unwrap(), held + stake, "paid to the wallet");
            assert_eq!(dm.pledgedOf(a).call().await.unwrap(), pledged, "the rest of the lock never moved");
        }
        // UNB asked back leaves the draws at once and comes to the wallet on the pass after Domains' wait.
        let (w0, a0) = (&ws[0], owner_address(&ws[0]).unwrap());
        let (pledged, _, _) = pledges[0];
        let before = unb.balanceOf(a0).call().await.unwrap();
        assert!(unlock(&chain, w0, unb_f(pledged) * 2.0).await.is_err(), "no more than is locked");
        unlock(&chain, w0, unb_f(pledged)).await.expect("asked back");
        assert_eq!(dm.leaving(a0).call().await.unwrap(), pledged);
        tick(w0, &d, true).await.unwrap();
        assert_eq!(dm.pledgedOf(a0).call().await.unwrap(), pledged, "not before the wait");
        assert!(!dm.witnessOf(a0).call().await.unwrap().on, "nothing left to pledge: the duty took it off the list");
        let wait = dm.UNLOCK_BLOCKS().call().await.unwrap().to::<u64>();
        chain::mine_epochs(&p, chain::DEVNET_EPOCH_BLOCKS, wait.div_ceil(chain::DEVNET_EPOCH_BLOCKS)).await.unwrap();
        tick(w0, &d, true).await.unwrap();
        assert_eq!(dm.pledgedOf(a0).call().await.unwrap(), U256::ZERO);
        assert_eq!(unb.balanceOf(a0).call().await.unwrap(), before + pledged, "withdrawn to the wallet");
        *ORIGIN.locked() = None;
    }

    /// Binds `domain` on this devnet to a new wallet by five witness nodes, as `witnesses_bind_a_site…` does step by
    /// step: the wallet's keys.
    async fn bound_on_devnet(chain: &chain::Chain, d: &Deployment, name: &str) -> unbrowse_core::MemoryStore {
        use crate::chain::*;
        let wallet = || {
            let k = unbrowse_core::MemoryStore::default();
            unbrowse_core::load_or_create(&k).unwrap();
            k
        };
        let read = ProviderBuilder::new().connect_http(url());
        let site = wallet();
        let port = serve(file_for(owner_address(&site).unwrap()));
        *ORIGIN.locked() = Some(format!("http://127.0.0.1:{port}"));
        let ws: Vec<_> = (0..5).map(|_| wallet()).collect();
        for w in &ws {
            faucet(chain, w, 2_000_000.0).await.unwrap();
            lock(chain, w, 50_000.0).await.unwrap();
        }
        for w in &ws {
            tick(w, d, true).await.unwrap();
        }
        faucet(chain, &site, 10_000.0).await.unwrap();
        request(chain, &site, name).await.unwrap();
        let p = ProviderBuilder::new().connect_http(url());
        // Past the seed window (`SEED_DELAY` and `SEED_BLOCKS` after the request), so the requester's node can draw.
        let _: serde_json::Value = p.raw_request("anvil_mine".into(), (U256::from(30u64),)).await.unwrap();
        for _ in 0..4 {
            tick(&site, d, false).await.unwrap();
            for w in &ws {
                tick(w, d, true).await.unwrap();
            }
        }
        assert_eq!(Domains::new(d.domains, &read).siteOf(name.into()).call().await.unwrap().wallet, owner_address(&site).unwrap());
        site
    }

    /// A domain witnesses bound to another wallet is re-checked on the owner's word (`domain_recheck`): the node pays
    /// exactly what `Domains.recheck` takes, `RECHECK` times the largest answer deposit still held and the fresh
    /// witnesses' fees, approved for that and taken back after, and a second re-check while one runs is refused before
    /// anything is sent. `cargo test -p unbrowse-node-app a_binding_to_another_wallet_is_re_checked -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_binding_to_another_wallet_is_re_checked_on_the_owners_word() {
        use crate::chain::*;
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("recheck-anvil");
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        let read = ProviderBuilder::new().connect_http(url());
        let dm = Domains::new(d.domains, &read);
        let _taker = bound_on_devnet(&chain, &d, "taken.example").await;
        let owner = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&owner).unwrap();
        let me = owner_address(&owner).unwrap();
        faucet(&chain, &owner, 1_000_000.0).await.unwrap();
        let (unb, usdc) = (UNB::new(d.unb, &read), USDC::new(d.usdc, &read));
        let (unb_before, usdc_before) = (unb.balanceOf(me).call().await.unwrap(), usdc.balanceOf(me).call().await.unwrap());
        let (want_unb, want_usdc) = recheck_cost(&read, &d, "taken.example").await.unwrap();
        assert!(!want_unb.is_zero() && !want_usdc.is_zero());
        recheck_on(&chain, &owner, "Taken.Example").await.expect("re-checked");
        let b = dm.bindingOf("taken.example".into()).call().await.unwrap();
        assert!(b.checking, "a re-check is under way");
        assert_eq!(unb_before - unb.balanceOf(me).call().await.unwrap(), want_unb, "exactly the UNB deposit the contract takes");
        assert_eq!(usdc_before - usdc.balanceOf(me).call().await.unwrap(), want_usdc, "and the fresh witnesses' fees");
        assert_eq!(unb.allowance(me, d.domains).call().await.unwrap(), U256::ZERO, "no allowance left");
        assert_eq!(usdc.allowance(me, d.domains).call().await.unwrap(), U256::ZERO);
        let again = recheck_on(&chain, &owner, "taken.example").await.unwrap_err();
        assert!(again.contains("already under way"), "{again}");
        *ORIGIN.locked() = None;
    }

    /// The node honours a site's own policy as the chain has it (R4.17, R2.27 (b)), read at most once an epoch: an
    /// entry under the site's floor is refused, saying the floor; a delisting takes the site's routes out of the live
    /// set; and once the binding has seasoned, a host the owner declares is the site's own.
    /// `cargo test -p unbrowse-node-app the_node_honours_a_sites_policy -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn the_node_honours_a_sites_policy_from_the_chain() {
        use crate::chain::*;
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("site-policy-anvil");
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        let site_name = "policy.example";
        let site = bound_on_devnet(&chain, &d, site_name).await;
        let p = ProviderBuilder::new().connect_http(url());
        let owner = as_signer(owner_signer(&site).unwrap()).await.unwrap();
        let dm = Domains::new(d.domains, &owner);
        let set = |floor: f64, delisted: bool, hosts: Vec<String>| {
            let dm = dm.clone();
            let d = d.clone();
            async move {
                let r = crate::rpc::mined!(dm.setSitePolicy(site_name.into(), d.usdc_units(floor), U256::ZERO, delisted, hosts), "setting the site policy");
                Ok::<bool, String>(r.status())
            }
        };
        let next_epoch = || async {
            chain::mine_epochs(&p, chain::DEVNET_EPOCH_BLOCKS, 1).await.unwrap();
        };

        // A floor, set at once by an HTTP-proven owner, and read by the node.
        assert!(set(0.5, false, vec![]).await.unwrap());
        crate::sitepolicy::refresh(&chain, site_name).await.unwrap();
        assert!(crate::sitepolicy::refuses(site_name, 0.1).is_some_and(|w| w.contains("0.5")), "under the floor, with the floor said");
        assert_eq!(crate::sitepolicy::refuses(site_name, 0.5), None);

        // A delisting is read in the next epoch, not again in this one.
        assert!(set(0.5, true, vec![]).await.unwrap());
        crate::sitepolicy::refresh(&chain, site_name).await.unwrap();
        assert!(!crate::sitepolicy::delisted(site_name), "read at most once an epoch");
        next_epoch().await;
        crate::sitepolicy::refresh(&chain, site_name).await.unwrap();
        assert!(crate::sitepolicy::delisted(site_name) && crate::sitepolicy::refuses(site_name, 1.0).is_some(), "a delisted site's routes leave the live set");

        // Hosts only once the binding has seasoned; then a declared host is the site's own.
        let host = "data.partner-of-policy.example/v1/".to_string();
        let early = async { Ok::<_, String>(crate::rpc::mined!(dm.setSitePolicy(site_name.into(), U256::ZERO, U256::ZERO, false, vec![host.clone()]), "declaring a host early")) }.await;
        assert!(early.is_err() || !early.unwrap().status(), "no hosts before seasoning");
        let seasoning = Domains::new(d.domains, &p).SEASONING().call().await.unwrap();
        chain::mine_epochs(&p, chain::DEVNET_EPOCH_BLOCKS, seasoning).await.unwrap();
        assert!(set(0.0, false, vec![host]).await.unwrap());
        crate::sitepolicy::refresh(&chain, site_name).await.unwrap();
        let declared = |u: &str| crate::sitepolicy::declares(site_name, &url::Url::parse(u).unwrap());
        assert!(declared("https://data.partner-of-policy.example/v1/items"));
        assert!(!declared("https://data.partner-of-policy.example/v2/items"));
        assert!(!crate::sitepolicy::delisted(site_name), "the owner listed its routes again");
        *ORIGIN.locked() = None;
    }

}
