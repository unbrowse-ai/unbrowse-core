//! Unbrowse's RPC gateway (`unbrowse-rpc`, `rpc.unbrowse.ai`): Arc's JSON-RPC for the nodes of owners signed in on
//! unbrowse.ai with Privy, relayed to the provider Unbrowse pays for. Arc's public endpoints can't carry a node (one rate
//! limit an address, no block filters); a member node reads the chain here, and keeps the network's public RPC as its
//! second (`rpc::second_url`), which the gateway's operator isn't.
//!
//! The running node holds a pass its own key signed (`hold`, before its chain starts and again each day): the gateway
//! takes the pass in the path and relays only for members. A node that isn't one is refused once, and from then on it
//! reads the network's public RPC (`refuse`). `UNBROWSE_RPC` named by hand wins over both; `UNBROWSE_GATEWAY` names
//! another gateway (a staging one), and `off` turns it off.

use std::sync::RwLock;

use crate::sync::Shared;

/// The gateway every build points at.
pub const DEFAULT: &str = "https://rpc.unbrowse.ai";
/// How long a pass runs: a day, renewed every half (`RENEW`), well inside the two days the gateway takes.
pub const PASS_LIFE_S: u64 = 24 * 3600;
pub const RENEW: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

/// The pass the running node holds: the network it is for and the pass itself (`<node>.<expiry>.<signature>`).
static PASS: RwLock<Option<(String, String)>> = RwLock::new(None);
/// Why the gateway refused this node, once it has: the node reads the network's public RPC from then on.
static REFUSED: RwLock<Option<String>> = RwLock::new(None);
/// The pass the running node holds for Clef, the decision model the gateway runs for members (`clef_base`): a pass is
/// for one scope, so a chain's pass is not one for Clef.
static CLEF_PASS: RwLock<Option<String>> = RwLock::new(None);

/// When the gateway's Clef last refused a pass of this node's (401 or 403: it isn't a member, or its pass isn't one),
/// and which key's: a pass of that key leaves Clef alone for `RETAKE` from then (`clef_base`), so an owner who signs in
/// later has it within that.
static CLEF_REFUSED: RwLock<Option<Refusal>> = RwLock::new(None);

/// The scope a node signs its Clef pass for (`unbrowse-rpc/src/gate.js` `CLEF_SCOPE`).
pub const CLEF: &str = "clef";

/// The gateway's base address: `UNBROWSE_GATEWAY` when it names one (`off` or empty turns the gateway off), else
/// `DEFAULT`.
pub fn base() -> Option<String> {
    base_from(std::env::var("UNBROWSE_GATEWAY").ok().as_deref())
}

fn base_from(env: Option<&str>) -> Option<String> {
    match env.map(str::trim) {
        Some("") | Some("off") => None,
        Some(named) => Some(named.trim_end_matches('/').to_string()),
        None => Some(DEFAULT.to_string()),
    }
}

/// The message a node signs for its pass (EIP-191). The gateway reads the same text (`unbrowse-rpc/src/gate.js`
/// `passMessage`): the two must never drift apart.
pub fn pass_message(network: &str, expiry: u64) -> String {
    format!("Unbrowse RPC pass\nnetwork: {network}\nexpires: {expiry}")
}

/// A pass for `network`, signed by the node's own key, good until `expiry`.
pub fn sign(keys: &(dyn unbrowse_core::KeyStore + Sync), network: &str, expiry: u64) -> Result<String, String> {
    use alloy::signers::SignerSync;
    let signer = crate::chain::owner_signer(keys)?;
    let sig = signer.sign_message_sync(pass_message(network, expiry).as_bytes()).map_err(|e| e.to_string())?;
    Ok(format!("{:#x}.{expiry}.0x{}", signer.address(), hex::encode(sig.as_bytes())))
}

/// Signs and holds a pass for `network` for the running node, good for a day from now.
pub fn hold(keys: &(dyn unbrowse_core::KeyStore + Sync), network: &str) -> Result<(), String> {
    let pass = sign(keys, network, crate::store::now() + PASS_LIFE_S)?;
    *PASS.writing() = Some((network.to_string(), pass));
    Ok(())
}

/// Signs the running node's pass for Clef from `keys` as they are now, good for a day: whatever network the node's
/// chain runs on, or none, since membership is the node's, not its chain's. The last one signed is kept for `scrub`.
pub fn sign_clef(keys: &(dyn unbrowse_core::KeyStore + Sync)) -> Result<String, String> {
    let pass = sign(keys, CLEF, crate::store::now() + PASS_LIFE_S)?;
    *CLEF_PASS.writing() = Some(pass.clone());
    Ok(pass)
}

/// How the running node signs its Clef pass when Clef is asked (`sign_clef` over the node's key, `main::start_chain`):
/// read at each use, so a key that opens late, or another key restored in its place, is the one that signs.
type ClefSigner = Box<dyn Fn() -> Result<String, String> + Send + Sync>;
static CLEF_SIGNER: RwLock<Option<ClefSigner>> = RwLock::new(None);

/// Says how the running node signs its Clef pass (`ClefSigner`).
pub fn sign_clef_with(signer: ClefSigner) {
    *CLEF_SIGNER.writing() = Some(signer);
}

/// A refusal one service of the gateway gave one key's pass, and when.
#[derive(Clone, Debug)]
struct Refusal {
    node: String,
    at: std::time::Instant,
}

/// The refusals the running node holds, each its own service's: the chain's (`refused`, until the chain takes the node
/// again) and Clef's (`refuse_clef`).
#[derive(Clone, Debug, Default)]
struct Refusals {
    chain: Option<String>,
    clef: Option<Refusal>,
}

/// The refusals the running node holds now.
fn refusals() -> Refusals {
    Refusals { chain: refused(), clef: CLEF_REFUSED.reading().clone() }
}

/// Whether the chain's gateway refused this node: the chain's refusal alone (Clef's is Clef's: `clef_base_from`).
fn chain_refused(refusals: &Refusals) -> bool {
    refusals.chain.is_some()
}

/// Where the node's decision model asks when the node has no model key of its own (`learn::ask_clef`): the gateway's
/// Clef, with a pass the node's key signs as Clef is asked (`<base>/clef/<pass>`, the judge appending `/v1/systemone`).
/// None when the gateway is off, the key isn't open (the next ask tries again: a late unlock needs no restart), or
/// Clef refused this key's pass within `RETAKE` (it isn't a member: its owner hasn't signed in).
pub fn clef_base() -> Option<String> {
    let refusals = refusals();
    let sign = || match CLEF_SIGNER.reading().as_ref() {
        Some(signer) => signer(),
        None => Err("no key to sign with yet".to_string()),
    };
    clef_base_from(base(), &refusals, std::time::Instant::now(), sign)
}

fn clef_base_from(base: Option<String>, refusals: &Refusals, now: std::time::Instant, sign: impl FnOnce() -> Result<String, String>) -> Option<String> {
    let base = base?;
    // The key as it is now: one that opened late signs, and one that isn't open yet gives no pass this time.
    let pass = sign().ok()?;
    let node = pass.split('.').next()?.to_ascii_lowercase();
    // Clef's own refusal, of this key's pass, within RETAKE. The chain's refusal is the chain's: it never keeps Clef off.
    let refused = refusals.clef.as_ref().is_some_and(|r| r.node == node && now.saturating_duration_since(r.at) < RETAKE);
    (!refused).then(|| format!("{base}/{CLEF}/{pass}"))
}

/// The node a Clef address's pass names (`<base>/clef/<node>.<expiry>.<signature>`), if it is one.
fn clef_node(address: &str) -> Option<String> {
    let (_, rest) = address.rsplit_once(&format!("/{CLEF}/"))?;
    let pass = rest.split('/').next()?;
    let (node, _) = pass.split_once('.')?;
    (node.len() == 42 && node.starts_with("0x") && node[2..].bytes().all(|b| b.is_ascii_hexdigit())).then(|| node.to_ascii_lowercase())
}

/// Says the gateway's Clef at `address` refused the pass in it: until `RETAKE` has passed, a pass of that key asks the
/// model the node had before (`learn::ask_clef`). Another key's pass isn't refused by it, nor is the chain.
pub fn refuse_clef(address: &str) {
    if let Some(node) = clef_node(address) {
        *CLEF_REFUSED.writing() = Some(Refusal { node, at: std::time::Instant::now() });
    }
}

/// Whether the pass keeper of a chain (`main::hold_gateway_pass`) signs a pass now: none is held yet (the key hadn't
/// opened), or the one held was signed `RENEW` ago.
pub fn pass_due(signed_at: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    signed_at.is_none_or(|at| now.saturating_duration_since(at) >= RENEW)
}

/// How often the chain's pass keeper looks for the node's key while it holds no pass (`keeper_wait`): the key is read
/// from memory, so looking costs nothing.
const KEY_LOOK: std::time::Duration = std::time::Duration::from_secs(1);

/// How long the chain's pass keeper waits before its next round: a second while it holds no pass, so a key that opens
/// late is used within one, and `RETAKE` once it holds one.
pub fn keeper_wait(held: bool) -> std::time::Duration {
    if held { RETAKE } else { KEY_LOOK }
}

/// The gateway's address for `network` with the pass the node holds, unless the gateway is off, the node holds no pass
/// for that network, or the gateway has refused it.
pub fn url_for(network: &str) -> Option<String> {
    if chain_refused(&refusals()) {
        return None;
    }
    url_held(network)
}

/// The gateway's address for `network` with the pass the node holds, refused or not: what the node asks again when it
/// is off the gateway (`RETAKE`).
pub fn url_held(network: &str) -> Option<String> {
    let base = base()?;
    let held = PASS.reading().clone()?;
    (held.0 == network).then(|| format!("{base}/{network}/{}", held.1))
}

/// The gateway's captcha solver for the running node (`<base>/<network>/<pass>`, to which the solver protocol's
/// `createTask` and `getTaskResult` are joined), unless the gateway is off, the node holds no pass, or the gateway has
/// refused it. The gateway puts Unbrowse's own key in, for members only (`unbrowse-rpc/src/captcha.js`).
pub fn solver_url() -> Option<String> {
    if chain_refused(&refusals()) {
        return None;
    }
    let network = PASS.reading().as_ref().map(|(n, _)| n.clone())?;
    url_held(&network)
}

/// How often a node off the gateway (refused, or the gateway didn't answer) asks it again. An owner who signs in while
/// the node runs, on this machine or another, has it reading through the gateway within this, with no restart: until
/// 2026-11-18 a refusal held until the node restarted, so a node linked after it started was never gassed.
pub const RETAKE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Why the gateway refused this node, if it has.
pub fn refused() -> Option<String> {
    REFUSED.reading().clone()
}

/// Forgets the gateway's refusal: it took the node since.
pub fn unrefuse() {
    *REFUSED.writing() = None;
}

/// Whether `url` is the gateway's (any pass, any network).
pub fn is_gateway(url: &str) -> bool {
    base().is_some_and(|b| url.trim_end_matches('/').starts_with(&format!("{b}/")))
}

/// `url` as it may be shown or logged: the gateway's with its pass left out (a pass lets whoever holds it read through
/// the gateway as this node until it runs out), any other as it is.
pub fn shown(url: &str) -> String {
    match base() {
        Some(b) if url.starts_with(&format!("{b}/")) => {
            let rest = &url[b.len() + 1..];
            let network = rest.split('/').next().unwrap_or_default();
            format!("{b}/{network}/<pass>")
        }
        _ => url.to_string(),
    }
}

/// `text` as it may be shown or logged: the pass the node holds, and the pass segment of any gateway address in it,
/// replaced by `<pass>`. An HTTP client's error repeats the whole URL it asked, so an error from the gateway carries
/// the pass unless it goes through here (UNB-223).
pub fn scrub(text: &str) -> String {
    let held = PASS.reading().as_ref().map(|(_, pass)| pass.clone()).filter(|p| !p.is_empty());
    let text = match CLEF_PASS.reading().as_deref().filter(|p| !p.is_empty()) {
        Some(clef) => text.replace(clef, "<pass>"),
        None => text.to_string(),
    };
    scrub_with(&text, base().as_deref(), held.as_deref())
}

fn scrub_with(text: &str, base: Option<&str>, held: Option<&str>) -> String {
    let mut out = match held {
        Some(pass) => text.replace(pass, "<pass>"),
        None => text.to_string(),
    };
    if let Some(base) = base {
        let prefix = format!("{base}/");
        let mut scrubbed = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(at) = rest.find(&prefix) {
            let (before, after) = rest.split_at(at + prefix.len());
            scrubbed.push_str(before);
            // `<network>/<pass>`: the network stays, the segment after it goes, up to whatever ends a URL in prose.
            let Some(slash) = after.find('/').filter(|&i| i > 0 && after[..i].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) else {
                rest = after;
                continue;
            };
            scrubbed.push_str(&after[..=slash]);
            let tail = &after[slash + 1..];
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, ')' | '(' | '"' | '\'' | '<' | '>' | ',' | ';' | '/' | '?' | '#')).unwrap_or(tail.len());
            if end > 0 {
                scrubbed.push_str("<pass>");
            }
            rest = &tail[end..];
        }
        scrubbed.push_str(rest);
        out = scrubbed;
    }
    out
}

/// Whether an RPC error is the gateway saying this node isn't one it serves: not a member, or a pass it won't take.
pub fn refusal(error: &str) -> bool {
    error.contains("-32001") || error.contains("isn't a member") || error.contains("not a member's pass")
}

/// The gateway refused this node, for `why`: from now on it reads the network's public RPC.
pub fn refuse(why: &str) {
    *REFUSED.writing() = Some(why.to_string());
}

/// Back to a gateway that hasn't refused this node, for a test that had it refuse.
#[cfg(test)]
pub fn forget_refusal() {
    *REFUSED.writing() = None;
}

/// What the owner is told once when the gateway refuses the node.
pub fn refused_note(why: &str) -> String {
    let at = base().unwrap_or_else(|| DEFAULT.to_string());
    format!(
        "Unbrowse's RPC ({at}) didn't take this node ({why}): it serves the nodes of owners signed in on unbrowse.ai. Sign in (`unbrowse-node sign-in`) to use it; until then the node reads the network's public RPC, which limits how often it can ask"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address the node reads through names the network and carries the pass held for it, and there is none for a
    /// network the node holds no pass for. (A test elsewhere has the gateway refuse the node for a moment, and a refused
    /// node has no address: either answer holds then.)
    #[test]
    fn the_gateway_address_carries_the_pass_held_for_its_network() {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        hold(&keys, "pass-test-net").unwrap();
        let held = url_held("pass-test-net");
        let prefix = base().map(|b| format!("{b}/pass-test-net/0x"));
        assert_eq!(held.is_some(), prefix.is_some(), "an address exactly when the gateway is on: {held:?}");
        assert!(held.iter().zip(prefix.iter()).all(|(u, p)| u.starts_with(p.as_str())), "{held:?}");
        let used = url_for("pass-test-net");
        assert!(used == held || refused().is_some(), "{used:?}");
        // The captcha solver is the same address, for the network the pass is held for, and gone once refused.
        assert_eq!(solver_url(), url_for("pass-test-net"));
        assert_eq!(url_held("another-net"), None);
        assert_eq!(url_for("another-net"), None);
    }

    /// A node with no model key of its own asks the gateway's Clef with a pass of its own beside the chain's, signed by
    /// the node for the scope `clef` (the gateway refuses a chain's pass there), and that pass is never in a line the
    /// node logs.
    #[test]
    fn a_clef_pass_is_signed_for_clef_by_the_node_and_never_shown() {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let clef = sign_clef(&keys).unwrap();
        let (node, rest) = clef.split_once('.').unwrap();
        let (expiry, signature) = rest.split_once('.').unwrap();
        let sig: alloy::primitives::Signature = signature.parse().unwrap();
        let signer = sig.recover_address_from_msg(pass_message(CLEF, expiry.parse().unwrap()).as_bytes()).unwrap();
        assert_eq!(format!("{signer:#x}"), node, "signed for the scope clef by the node it names");
        let chain = sig.recover_address_from_msg(pass_message("pass-test-net", expiry.parse().unwrap()).as_bytes()).unwrap();
        assert_ne!(format!("{chain:#x}"), node, "not a chain's pass");
        assert_eq!(clef_node(&format!("https://gw.example/clef/{clef}")).as_deref(), Some(node));
        let said = scrub(&format!("judge: error sending request for url ({}/clef/{clef}/v1/systemone)", base().unwrap_or_else(|| DEFAULT.into())));
        assert!(!said.contains(signature), "{said}");
    }

    const AA: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const BB: &str = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// A key that opens after the node started gives the gateway's Clef on its next use, with no restart: the pass is
    /// signed from the key as it is when Clef is asked, never once at the start. With the gateway off there is none.
    #[test]
    fn a_key_that_opens_late_gives_the_gateways_clef_on_its_next_use() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let open = AtomicBool::new(false);
        let pass = format!("{AA}.1900000000.0xsig");
        let sign = || if open.load(Ordering::SeqCst) { Ok(pass.clone()) } else { Err("the key isn't open".to_string()) };
        let (gw, none, now) = (Some("https://gw.example".to_string()), Refusals::default(), std::time::Instant::now());
        assert_eq!(clef_base_from(gw.clone(), &none, now, &sign), None, "the key isn't open yet");
        open.store(true, Ordering::SeqCst);
        assert_eq!(clef_base_from(gw.clone(), &none, now, &sign), Some(format!("https://gw.example/clef/{pass}")), "it opened: the next ask has Clef");
        assert_eq!(clef_base_from(None, &none, now, &sign), None, "the gateway is off");
    }

    /// A refusal is its service's and its key's alone: the chain's never keeps Clef off (Clef's never touches the chain:
    /// `refuse_clef` writes Clef's alone), and Clef's refusal of one key's pass is none of another key's. It stands for
    /// `RETAKE`, then Clef is asked again.
    #[test]
    fn a_refusal_is_its_services_and_its_keys_alone() {
        let (gw, now, minute) = (Some("https://gw.example".to_string()), std::time::Instant::now(), std::time::Duration::from_secs(60));
        let of = |node: &str| { let p = format!("{node}.1900000000.0xsig"); move || Ok::<_, String>(p.clone()) };
        assert!(clef_base_from(gw.clone(), &chain_refused_too(), now, of(AA)).is_some(), "the chain's refusal isn't Clef's");
        let clef_refused = Refusals { chain: None, clef: Some(Refusal { node: AA.into(), at: now }) };
        assert_eq!(clef_base_from(gw.clone(), &clef_refused, now + minute, of(AA)), None, "this key's pass, refused a minute ago");
        assert!(clef_base_from(gw.clone(), &clef_refused, now + RETAKE, of(AA)).is_some(), "asked again once it has stood RETAKE");
        assert!(clef_base_from(gw.clone(), &clef_refused, now + minute, of(BB)).is_some(), "another key's pass isn't refused");
        assert!(!chain_refused(&clef_refused), "and Clef's refusal is never the chain's");
        assert!(chain_refused(&chain_refused_too()), "the chain's is the chain's");
        assert_eq!(clef_node(&format!("https://gw.example/clef/{AA}.1.0xs")).as_deref(), Some(AA));
        assert_eq!(clef_node("https://gw.example/arc-testnet/0xabc.1.0xdef"), None, "a chain's address names no Clef pass");
    }

    fn chain_refused_too() -> Refusals {
        Refusals { chain: Some("this node isn't a member".into()), clef: None }
    }

    /// The chain's pass keeper signs a pass as soon as the key opens, however late, and renews it every `RENEW`: while it
    /// holds none it looks again every second, never only at the start.
    #[test]
    fn the_chains_pass_is_signed_once_the_key_opens_however_late() {
        let now = std::time::Instant::now();
        assert!(pass_due(None, now), "none held yet: sign one now");
        assert!(!pass_due(Some(now), now + RETAKE), "held and fresh");
        assert!(pass_due(Some(now), now + RENEW), "held RENEW: renewed");
        assert!(keeper_wait(false) <= std::time::Duration::from_secs(1), "no pass yet: looked for again within a second");
        assert_eq!(keeper_wait(true), RETAKE);
    }

    /// A pass the node signs is the one the gateway reads: the same message, and a signature that recovers to the
    /// node's address (the gateway's own test reads a pass `cast wallet sign` made the same way).
    #[test]
    fn a_pass_is_signed_by_the_node_for_its_network_and_day() {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let me = crate::chain::owner_signer(&keys).unwrap().address();
        let pass = sign(&keys, "arc-testnet", 1_900_000_000).unwrap();
        let parts: Vec<&str> = pass.split('.').collect();
        assert_eq!(parts.len(), 3, "{pass}");
        assert_eq!(parts[0].parse::<alloy::primitives::Address>().unwrap(), me);
        assert_eq!(parts[1], "1900000000");
        let signer = crate::link::signer_of(&pass_message("arc-testnet", 1_900_000_000), parts[2]).unwrap();
        assert_eq!(signer, me, "the signature recovers to the node");
        assert_ne!(crate::link::signer_of(&pass_message("arc-mainnet", 1_900_000_000), parts[2]).ok(), Some(me), "and only for its network");
    }

    #[test]
    fn the_gateway_is_on_by_default_and_named_or_turned_off_by_hand() {
        assert_eq!(base_from(None).as_deref(), Some(DEFAULT));
        assert_eq!(base_from(Some("https://unbrowse-rpc-staging.example.dev/")).as_deref(), Some("https://unbrowse-rpc-staging.example.dev"));
        assert_eq!(base_from(Some("off")), None);
        assert_eq!(base_from(Some(" ")), None);
    }

    /// An HTTP client's error names the URL it asked in full; what is logged or kept as the chain's status names the
    /// gateway and the network, never the pass (UNB-223). Text with no gateway address in it is left as it was.
    #[test]
    fn an_error_from_the_gateway_never_carries_its_pass() {
        let base = "https://rpc.unbrowse.ai";
        let pass = "0x2a5784cb375def9a20c63fa54d7b6deceba7a0c6.1795091264.0x7ca5e0412cb5d156840c159be4b3776eacec2736c0115adde5cf5062882f9b8b";
        let said = format!("arc-testnet doesn't answer at {base}/arc-testnet/<pass>: error sending request for url ({base}/arc-testnet/{pass})");
        let shown = scrub_with(&said, Some(base), None);
        assert_eq!(shown, format!("arc-testnet doesn't answer at {base}/arc-testnet/<pass>: error sending request for url ({base}/arc-testnet/<pass>)"));
        for part in pass.split('.') {
            assert!(!shown.contains(part), "{shown}");
        }
        // The pass the node holds goes wherever it appears, in a URL or not.
        assert_eq!(scrub_with(&format!("rejected {pass}"), Some(base), Some(pass)), "rejected <pass>");
        assert_eq!(scrub_with(&format!("rejected {pass}"), None, Some(pass)), "rejected <pass>", "with the gateway turned off too");
        // Another RPC's error, a gateway address with no pass, and plain text stay as they were.
        let other = "arc-testnet doesn't answer at https://rpc.testnet.arc.io/: error sending request for url (https://rpc.testnet.arc.io/)";
        assert_eq!(scrub_with(other, Some(base), None), other);
        assert_eq!(scrub_with(&format!("{base}/ is down"), Some(base), None), format!("{base}/ is down"));
        assert_eq!(scrub_with("nothing to hide", Some(base), Some(pass)), "nothing to hide");
    }

    #[test]
    fn the_gateways_refusals_are_told_apart_from_other_errors() {
        assert!(refusal(r#"server returned an error response: error code -32001: this node isn't a member: its owner signs in with Privy on unbrowse.ai first"#));
        assert!(refusal("not a member's pass: the pass ran out: the node signs a new one"));
        assert!(!refusal(r#"error code -32005: rate limit exceeded"#));
        assert!(!refusal("error sending request for url"));
    }
}
