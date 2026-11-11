//! Leaked credentials (protocol R6.36, spec §73.7): prevent, detect, prove without revealing, take down.
//!
//! - **Prevent.** `recipe::of_route` runs the pinned detector on the exact bytes a listing would publish and refuses a
//!   recipe it flags; `list_route` calls it before anything is written to the chain.
//! - **Detect.** Every body this node fetches is scanned before it is run or kept (`share::fetch`). A flagged body is
//!   set aside, never run, and recorded here as a finding.
//! - **Prove.** A finding is proven in zero knowledge by the leak prover (`unbrowse-leak-prover`, an SP1 program):
//!   the body is its private input, and its public values are the body's SHA-256, the pattern and the detector
//!   version. The node commits to the proof, waits out the reveal delay, and reveals it to the fraud court.
//! - **Take down.** On a `Leaked` event, or a `SkillCallsSite` one (a skill proven to call a website, R6.15 (c), which
//!   takes its author's entries on the route down the same way), the node stops serving and seeding the body, drops
//!   it, withdraws its provider record, and never pays for the entry again.


use std::collections::BTreeSet;
use std::path::PathBuf;

use alloy::primitives::{Address, FixedBytes};
use serde::{Deserialize, Serialize};

use crate::listing::SignedListing;
use crate::store::{self, Activity};
use crate::{chain, recipe, Node};
use crate::sync::Locked;

/// What the node does with a leak it found, kept on disk (`leaks/findings.json`), one record per body.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Finding {
    pub content_id: String,
    pub pattern: u32,
    /// The listing that names the body, with its contributor's signature: what ties the proof to the leaker.
    pub listing: Option<SignedListing>,
    /// The same listing with its place in a posted root: what credits its entry on the chain when no claim has (a
    /// leaked body nobody paid for still has a contributor to prove against, R2.18).
    #[serde(default)]
    pub proven: Option<crate::listing::Proven>,
    pub found_at: u64,
    /// The commitment's transaction and the epoch it was mined in.
    pub committed: Option<(String, u64)>,
    /// The proof, once the prover made it: the leak program's public values and the proof bytes, both hex. Nothing of
    /// the body is in either.
    pub proof: Option<Proved>,
    pub revealed: Option<String>,
    pub closed: Option<String>,
    /// Why the last step failed, or what the owner must do.
    pub waiting: Option<String>,
}

/// What this node knows of leaks: its findings, the bodies proven to leak, and the last block read for proofs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Leaks {
    pub findings: Vec<Finding>,
    pub taken_down: BTreeSet<String>,
    pub read_to: u64,
    /// The Settlement `read_to` counts blocks of. This file serves every network and deployment the home runs on, and a
    /// block number means nothing on another; none in a file from before it was kept.
    #[serde(default)]
    pub read_of: Address,
}

/// Where to read proofs from on the deployment at `settlement`: past the last block read if that was this deployment's,
/// or from its start. A body proven to leak is taken down on every node (R6.36), so reading again is safe and a proof
/// skipped isn't: `take_down` of a body already down changes nothing.
fn read_from(l: &Leaks, settlement: Address) -> u64 {
    if l.read_of == settlement {
        l.read_to + 1
    } else {
        0
    }
}

fn dir() -> PathBuf {
    store::home().join("leaks")
}

fn path() -> PathBuf {
    dir().join("leaks.json")
}

pub fn load() -> Leaks {
    store::read_json(&path(), &unbrowse_files::LEAKS)
}

/// One change to the record at a time: the pass, the prover's thread, a found body and a takedown all change it, and one
/// that wrote back what it read before another's change would lose that change, a finished proof among them.
static RECORD: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Changes the record as the file holds it now, and keeps it.
fn edit<T>(change: impl FnOnce(&mut Leaks) -> T) -> T {
    let _one = RECORD.locked();
    let mut l = load();
    let out = change(&mut l);
    if let Err(e) = store::write_json(&path(), &unbrowse_files::LEAKS, &l) {
        eprintln!("leaks: couldn't keep the record: {e}");
    }
    out
}

/// How many times a failed proof is tried, a pass apart, before the node stops and says so. A proof takes a machine's
/// whole attention for minutes, and a body or a prover that fails once mostly fails the same way again.
const PROOF_TRIES: u32 = 3;

/// The prover's failures this run, by content identifier. Kept in memory on purpose: a new prover or a restart is what
/// changes the answer, so a restart tries again.
static FAILED_PROOFS: std::sync::Mutex<std::collections::BTreeMap<String, u32>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Whether the prover runs on a finding that has failed `failed` times.
fn prove_due(failed: u32) -> bool {
    failed < PROOF_TRIES
}

fn failed_proofs(content_id: &str) -> u32 {
    FAILED_PROOFS.locked().get(content_id).copied().unwrap_or(0)
}

/// Drops the body kept to prove `content_id`, and any proof file beside it: past a finding's end nothing needs the
/// credential on this machine.
fn drop_kept_body(content_id: &str) {
    if let Some(p) = body_path(content_id) {
        let _ = std::fs::remove_file(p.with_extension("proof.json"));
        let _ = std::fs::remove_file(p);
    }
}

/// The body kept to prove a finding: on this machine only, private, deleted once the proof is revealed.
fn body_path(content_id: &str) -> Option<PathBuf> {
    let hex = content_id.strip_prefix(recipe::HASH_PREFIX)?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| dir().join(format!("{hex}.body")))
}

/// Whether the body `content_id` names was proven to leak: it is never fetched, run, served or paid for again (R7.20).
pub fn taken_down(content_id: &str) -> bool {
    load().taken_down.contains(content_id)
}

fn note(what: String, result: &str, note: Option<String>, site: &str) {
    store::log_activity(&Activity {
        at: store::now(),
        who: "Node".into(),
        site: site.into(),
        what,
        kind: "fraud".into(),
        result: result.into(),
        ms: None,
        unb: None,
        tx: None,
        note,
    });
}

/// The digest a content identifier names.
fn digest_of(content_id: &str) -> Option<FixedBytes<32>> {
    content_id.strip_prefix(recipe::HASH_PREFIX)?.parse().ok()
}

/// A fetched body the detector flagged (R6.36, detect): it is set aside and never run or kept, the owner is told, and
/// the finding is recorded with the listing that names it so it can be proven. The body is kept, privately, only to
/// prove it; it never leaves this machine (no remote prover is ever used: that would hand the credential over).
pub fn found(node: &Node, proven: &crate::listing::Proven, body: &[u8], hit: unbrowse_detector::Hit) {
    let listing = &proven.listing;
    let content_id = listing.content_id.clone();
    let name = unbrowse_detector::pattern(hit.pattern).map(|p| p.name).unwrap_or("a credential");
    node.share.set_aside(&content_id, &format!("the credential detector found {name} in it: never run, kept or paid for"));
    let waiting = prover().is_none().then(|| PROVE_AND_REPORT.to_string());
    let fresh = edit(|l| {
        if l.findings.iter().any(|f| f.content_id == content_id) || l.taken_down.contains(&content_id) {
            return false;
        }
        if let Some(p) = body_path(&content_id) {
            let _ = std::fs::create_dir_all(dir());
            if let Err(e) = unbrowse_files::private::write(&p, body) {
                eprintln!("leaks: couldn't keep the body to prove: {e}");
            }
        }
        l.findings.push(Finding { content_id: content_id.clone(), pattern: hit.pattern, listing: Some(listing.clone()), proven: Some(proven.clone()), found_at: store::now(), waiting: waiting.clone(), ..Default::default() });
        true
    });
    if !fresh {
        return;
    }
    note(
        format!("Found a leaked credential ({name}) in a route body"),
        "declined",
        Some(waiting.unwrap_or_else(|| "It isn't run or paid for. This node commits to a proof now and reveals it next epoch".into())),
        &listing.site,
    );
}

/// What the owner is offered when this node has no prover: proving needs the prover add-on, which the node fetches
/// only when the owner asks for it.
pub const PROVE_AND_REPORT: &str = "It isn't run or paid for. Prove and report (downloads the prover): install the leak prover add-on, and this node proves the leak on this machine and reports it for the reporter's share";

/// The leak prover, if this machine has it: `UNBROWSE_LEAK_PROVER`, else the add-on in `~/.unbrowse/tools`. The default
/// node ships without it (no SP1 toolchain, no Go, nothing to install), and fetches it only when its owner chooses to
/// prove a leak it found.
pub fn prover() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("UNBROWSE_LEAK_PROVER").map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    let p = store::home().join("tools").join("unbrowse-leak-prover");
    p.is_file().then_some(p)
}

/// Proofs being made now, by content identifier: the prover runs on its own thread, and a pass doesn't wait for it.
static PROVING: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());

/// Runs the prover on a finding's body, in the background, writing the proof's JSON beside it.
fn start_proving(prover: PathBuf, f: &Finding, mock: bool) {
    let Some(body) = body_path(&f.content_id) else { return };
    if !PROVING.locked().insert(f.content_id.clone()) {
        return;
    }
    let (content_id, k) = (f.content_id.clone(), f.pattern);
    std::thread::spawn(move || {
        let out = body.with_extension("proof.json");
        let mut cmd = std::process::Command::new(&prover);
        cmd.arg("prove").arg("--body").arg(&body).arg("--pattern").arg(k.to_string()).arg("--out").arg(&out);
        if mock {
            cmd.arg("--mock");
        }
        let started = std::time::Instant::now();
        let ran = cmd.output();
        update_finding(&content_id, &mut |f| {
            let why = match &ran {
                // The prover's own file is read once into the record and removed: the record is the one this node keeps.
                Ok(o) if o.status.success() && out.is_file() => match std::fs::read(&out).ok().and_then(|b| serde_json::from_slice::<Proved>(&b).ok()) {
                    Some(p) => {
                        f.proof = Some(p);
                        f.waiting = None;
                        FAILED_PROOFS.locked().remove(&content_id);
                        let _ = std::fs::remove_file(&out);
                        eprintln!("leaks: proved {content_id} in {} ms", started.elapsed().as_millis());
                        return;
                    }
                    None => "the prover's output doesn't read".to_string(),
                },
                Ok(o) => format!("the prover failed: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")),
                Err(e) => format!("the prover didn't start: {e}"),
            };
            let failed = {
                let mut all = FAILED_PROOFS.locked();
                let n = all.entry(content_id.clone()).or_default();
                *n += 1;
                *n
            };
            f.waiting = Some(match prove_due(failed) {
                true => why,
                false => format!("{why}. It failed {PROOF_TRIES} times, so the node stopped trying: it tries again at its next start"),
            });
        });
        PROVING.locked().remove(&content_id);
    });
}

/// A leak proof as the prover writes it, and as the record keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Proved {
    pub public_values: String,
    pub proof: String,
}

/// One pass over the leaks, from the node's background loop: take down what the chain proved since the last pass,
/// then move each finding along, commit, prove, reveal (from the epoch after its commitment) and close (once its
/// window is over, which pays the reporter's share).
pub async fn pass(node: &Node) {
    if node.chain.deployed().is_err() {
        return;
    }
    takedowns(node).await;
    let Ok(keys) = node.key() else { return };
    let Ok(epoch) = chain::current_epoch(&node.chain).await else { return };
    let mock = chain::leak_verifier_is_mock(&node.chain).await.unwrap_or(false);
    let findings = load().findings;
    for f in findings.into_iter().filter(|f| f.closed.is_none()) {
        let Some(digest) = digest_of(&f.content_id) else { continue };
        let Some(listing) = f.listing.clone() else { continue };
        let update = |change: &dyn Fn(&mut Finding)| update_finding(&f.content_id, &mut |x| change(x));
        // Proven already, by this node or another: close it once its window is over.
        if let Ok(Some((opened, closed))) = chain::leak_case(&node.chain, digest).await {
            if closed || f.revealed.is_none() && f.committed.is_none() {
                update(&|x| x.closed = Some("closed by another".into()));
                // Nothing of this node's will prove it now, so the credential doesn't stay here.
                drop_kept_body(&f.content_id);
                continue;
            }
            if f.revealed.is_some() || f.committed.is_some() {
                // The share is paid once no earlier commitment can still be revealed: `claims.vest` after the first reveal.
                if epoch > opened + chain::VEST_EPOCHS {
                    match chain::leak_close(&node.chain, keys, digest).await {
                        Ok(tx) => update(&|x| x.closed = Some(tx.clone())),
                        Err(e) => update(&|x| x.waiting = Some(e.clone())),
                    }
                } else if f.revealed.is_none() {
                    // Another revealed first: an earlier commitment of ours is still revealed, to name it.
                    reveal(node, keys, &f, &listing).await;
                }
                continue;
            }
        }
        let Some(prover) = prover() else {
            update(&|x| x.waiting = Some(PROVE_AND_REPORT.into()));
            continue;
        };
        // The commitment binds the proof it will reveal, so the proof comes first.
        let Some(proof) = f.proof.clone() else {
            if prove_due(failed_proofs(&f.content_id)) {
                start_proving(prover, &f, mock);
            }
            continue;
        };
        if f.committed.is_none() {
            match chain::leak_commit(&node.chain, keys, digest, &proof.public_values, &proof.proof).await {
                Ok(tx) => update(&|x| x.committed = Some((tx.clone(), epoch))),
                Err(e) => update(&|x| x.waiting = Some(e.clone())),
            }
            continue;
        }
        if f.committed.as_ref().is_some_and(|(_, at)| epoch > *at) {
            reveal(node, keys, &f, &listing).await;
        }
    }
}

/// Changes the kept record of the finding about `content_id`.
fn update_finding(content_id: &str, change: &mut dyn FnMut(&mut Finding)) {
    edit(|l| {
        if let Some(x) = l.findings.iter_mut().find(|x| x.content_id == content_id) {
            change(x);
        }
    })
}

async fn reveal(node: &Node, keys: &(dyn unbrowse_core::KeyStore + Send + Sync), f: &Finding, listing: &SignedListing) {
    let update = |change: &dyn Fn(&mut Finding)| update_finding(&f.content_id, &mut |x| change(x));
    let Some(proof) = f.proof.clone() else { return };
    let l = chain::ProofListing {
        route_id: listing.route_id.clone(),
        site: listing.site.clone(),
        content_id: listing.content_id.clone(),
        agent_id: listing.agent_id.clone(),
        version: listing.version,
        supersedes: listing.supersedes.clone().unwrap_or_default(),
        terms: format!("{:#x}", listing.terms_hash()),
    };
    // A body no claim credited has no entry on the chain yet: showing its signed, rooted listing credits it to its
    // contributor first (anyone may, `Listings.show`), so the court has an entry to forfeit and take down.
    if let Some(p) = &f.proven {
        let entry = chain::content_entry_id(&f.content_id);
        if matches!(chain::entry_by_hash(&node.chain, entry).await, Ok(None)) {
            if let Err(e) = chain::show_listing(&node.chain, keys, p).await {
                update(&|x| x.waiting = Some(format!("crediting the listing first: {e}")));
                return;
            }
        }
    }
    match chain::leak_reveal(&node.chain, keys, &l, &listing.sig, &proof.public_values, &proof.proof).await {
        Ok(tx) => {
            update(&|x| {
                x.revealed = Some(tx.clone());
                x.waiting = None;
            });
            // Proven: the body is no longer needed here.
            drop_kept_body(&f.content_id);
        }
        Err(e) => update(&|x| x.waiting = Some(e.clone())),
    }
}

/// Acts on every leak the chain proved since the last pass (R6.36, R7.20): the body is taken down here, whoever proved
/// it and whoever listed it.
async fn takedowns(node: &Node) {
    let Ok(d) = node.chain.deployed() else { return };
    let from = read_from(&load(), d.settlement);
    let Ok((events, to)) = chain::leaks_since(&node.chain, from).await else { return };
    for ev in &events {
        take_down(node, &format!("{}{}", recipe::HASH_PREFIX, alloy::hex::encode(ev.digest)), ev).await;
    }
    edit(|l| {
        l.read_to = to;
        l.read_of = d.settlement;
    });
}

/// Takes the body `content_id` down: never fetched, run, served, seeded or paid for again. Its kept copy is dropped,
/// its provider record withdrawn, the routes this node runs from it are forgotten, and a listing of this node's own of
/// it is marked no longer live (its contributor must rotate the credential and list a clean body under a new route).
pub async fn take_down(node: &Node, content_id: &str, ev: &chain::LeakEvent) {
    let fresh = edit(|l| l.taken_down.insert(content_id.to_string()));
    // Proven, by whoever: a body kept to prove it has done its work.
    drop_kept_body(content_id);
    node.share.set_aside(content_id, if ev.skill { "a skill proven to call a website: taken down" } else { "proven to leak a credential: taken down" });
    recipe::drop_body(content_id);
    if let Some(net) = node.net.get() {
        let _ = net.stop_providing_body(content_id).await;
    }
    let mut site = String::new();
    for r in store::load_routes() {
        if r.fetched.as_ref().is_some_and(|f| f.content_id == content_id) {
            site = r.site.clone();
            let _ = store::delete_route(&r.id);
        } else if r.listing.as_ref().is_some_and(|x| x.entry_id.parse::<FixedBytes<32>>().ok() == Some(ev.entry)) {
            site = r.site.clone();
            let _ = store::update_route(&r.id, |r| {
                if let Some(x) = r.listing.as_mut() {
                    x.live = false;
                }
            });
        }
    }
    if fresh && ev.skill {
        let mine = chain::owner_address(node.keys.as_ref()).ok() == Some(ev.leaker);
        let what = if mine { "It was this node's own listing: list the workflow as a route of its site instead" } else { "Its author's bond was forfeited" };
        note("Took down a skill proven to call a website".into(), "done", Some(what.into()), &site);
    } else if fresh {
        let mine = chain::owner_address(node.keys.as_ref()).ok() == Some(ev.leaker);
        let rotate = if mine { "It was this node's own listing: rotate the credential now, and list a clean body" } else { "Its site's owner and the leaker were told on chain, by domain hash, to rotate it" };
        note(format!("Took down a route body proven to leak a credential (pattern {})", ev.pattern), "done", Some(rotate.into()), &site);
    }
}

/// Whether the devnet-only test flag lets this node list a recipe its own detector refuses, for a drive of the leak
/// path: `UNBROWSE_TEST_LIST_LEAKS=1`, and only on a devnet. A live network never honours it.
pub fn may_list_leaks() -> bool {
    chain::live().is_none() && std::env::var("UNBROWSE_TEST_LIST_LEAKS").is_ok_and(|v| v.trim() == "1")
}

#[cfg(test)]
mod measure {
    //! The false-positive rates the detector's README publishes, measured on this machine's real learned routes and the
    //! repository's test banks. Ignored by default: it reads `UNBROWSE_MEASURE_ROUTES` (a node's `routes` folder),
    //! `UNBROWSE_MEASURE_BODIES` (its `bodies` folder) and `UNBROWSE_MEASURE_BANKS` (the test banks), and prints counts,
    //! pattern names, field names and value shapes. It never prints a value.

    use std::collections::BTreeMap;
    use std::path::Path;

    use unbrowse_learn::{Class, Loc};

    use crate::{recipe, store};

    fn files(dir: &str) -> Vec<std::path::PathBuf> {
        let mut out: Vec<_> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect()).unwrap_or_default();
        out.sort();
        out
    }

    /// A value's shape, never the value: its length, entropy and kinds of character.
    fn shape(v: &[u8]) -> String {
        let has = |f: fn(&u8) -> bool| v.iter().any(f);
        format!(
            "len {} entropy {:.2} upper {} lower {} digit {} other {}",
            v.len(),
            unbrowse_detector::random::entropy_millibits(v) as f64 / 1000.0,
            has(u8::is_ascii_uppercase),
            has(u8::is_ascii_lowercase),
            has(u8::is_ascii_digit),
            has(|b| !b.is_ascii_alphanumeric())
        )
    }

    /// The JSON key nearest before `at`: a field's name, never its value.
    fn key_before(text: &[u8], at: usize) -> String {
        let head = &text[..at.min(text.len())];
        let Some(end) = head.windows(3).rposition(|w| w == b"\":\"" || w == b"\":{") else { return "-".into() };
        let start = head[..end].iter().rposition(|&b| b == b'"').map(|i| i + 1).unwrap_or(end);
        String::from_utf8_lossy(&head[start..end]).chars().take(48).collect()
    }

    fn token_at(text: &[u8], at: usize) -> &[u8] {
        let end = text[at..].iter().position(|b| matches!(b, b'"' | b' ' | b'&' | b';' | b',' | b'}' | b'\\')).map(|n| at + n).unwrap_or(text.len());
        &text[at..end.max(at)]
    }

    fn report(what: &str, text: &[u8], hits: &[unbrowse_detector::Hit], per: &mut BTreeMap<u32, usize>) {
        for h in hits {
            *per.entry(h.pattern).or_default() += 1;
            let p = unbrowse_detector::pattern(h.pattern).unwrap();
            println!("  hit {what}: pattern {} {} at key {:?}: {}", p.id, p.name, key_before(text, h.offset), shape(token_at(text, h.offset)));
        }
    }

    #[test]
    #[ignore = "reads a node's real routes from UNBROWSE_MEASURE_ROUTES; run by hand to measure the README's rates"]
    fn measure_false_positives() {
        let mut out = String::new();
        // ---- learned routes, compiled as they would be listed ----
        if let Ok(dir) = std::env::var("UNBROWSE_MEASURE_ROUTES") {
            let (mut total, mut unreadable, mut compiled, mut flagged) = (0, 0, 0, 0);
            let mut refused: BTreeMap<String, usize> = BTreeMap::new();
            let mut per: BTreeMap<u32, usize> = BTreeMap::new();
            let mut raw_flagged = 0;
            let mut raw_per: BTreeMap<u32, usize> = BTreeMap::new();
            let (mut header_token, mut header_token_random, mut gap, mut gap_routes) = (0, 0, 0, 0);
            for path in files(&dir) {
                total += 1;
                let text = std::fs::read(&path).unwrap_or_default();
                let raw = unbrowse_detector::scan(&text);
                if !raw.is_empty() {
                    raw_flagged += 1;
                    report(&format!("raw {}", short(&path)), &text, &raw, &mut raw_per);
                }
                let Ok(route) = unbrowse_files::ROUTE.read::<store::Route>(&text) else {
                    unreadable += 1;
                    continue;
                };
                // The fixed values with no public source a compiler keeps, by where they sit.
                let mut gap_here = false;
                for f in route.graph.steps.iter().flat_map(|s| &s.fields) {
                    if let Class::Constant { value, origin: None } = &f.class {
                        match &f.loc {
                            Loc::Header(h) => {
                                if value.len() >= 16 && value.chars().any(|c| c.is_ascii_digit()) && value.chars().any(|c| c.is_ascii_alphabetic()) && !value.contains(char::is_whitespace) {
                                    header_token += 1;
                                    println!("  old header rule {}: header {h}: {}", short(&path), shape(value.as_bytes()));
                                    if unbrowse_detector::random_value(value.as_bytes(), 20) {
                                        header_token_random += 1;
                                    }
                                }
                            }
                            Loc::Cookie(_) => {}
                            loc if unbrowse_detector::random_value(value.as_bytes(), 20) => {
                                gap += 1;
                                gap_here = true;
                                println!("  gap {}: {loc}: {}", short(&path), shape(value.as_bytes()));
                            }
                            _ => {}
                        }
                    }
                }
                gap_routes += gap_here as usize;
                match recipe::compile(&route) {
                    Err(e) => {
                        let kind = e.trim_start_matches("this route can't be shared: ").split([':', ',']).next().unwrap_or("").replace(|c: char| c.is_ascii_digit(), "#");
                        *refused.entry(kind.chars().take(70).collect()).or_default() += 1;
                    }
                    Ok(r) => {
                        compiled += 1;
                        let bytes = recipe::canonical(&r);
                        let hits = unbrowse_detector::scan(&bytes);
                        if !hits.is_empty() {
                            flagged += 1;
                            report(&short(&path), &bytes, &hits, &mut per);
                        }
                    }
                }
            }
            out += &format!("routes: {total} files, {unreadable} unreadable, {compiled} compile to a recipe, {flagged} recipes flagged\n");
            out += &format!("  recipes flagged by pattern: {per:?}\n");
            out += &format!("  raw route records flagged: {raw_flagged} of {total}, by pattern {raw_per:?}\n");
            out += &format!("  compiler refusals: {refused:#?}\n");
            out += &format!("  header constants with no source that are token-shaped (old rule): {header_token}; of them random by the detector: {header_token_random}\n");
            out += &format!("  query/path/body constants with no source that are random (R2.2 gap): {gap} in {gap_routes} routes\n");
        }
        if let Ok(dir) = std::env::var("UNBROWSE_MEASURE_BODIES") {
            let (mut n, mut flagged) = (0, 0);
            let mut per = BTreeMap::new();
            for path in std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()) {
                n += 1;
                let text = std::fs::read(&path).unwrap_or_default();
                let hits = unbrowse_detector::scan(&text);
                if !hits.is_empty() {
                    flagged += 1;
                    report(&short(&path), &text, &hits, &mut per);
                }
            }
            out += &format!("bodies: {n}, {flagged} flagged, by pattern {per:?}\n");
        }
        if let Ok(dir) = std::env::var("UNBROWSE_MEASURE_BANKS") {
            let (mut docs, mut flagged) = (0, 0);
            let mut per = BTreeMap::new();
            let mut stack = vec![std::path::PathBuf::from(dir)];
            while let Some(d) = stack.pop() {
                for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
                    if p.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    let Ok(text) = std::fs::read(&p) else { continue };
                    // A JSON bank is read entry by entry; any other file whole.
                    let entries: Vec<Vec<u8>> = match serde_json::from_slice::<serde_json::Value>(&text) {
                        Ok(serde_json::Value::Array(xs)) => xs.iter().map(|x| serde_json::to_vec(x).unwrap()).collect(),
                        Ok(serde_json::Value::Object(m)) => m.values().map(|x| serde_json::to_vec(x).unwrap()).collect(),
                        _ => vec![text],
                    };
                    for e in entries {
                        docs += 1;
                        let hits = unbrowse_detector::scan(&e);
                        if !hits.is_empty() {
                            flagged += 1;
                            report(&short(&p), &e, &hits, &mut per);
                        }
                    }
                }
            }
            out += &format!("test banks: {docs} entries, {flagged} flagged, by pattern {per:?}\n");
        }
        // ---- how often each pattern misses a made-up credential of its own format ----
        let mut misses = BTreeMap::new();
        for k in (1..=14u32).filter(|_| std::env::var_os("UNBROWSE_MEASURE_SKIP_SYNTH").is_none()) {
            let m = (0..10_000u64).filter(|&s| !unbrowse_detector::matches(unbrowse_detector::synth::body(k, s).as_bytes(), k)).count();
            misses.insert(k, m);
        }
        out += &format!("synthetic misses per 10,000 made-up credentials, by pattern: {misses:?}\n");
        println!("{out}");
    }

    /// A file named by the first characters of its name's hash, so the report names no site.
    fn short(p: &Path) -> String {
        let h = sha2::Sha256::digest(p.file_name().unwrap_or_default().as_encoded_bytes());
        hex::encode(&h[..4])
    }

    use sha2::Digest;
}

#[cfg(test)]
mod tests {
    /// A block read on one deployment says nothing of another's: the whole of it is read for proofs.
    #[test]
    fn a_read_of_one_deployment_is_no_read_of_another() {
        let (old, new) = (Address::repeat_byte(1), Address::repeat_byte(2));
        let l = Leaks { read_to: 9_000, read_of: old, ..Leaks::default() };
        assert_eq!(read_from(&l, old), 9_001, "this deployment goes on from the last block read");
        assert_eq!(read_from(&l, new), 0, "another starts over");
    }

    use super::*;
    use serde_json::{json, Value};
    use unbrowse_detector::synth;

    /// The pass, the prover's thread and a takedown all change the record: changes made at once all stay, or a finished
    /// proof is written over by what another read before it.
    #[test]
    fn changes_made_at_once_all_reach_the_record() {
        let home = store::scratch_home("leak-record");
        let ids: Vec<String> = (0..8).map(|i| format!("{}{i:064x}", recipe::HASH_PREFIX)).collect();
        edit(|l| l.findings.extend(ids.iter().map(|id| Finding { content_id: id.clone(), ..Default::default() })));
        let threads: Vec<_> = ids
            .iter()
            .cloned()
            .map(|id| {
                let home = home.clone();
                std::thread::spawn(move || {
                    store::use_home(&home);
                    for _ in 0..10 {
                        update_finding(&id, &mut |f| f.pattern += 1);
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(load().findings.iter().map(|f| f.pattern).collect::<Vec<_>>(), vec![10; 8]);
    }

    /// A proof takes the machine for minutes and a failed one mostly fails again, so it isn't tried every pass for good.
    #[test]
    fn a_proof_that_keeps_failing_stops_being_tried() {
        assert!(prove_due(0) && prove_due(PROOF_TRIES - 1));
        assert!(!prove_due(PROOF_TRIES));
    }

    /// Past a finding's end nothing needs the credential here, whoever proved it.
    #[test]
    fn a_body_kept_to_prove_goes_with_its_proof_file() {
        let _home = store::scratch_home("leak-body");
        let id = format!("{}{:064x}", recipe::HASH_PREFIX, 7);
        let body = body_path(&id).unwrap();
        std::fs::create_dir_all(dir()).unwrap();
        std::fs::write(&body, "a credential").unwrap();
        std::fs::write(body.with_extension("proof.json"), "{}").unwrap();
        drop_kept_body(&id);
        assert!(!body.exists() && !body.with_extension("proof.json").exists());
    }

    /// A route with one step that sends `value` under `loc`, kept as a fixed value of the route.
    fn route_with(loc: Value, value: &str, origin: Value) -> store::Route {
        // A value at a path segment is spelled in the address, as the learner writes it.
        let url = if loc["in"] == "path" { format!("https://api.shop.example/v1/{}", percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)) } else { "https://api.shop.example/v1/items".to_string() };
        let field = json!({ "loc": loc, "class": "constant", "value": value, "origin": origin });
        let step = json!({ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": [field],
                           "needs_browser": false, "response_shape": { "items": [{ "id": "number" }] } });
        let graph: unbrowse_learn::Graph = serde_json::from_value(json!({ "steps": [step], "provisional": false })).unwrap();
        store::Route { walk_without_fragment: true, read_by: Some(crate::store::ReadBy::current()), ..store::Route::from_graph("r1".into(), "search items".into(), "https://shop.example/".into(), graph).unwrap() }
    }

    fn public_origin() -> Value {
        json!({ "exchange": 0, "url": "https://shop.example/app.js", "at": { "from": "text", "before": "k=\"", "after": "\"" } })
    }

    /// Prevent (R2.2, R6.36): a credential in a fixed value is refused wherever it sits, with no public source (the
    /// compiler names the field) or with one (the detector reads the bytes that would be published). The reason never
    /// repeats the value.
    #[test]
    fn a_leaking_recipe_is_refused_before_listing() {
        for k in [1, 3, 5, 10, 11] {
            let t = synth::token(k, 3).unwrap();
            for loc in [json!({ "in": "query", "key": "q" }), json!({ "in": "path", "key": 1 }), json!({ "in": "json", "key": "/filter/term" })] {
                let e = recipe::of_route(&route_with(loc.clone(), &t, Value::Null)).unwrap_err();
                assert!(e.contains("carries a credential"), "pattern {k} at {loc}: {e}");
                assert!(!e.contains(&t[4..20]), "the reason never repeats the value");
                let e = recipe::of_route(&route_with(loc.clone(), &t, public_origin())).unwrap_err();
                assert!(e.starts_with(recipe::LEAK_REFUSAL), "pattern {k} at {loc}, served publicly: {e}");
            }
        }
        let v = synth::value(14, 3).unwrap();
        let e = recipe::of_route(&route_with(json!({ "in": "query", "key": "client_secret" }), &v, Value::Null)).unwrap_err();
        assert!(e.contains("secret-named-value"), "{e}");
    }

    /// The R2.2 rule reads what a value is, not that it is random: a random id under a plain name is kept, and a
    /// multipart boundary in `content-type` (every header the old token rule refused on 192 learned routes) is no
    /// session's token.
    #[test]
    fn ids_and_media_types_are_not_credentials() {
        let id = synth::value(14, 4).unwrap();
        assert!(recipe::of_route(&route_with(json!({ "in": "path", "key": 2 }), &id, Value::Null)).is_ok());
        assert!(recipe::of_route(&route_with(json!({ "in": "query", "key": "item" }), &id, Value::Null)).is_ok());
        let boundary = format!("multipart/form-data; boundary=----FormBoundary{}", &id[..16]);
        assert!(recipe::of_route(&route_with(json!({ "in": "header", "key": "content-type" }), &boundary, Value::Null)).is_ok());
        // Any other header holding a token with no public source still came from the session.
        assert!(recipe::of_route(&route_with(json!({ "in": "header", "key": "x-client" }), &id, Value::Null)).is_err());
    }

    /// The devnet drive's flag is the only way past the refusal, and it never holds on a live network or unset.
    #[test]
    fn only_the_devnet_flag_lists_a_leak() {
        let t = synth::token(5, 9).unwrap();
        let r = route_with(json!({ "in": "query", "key": "q" }), &t, Value::Null);
        assert!(recipe::of_route(&r).is_err());
        let forced = recipe::compile_with(&r, false).unwrap();
        assert!(recipe::leaks(&recipe::canonical(&forced)).is_err(), "the bytes still leak");
        if std::env::var_os("UNBROWSE_TEST_LIST_LEAKS").is_none() {
            assert!(!may_list_leaks());
        }
    }

    fn listing_of(content_id: &str) -> SignedListing {
        serde_json::from_value(json!({
            "route_id": "r1", "site": "api.shop.example", "content_id": content_id, "agent_id": "7", "version": 1, "supersedes": null,
            "terms": { "description": "search", "response": null, "price": crate::listing::Price::default() }, "sig": "0x00"
        }))
        .unwrap()
    }

    /// Detect (R6.36): a fetched body the detector flags is set aside, recorded with its listing, and kept privately to
    /// prove; with no prover on this machine the owner is offered to prove and report, and nothing is sent anywhere.
    #[test]
    fn a_found_leak_is_set_aside_and_waits_for_the_owner_to_prove_it() {
        let _home = store::scratch_home("leak-found");
        let node = crate::testchain::node("b");
        let body = synth::body(5, 1);
        let content_id = recipe::content_id(body.as_bytes());
        let hit = unbrowse_detector::scan(body.as_bytes())[0];
        let saved = std::env::var_os("UNBROWSE_LEAK_PROVER");
        std::env::set_var("UNBROWSE_LEAK_PROVER", "/nonexistent/unbrowse-leak-prover");
        let proven = crate::listing::Proven { listing: listing_of(&content_id), leaf: FixedBytes::ZERO, root: FixedBytes::ZERO, index: 0, proof: vec![] };
        found(&node, &proven, body.as_bytes(), hit);
        found(&node, &proven, body.as_bytes(), hit);
        match saved {
            Some(v) => std::env::set_var("UNBROWSE_LEAK_PROVER", v),
            None => std::env::remove_var("UNBROWSE_LEAK_PROVER"),
        }
        assert!(node.share.refused(&content_id).is_some(), "never run or kept");
        let l = load();
        assert_eq!(l.findings.len(), 1, "one finding a body");
        assert_eq!(l.findings[0].pattern, 5);
        assert!(l.findings[0].proven.is_some(), "kept with its place in a root, to credit its entry if no claim did");
        assert_eq!(l.findings[0].waiting.as_deref(), Some(PROVE_AND_REPORT));
        let kept = body_path(&content_id).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), body.as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o077, 0, "the kept body is the owner's alone");
        }
    }

    /// Take down (R7.20): on a proven leak the node drops the body, forgets the routes it ran from it, and never fetches,
    /// serves or pays for it again.
    #[tokio::test]
    async fn a_takedown_drops_the_body_and_every_route_run_from_it() {
        let _home = store::scratch_home("leak-takedown");
        let node = crate::testchain::node("b");
        let t = synth::token(5, 5).unwrap();
        let recipe = recipe::compile_with(&route_with(json!({ "in": "query", "key": "q" }), &t, Value::Null), false).unwrap();
        let bytes = recipe::canonical(&recipe);
        let content_id = recipe::save_body(&bytes).unwrap();
        let mut fetched = route_with(json!({ "in": "query", "key": "q" }), "x", Value::Null);
        fetched.id = "fetched-1".into();
        fetched.fetched = Some(store::Fetched {
            entry_id: format!("{:#x}", chain::entry_id("r1")),
            route_id: "r1".into(),
            agent_id: "7".into(),
            content_id: content_id.clone(),
            listed_as: "search".into(),
            fetched_at: 1,
        });
        store::save_route(&fetched).unwrap();
        assert!(recipe::load_body(&content_id).is_some());
        let ev = chain::LeakEvent {
            digest: digest_of(&content_id).unwrap(),
            entry: chain::entry_id("r1"),
            domain_hash: FixedBytes::ZERO,
            leaker: alloy::primitives::Address::ZERO,
            pattern: 5,
            by: alloy::primitives::Address::ZERO,
            block: 1,
            skill: false,
        };
        take_down(&node, &content_id, &ev).await;
        assert!(taken_down(&content_id));
        assert!(recipe::load_body(&content_id).is_none(), "the body is dropped");
        assert!(store::load_route("fetched-1").is_none(), "the route run from it is forgotten");
        assert!(node.share.refused(&content_id).is_some());
        let activity = std::fs::read_to_string(store::home().join("activity.jsonl")).unwrap_or_default();
        assert!(activity.contains("Took down a route body proven to leak a credential"));
    }

    /// For a devnet drive of the leak path: writes, to `UNBROWSE_DRIVE_ROUTE`, a route record whose query holds a
    /// made-up credential of pattern `UNBROWSE_DRIVE_PATTERN` (default 5) with no public source, as a careless
    /// recording would. Its own detector refuses to list it; the drive lists it with `UNBROWSE_TEST_LIST_LEAKS`.
    #[test]
    #[ignore = "writes a drive's route record; run by the drive"]
    fn drive_route_with_a_synthetic_credential() {
        let path = std::env::var("UNBROWSE_DRIVE_ROUTE").expect("UNBROWSE_DRIVE_ROUTE");
        let k: u32 = std::env::var("UNBROWSE_DRIVE_PATTERN").ok().and_then(|k| k.parse().ok()).unwrap_or(5);
        let t = synth::token(k, 2026).unwrap();
        let mut r = route_with(json!({ "in": "query", "key": "q" }), &t, Value::Null);
        r.id = "leakydrive01".into();
        r.what = "search items (drive)".into();
        std::fs::write(&path, unbrowse_files::ROUTE.to_vec(&r).unwrap()).unwrap();
        assert!(recipe::of_route(&r).is_err(), "the detector refuses it");
    }
}
