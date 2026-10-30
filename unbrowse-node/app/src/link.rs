//! The owner's wallet, linked to this node. The owner signs in with Privy on the website, in their own browser (the
//! window's page is served from a scheme Privy can't trust, and a webview is no place for an email or social sign-in),
//! and the wallet Privy keeps for them signs one message naming this node's key and a nonce only this node made. The
//! site holds that signature for a few minutes under the nonce; the node collects it, checks it recovers to the owner
//! it names, and keeps it. The wallet stays the owner's: the node holds a signature, never a key.
//!
//! The same sign-in starts the node's sponsored actions. On a live chain, when the node's key can't pay its gas, the
//! page is opened with `&sponsor=<chain id>`: once the link is signed, the page signs the owner up with the site's
//! sponsor, with the owner's Privy tokens, which the node never sees. The sponsor pays the gas of the node's first three
//! writes (its identity, its metadata, its first deposit) and, once the owner has funded the node's own $5.00 deposit,
//! grants $0.10 of trial credit (`sponsor::credit_tick`). No USDC the owner could spend reaches the node. The node then
//! reads the sponsor's terms, has its key delegated to the network's account contract (`sponsor::delegate`), waits a
//! bounded time for the chain to show it, and carries on with what was waiting on gas: registering its identity and
//! saying where it is, each paid by the sponsor (`sponsor::relay`). Everything after its three writes it pays itself.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use alloy::primitives::{Address, Signature};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{store, St};

/// How long a sign-in in the browser is waited for.
const WAIT: Duration = Duration::from_secs(15 * 60);
/// How long the sponsored start is waited for once the link is signed: the page signs the owner up after the link,
/// and the sponsor's delegation is mined in seconds.
const FUNDS_WAIT: Duration = Duration::from_secs(10 * 60);

/// Woken when the node's writes can be paid (its key is set up for sponsored writes), so whatever waits on gas tries
/// again at once rather than at its next retry.
pub static FUNDED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The websites, in the order tried: each serves the sign-in page and the short-lived relay it hands the signature back
/// through, takes the node's events, and runs the sponsor (`{site}/sponsor`). UNBROWSE_SITE at run time puts one first, then the one the build names
/// (`build_config::site`), then the public sites.
pub fn sites() -> Vec<String> {
    sites_from(std::env::var("UNBROWSE_SITE").ok().as_deref(), crate::build_config::site())
}

fn sites_from(env: Option<&str>, built: Option<&str>) -> Vec<String> {
    let mut all: Vec<String> = env.into_iter().chain(built).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    all.extend(["https://unbrowse.ai".to_string(), "https://unbrowse.si".to_string()]);
    all.iter_mut().for_each(|s| *s = s.trim_end_matches('/').to_string());
    let mut seen = std::collections::HashSet::new();
    all.retain(|s| seen.insert(s.clone()));
    all
}

/// The sign-in page for this node and nonce, signing the owner up with the sponsor on chain `sponsor`. All in the
/// fragment: the page reads it, and it never reaches a server's log.
pub fn page(site: &str, node: &str, nonce: &str, sponsor: Option<u64>) -> String {
    let sponsor = sponsor.map(|id| format!("&sponsor={id}")).unwrap_or_default();
    format!("{site}/link/#node={}&nonce={nonce}{sponsor}", node.to_lowercase())
}

/// The first site whose sign-in page answers; the first site when none does, so the owner sees why in the browser.
async fn reachable_site() -> String {
    let client = reqwest::Client::new();
    let all = sites();
    for site in &all {
        let got = client.get(format!("{site}/link/")).timeout(Duration::from_secs(5)).send().await;
        if got.is_ok_and(|r| r.status().is_success()) {
            return site.clone();
        }
    }
    all[0].clone()
}

/// A link the owner's wallet signed: the proof, kept so anything the node sends can carry it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Link {
    pub owner: String,
    pub nonce: String,
    pub signature: String,
    pub linked: u64,
}

/// What the owner's wallet signs. Addresses are lowercase, so the page, the node and the site's check write the same
/// bytes whatever casing each was handed.
pub fn message(node: &str, owner: &str, nonce: &str) -> String {
    format!("Unbrowse: link this node to my wallet.\n\nNode: {}\nOwner: {}\nNonce: {nonce}", node.to_lowercase(), owner.to_lowercase())
}

fn address(s: &str) -> Result<Address, String> {
    s.parse().map_err(|_| format!("not a wallet address: {s}"))
}

/// The address a 65-byte personal_sign signature over `msg` recovers to.
pub fn signer_of(msg: &str, sig_hex: &str) -> Result<Address, String> {
    let bytes = hex::decode(sig_hex.strip_prefix("0x").unwrap_or(sig_hex)).map_err(|_| "the signature isn't hex")?;
    if bytes.len() != 65 {
        return Err(format!("a signature is 65 bytes, this one {}", bytes.len()));
    }
    let v = bytes[64];
    let sig = Signature::from_bytes_and_parity(&bytes[..64], if v >= 27 { v - 27 != 0 } else { v != 0 });
    sig.recover_address_from_msg(msg).map_err(|e| format!("the signature recovers no key: {e}"))
}

/// Checks that `owner` signed the link of `node` under `nonce`.
pub fn verify(node: &str, owner: &str, nonce: &str, signature: &str) -> Result<(), String> {
    let owner_addr = address(owner)?;
    address(node)?;
    if signer_of(&message(node, owner, nonce), signature)? != owner_addr {
        return Err("the signature isn't the owner's".into());
    }
    Ok(())
}

fn path() -> std::path::PathBuf {
    store::home().join("owner.json")
}

/// The link this node keeps, if the owner has signed one for the key it runs under now: a restored or replaced root
/// key is another node, and the link names the old one.
pub fn load(node: &str) -> Option<Link> {
    let l: Link = store::read_json(&path());
    (!l.owner.is_empty() && verify(node, &l.owner, &l.nonce, &l.signature).is_ok()).then_some(l)
}

pub fn forget() -> Result<(), String> {
    match std::fs::remove_file(path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Where the sponsored start stands, for a sign-in that asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Funds {
    /// Signed up: the node has its key set up for sponsored writes.
    Waiting,
    /// The key is set up; what waited on gas carries on, paid by the sponsor.
    Arrived,
    /// It wasn't set up in time: `error` says why (signed up before, the sponsor off or out of budget).
    TimedOut,
}

/// The sign-in under way: its nonce, when it started, why the last one failed, and the sponsored start it asked for.
#[derive(Default)]
struct Waiting {
    nonce: Option<String>,
    since: Option<Instant>,
    error: Option<String>,
    sponsor: Option<u64>,
    funds: Option<Funds>,
}

static WAITING: Mutex<Waiting> = Mutex::new(Waiting { nonce: None, since: None, error: None, sponsor: None, funds: None });

fn waiting() -> std::sync::MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// `link_status`: the linked owner, whether a sign-in is waited on, and the sponsored start it asked for.
pub fn status(node: St) -> Result<Value, String> {
    let me = crate::identity(node)?.address;
    let w = waiting();
    let on = w.nonce.is_some() && w.since.is_some_and(|t| t.elapsed() < WAIT);
    Ok(json!({ "owner": load(&me).map(|l| l.owner), "waiting": on, "error": w.error, "sponsor": w.sponsor, "funds": w.funds }))
}

/// `funding`: whether this node needs the sponsored start: on a live chain, the gas its own key has and about what a
/// write needs, when it has less (`short`, null on the devnet and whenever the key can pay), its address, what the
/// owner sends USDC to, and where it stands with the sponsor (`sponsor`): whether its key is set up for sponsored
/// writes, the writes it has left, its trial credit and the eligibility deposit that earns it.
pub async fn funding(node: St<'_>) -> Result<Value, String> {
    let short = needs_funds(node).await?;
    let live = node.chain.network().map(|n| n.name);
    let sponsor = crate::sponsor::status(&node.chain, node.key()?).await;
    let address = crate::identity(node)?.address;
    Ok(json!({ "live": live, "short": short, "funds": waiting().funds, "site": sites()[0], "address": address, "sponsor": sponsor }))
}

/// On a live chain, what the node's key lacks for gas; `None` on the devnet or when it can pay.
async fn needs_funds(node: St<'_>) -> Result<Option<crate::chain::GasShort>, String> {
    if node.chain.network().is_none() {
        return Ok(None);
    }
    crate::chain::gas_short(node.key()?).await
}

/// `link_start`: a fresh nonce, the sign-in page opened in the owner's browser, and the node waiting for what the
/// owner signs there. On a live chain where the node's key can't pay its gas, the page also signs the owner up with
/// the sponsor, and the node sets its key up for sponsored writes after the link. Starting again drops the earlier
/// wait.
pub async fn start(node: St<'_>) -> Result<Value, String> {
    let me = crate::identity(node)?.address;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let nonce = hex::encode(raw);
    // A chain that doesn't answer asks for no sponsor: the link still works, and the sign-up can be asked for again.
    let sponsor = needs_funds(node).await.ok().flatten().map(|g| g.chain_id);
    // The relay is the page's own site, so the node waits on the site it opened, and its sponsor is that site's.
    let site = reachable_site().await;
    if sponsor.is_some() {
        crate::sponsor::remember_site(&site);
    }
    let url = page(&site, &me, &nonce, sponsor);
    *waiting() = Waiting { nonce: Some(nonce.clone()), since: Some(Instant::now()), error: None, sponsor, funds: None };
    let opened = open(&url).is_ok();
    let n = node.clone();
    tokio::spawn(async move {
        let outcome = match collect(&site, &me, &nonce).await {
            Ok(link) => store::write_json(&path(), &link).map(|_| link),
            Err(e) => Err(e),
        };
        let linked = outcome.is_ok();
        {
            let mut w = waiting();
            if w.nonce.as_deref() != Some(&nonce) {
                return; // a newer sign-in took over
            }
            *w = Waiting { error: outcome.err(), sponsor, funds: (linked && sponsor.is_some()).then_some(Funds::Waiting), ..Waiting::default() };
        }
        if linked {
            tell(&n, "owner_linked");
        }
        n.events.emit("identity", ());
        if linked && sponsor.is_some() {
            let set_up = match n.key() {
                Ok(keys) => crate::sponsor::delegate(keys, FUNDS_WAIT).await,
                Err(e) => Err(e),
            };
            {
                let mut w = waiting();
                if w.nonce.is_none() && w.funds == Some(Funds::Waiting) {
                    w.funds = Some(if set_up.is_ok() { Funds::Arrived } else { Funds::TimedOut });
                    w.error = set_up.as_ref().err().cloned();
                }
            }
            if set_up.is_ok() {
                funded(&n);
            }
            n.events.emit("chain", ());
        }
    });
    Ok(json!({ "url": url, "opened": opened, "sponsor": sponsor }))
}

/// The node's key is set up for sponsored writes: what waited on gas tries again now.
fn funded(node: St) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "Node".into(),
        site: String::new(),
        what: "Sponsored actions are on".into(),
        kind: "deposit".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some("The network pays the gas of this node's first three writes: its identity, its metadata, and its first deposit. Send it 5 USDC of your own for that deposit, which stays yours as your agents' call deposit, and it gets 0.10 USDC of trial credit. Everything after the three needs your own gas".into()),
    });
    crate::autolist::retry_now();
    FUNDED.notify_waiters();
    node.events.emit("activity", ());
}

/// `unlink`: forgets the owner's signature. The owner's wallet is untouched; signing in again links it again.
pub fn unlink(node: St) -> Result<Value, String> {
    tell(node, "owner_unlinked");
    forget()?;
    node.events.emit("identity", ());
    Ok(json!({}))
}

/// Tells the site an event of a linked owner's node (`node_started`, `owner_linked`, `owner_unlinked`), signed by the
/// node's key and carrying the owner's link, so the site counts only what a node really sent and reads whose it is.
/// Only for a node whose owner linked it, since the owner told the site who they are by signing in, and only while
/// the node's telemetry is on (`telemetry.rs`; its own events stay anonymous). Never a site, route or input. Sent in
/// the background: nothing waits on it and nothing fails because of it.
pub fn tell(node: St, ev: &str) {
    if !crate::telemetry::on() {
        return;
    }
    let body = match signed(node, ev) {
        Ok(Some(b)) => b,
        Ok(None) => return,
        Err(e) => return eprintln!("link: {e}"),
    };
    // To the first site that answers at all; one that answers and refuses isn't asked again elsewhere.
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        for site in sites() {
            if client.post(format!("{site}/t")).json(&body).timeout(Duration::from_secs(10)).send().await.is_ok() {
                return;
            }
        }
    });
}

/// The event as the site reads it, `e` the exact text the node's key signed; `None` for a node no owner linked.
fn signed(node: St, ev: &str) -> Result<Option<Value>, String> {
    use alloy::signers::SignerSync;
    let me = crate::identity(node)?.address;
    let Some(l) = load(&me) else { return Ok(None) };
    let e = json!({ "ev": ev, "node": me.to_lowercase(), "ts": store::now(), "v": node.info.version, "os": std::env::consts::OS, "p": {} }).to_string();
    let sig = crate::chain::owner_signer(node.key()?)?.sign_message_sync(e.as_bytes()).map_err(|e| e.to_string())?;
    let link = json!({ "owner": l.owner.to_lowercase(), "nonce": l.nonce, "sig": l.signature });
    Ok(Some(json!({ "e": e, "sig": format!("0x{}", hex::encode(sig.as_bytes())), "link": link })))
}

#[derive(Deserialize)]
struct Signed {
    owner: String,
    signature: String,
}

/// Asks the site for what the owner signed under `nonce` until it's there, the wait runs out, or a newer sign-in
/// takes over, and checks it.
async fn collect(site: &str, me: &str, nonce: &str) -> Result<Link, String> {
    let client = reqwest::Client::new();
    let started = Instant::now();
    while started.elapsed() < WAIT {
        if waiting().nonce.as_deref() != Some(nonce) {
            return Err("a newer sign-in took over".into());
        }
        let got = client.get(format!("{site}/relay/{nonce}")).timeout(Duration::from_secs(10)).send().await;
        if let Some(r) = got.ok().filter(|r| r.status().is_success()) {
            let s: Signed = r.json().await.map_err(|e| format!("the site's answer: {e}"))?;
            verify(me, &s.owner, nonce, &s.signature)?;
            return Ok(Link { owner: address(&s.owner)?.to_checksum(None), nonce: nonce.into(), signature: s.signature, linked: store::now() });
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err("the sign-in wasn't finished in 15 minutes; start it again".into())
}

/// Opens `url` in the owner's default browser. A test's node opens nothing: the test is the browser.
fn open(url: &str) -> std::io::Result<()> {
    if cfg!(test) {
        return Err(std::io::Error::other("a test opens no browser"));
    }
    let mut c = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    c.arg(url).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::signers::local::PrivateKeySigner;
    use alloy::signers::SignerSync;

    fn signed(owner: &PrivateKeySigner, node: &str, nonce: &str) -> String {
        let sig = owner.sign_message_sync(message(node, &owner.address().to_string(), nonce).as_bytes()).unwrap();
        format!("0x{}", hex::encode(sig.as_bytes()))
    }

    #[test]
    fn the_owners_signature_links_the_node_it_names() {
        let owner = PrivateKeySigner::random();
        let node = PrivateKeySigner::random().address().to_string();
        let sig = signed(&owner, &node, "ab12");
        assert!(verify(&node, &owner.address().to_string(), "ab12", &sig).is_ok());
        // Casing is not part of what was signed.
        assert!(verify(&node.to_lowercase(), &owner.address().to_string().to_uppercase().replacen("0X", "0x", 1), "ab12", &sig).is_ok());
    }

    /// Signed in a browser with viem's signMessage over the sign-in page's text (the site's src/link/message.ts), keys
    /// 0x11…11 for the node and 0x22…22 for the owner: the page and the node write the same message.
    #[test]
    fn a_link_the_sign_in_page_signed_checks_here() {
        let sig = "0x52c571f1bbbad0dbfe6c5620a917643776d1315dbc4d2a062ab814673e5512f5225121b56ab039fb1f8a6ce0920b1323f9e3c6b0d9ca86d255bafbf5705c74a41c";
        assert!(verify("0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A", "0x1563915e194D8CfBA1943570603F7606A3115508", "0123456789abcdef0123456789abcdef", sig).is_ok());
    }

    /// The node asks the relay until the owner has signed, then takes the link only if it checks.
    #[tokio::test]
    async fn the_node_collects_what_the_owner_signed_once_it_is_there() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let owner = PrivateKeySigner::random();
        let node = PrivateKeySigner::random().address().to_string();
        let nonce = "00112233445566778899aabbccddeeff";
        let body = json!({ "owner": owner.address().to_string(), "signature": signed(&owner, &node, nonce) });
        let asked = Arc::new(AtomicUsize::new(0));
        let a = asked.clone();
        // Not signed yet on the first ask; signed from the second.
        let app = axum::Router::new().route(
            "/relay/{nonce}",
            axum::routing::get(move || {
                let (a, body) = (a.clone(), body.clone());
                async move {
                    if a.fetch_add(1, Ordering::SeqCst) == 0 { Err(axum::http::StatusCode::NOT_FOUND) } else { Ok(axum::Json(body)) }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        waiting().nonce = Some(nonce.into());
        let link = collect(&site, &node, nonce).await.unwrap();
        assert_eq!(link.owner, owner.address().to_checksum(None));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // A relay answering for another node's link is refused.
        let other = PrivateKeySigner::random().address().to_string();
        assert!(collect(&site, &other, nonce).await.is_err());
        *waiting() = Waiting::default();
    }

    // The whole sponsored start, from the sign-in to the identity and a listing paid by the sponsor, is
    // `sponsor::tests::a_node_with_no_gas_starts_through_the_sponsor`.

    /// UNBROWSE_SITE at run time goes first, then the build's site, then the public ones, each once.
    #[test]
    fn the_site_set_at_run_time_then_the_builds_come_first() {
        assert_eq!(sites_from(None, None), ["https://unbrowse.ai", "https://unbrowse.si"]);
        assert_eq!(sites_from(None, Some("https://staging.unbrowse.ai/")), ["https://staging.unbrowse.ai", "https://unbrowse.ai", "https://unbrowse.si"]);
        assert_eq!(sites_from(Some("http://127.0.0.1:8787"), Some("https://staging.unbrowse.ai")), ["http://127.0.0.1:8787", "https://staging.unbrowse.ai", "https://unbrowse.ai", "https://unbrowse.si"]);
        assert_eq!(sites_from(Some("https://unbrowse.ai"), None), ["https://unbrowse.ai", "https://unbrowse.si"], "each once");
        assert_eq!(sites_from(Some(""), None).len(), 2, "an empty one is none");
    }

    /// The page signs the owner up with the sponsor only when told the chain, and all of it rides in the fragment.
    #[test]
    fn the_sponsor_is_asked_for_in_the_fragment_only_when_the_node_needs_it() {
        let node = "0xAbC0000000000000000000000000000000000001";
        assert_eq!(page("https://unbrowse.ai", node, "n1", None), "https://unbrowse.ai/link/#node=0xabc0000000000000000000000000000000000001&nonce=n1");
        let with = page("https://unbrowse.ai", node, "n1", Some(5042002));
        assert_eq!(with, "https://unbrowse.ai/link/#node=0xabc0000000000000000000000000000000000001&nonce=n1&sponsor=5042002");
        assert!(!with.split('#').next().unwrap().contains("sponsor"), "nothing of it before the fragment");
        assert!(!with.contains("grant"), "no grant is asked for: a new owner is never sent USDC to spend");
    }

    #[test]
    fn a_link_for_another_node_nonce_or_owner_is_refused() {
        let owner = PrivateKeySigner::random();
        let node = PrivateKeySigner::random().address().to_string();
        let other = PrivateKeySigner::random().address().to_string();
        let sig = signed(&owner, &node, "ab12");
        assert!(verify(&other, &owner.address().to_string(), "ab12", &sig).is_err(), "another node");
        assert!(verify(&node, &owner.address().to_string(), "cd34", &sig).is_err(), "another nonce");
        assert!(verify(&node, &other, "ab12", &sig).is_err(), "someone else named as owner");
        assert!(verify(&node, &owner.address().to_string(), "ab12", "0x1234").is_err(), "not a signature");
    }
}
