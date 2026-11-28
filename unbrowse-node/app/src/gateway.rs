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

/// When the gateway's Clef last refused this node (401 or 403: it isn't a member, or its pass isn't one), if it has: the
/// node leaves it alone for `RETAKE` from then (`clef_base`), so an owner who signs in later has it within that.
static CLEF_REFUSED: RwLock<Option<std::time::Instant>> = RwLock::new(None);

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

/// Signs and holds the running node's pass for Clef, good for a day from now: whatever network the node's chain runs
/// on, or none, since membership is the node's, not its chain's.
pub fn hold_clef(keys: &(dyn unbrowse_core::KeyStore + Sync)) -> Result<(), String> {
    let pass = sign(keys, CLEF, crate::store::now() + PASS_LIFE_S)?;
    *CLEF_PASS.writing() = Some(pass);
    Ok(())
}

/// Where the node's decision model asks when the node has no model key of its own (`learn::ask_clef`): the gateway's
/// Clef, with the pass the node holds for it (`<base>/clef/<pass>`, the judge appending `/v1/systemone`). None when the
/// gateway is off, the node holds no pass, or the gateway refused it (it isn't a member: its owner hasn't signed in),
/// for its chain or, within `RETAKE`, for Clef (`refuse_clef`).
pub fn clef_base() -> Option<String> {
    clef_base_from(refused().is_some() || clef_refused(), base(), CLEF_PASS.reading().clone())
}

/// Says the gateway's Clef refused this node: until `RETAKE` has passed, the node asks the model it had before
/// (`learn::ask_clef`).
pub fn refuse_clef() {
    *CLEF_REFUSED.writing() = Some(std::time::Instant::now());
}

/// Whether the gateway's Clef refused this node within `RETAKE`.
fn clef_refused() -> bool {
    refused_within(*CLEF_REFUSED.reading(), std::time::Instant::now(), RETAKE)
}

fn refused_within(at: Option<std::time::Instant>, now: std::time::Instant, retake: std::time::Duration) -> bool {
    at.is_some_and(|at| now.saturating_duration_since(at) < retake)
}

fn clef_base_from(refused: bool, base: Option<String>, pass: Option<String>) -> Option<String> {
    (!refused).then_some(())?;
    Some(format!("{}/{CLEF}/{}", base?, pass?))
}

/// Whether the running node asks the gateway's Clef at all: the gateway is on, and no model key is named by hand
/// (`TYPESAFE_API_KEY`, which `learn::ask_clef` asks first).
pub fn clef_wanted() -> bool {
    base().is_some() && std::env::var("TYPESAFE_API_KEY").map_or(true, |k| k.trim().is_empty())
}

/// Keeps the running node's Clef pass: `hold` signs and holds one (the node's key and `hold_clef`). It is tried until it
/// holds, for at most `wait` (the key opens beside the node's start), then again every `renew`, `rounds` times, or for
/// as long as the node runs when `rounds` is None. Why the first pass couldn't be held, if it couldn't.
pub async fn keep_clef_pass(hold: impl Fn() -> Result<(), String>, wait: std::time::Duration, renew: std::time::Duration, rounds: Option<usize>) -> Result<(), String> {
    let waited = std::time::Instant::now();
    while let Err(e) = hold() {
        if waited.elapsed() >= wait {
            return Err(e);
        }
        tokio::time::sleep(std::time::Duration::from_millis(250).min(wait)).await;
    }
    let mut renewed = 0;
    while rounds.is_none_or(|r| renewed < r) {
        tokio::time::sleep(renew).await;
        if let Err(e) = hold() {
            eprintln!("judge: couldn't renew the pass for the gateway's Clef: {e}");
        }
        renewed += 1;
    }
    Ok(())
}

/// The gateway's address for `network` with the pass the node holds, unless the gateway is off, the node holds no pass
/// for that network, or the gateway has refused it.
pub fn url_for(network: &str) -> Option<String> {
    if refused().is_some() {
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
    if refused().is_some() {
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

    /// A node with no model key of its own asks the gateway's Clef, with a pass of its own beside the chain's, signed by the
    /// node for the scope `clef` (the gateway refuses a chain's pass there), at `<base>/clef/<pass>`, and that pass is
    /// never in a line the node logs. (A refused node has no Clef address, as it has no chain one.)
    #[test]
    fn a_held_pass_brings_one_for_clef_that_is_never_shown() {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        hold_clef(&keys).unwrap();
        // Another test holds a pass of its own key meanwhile (the pass is the process's): whichever is held, it is
        // signed for the scope clef by the node it names.
        let clef = CLEF_PASS.reading().clone().expect("a Clef pass is held beside the chain's");
        let (node, rest) = clef.split_once('.').unwrap();
        let (expiry, signature) = rest.split_once('.').unwrap();
        let sig: alloy::primitives::Signature = signature.parse().unwrap();
        let signer = sig.recover_address_from_msg(pass_message(CLEF, expiry.parse().unwrap()).as_bytes()).unwrap();
        assert_eq!(format!("{signer:#x}"), node, "signed for the scope clef by the node it names");
        let chain = sig.recover_address_from_msg(pass_message("pass-test-net", expiry.parse().unwrap()).as_bytes()).unwrap();
        assert_ne!(format!("{chain:#x}"), node, "not a chain's pass");
        let base_now = clef_base();
        assert!(base_now.is_none() || base_now == base().map(|b| format!("{b}/clef/{clef}")), "{base_now:?}");
        assert!(refused().is_some() || clef_refused() || base().is_none() || base_now.is_some(), "a member's node, gateway on: an address");
        let said = scrub(&format!("judge: error sending request for url ({}/clef/{clef}/v1/systemone)", base().unwrap_or_default()));
        assert!(!said.contains(&clef) && !said.contains(signature), "{said}");
    }

    /// The gateway's Clef address is the base, the scope and the pass, and there is none for a node the gateway refused,
    /// a gateway that is off, or a node that holds no pass.
    #[test]
    fn a_clef_address_is_had_only_by_a_member_holding_a_pass() {
        let (b, p) = (Some("https://gw.example".to_string()), Some("0xn.1.0xs".to_string()));
        assert_eq!(clef_base_from(false, b.clone(), p.clone()).as_deref(), Some("https://gw.example/clef/0xn.1.0xs"));
        assert_eq!(clef_base_from(true, b.clone(), p.clone()), None, "refused: not a member");
        assert_eq!(clef_base_from(false, None, p), None, "the gateway is off");
        assert_eq!(clef_base_from(false, b, None), None, "no pass held");
    }

    /// A refusal from the gateway's Clef keeps the node off it for `RETAKE`, and no longer: an owner who signs in later
    /// has it again within that, with no restart.
    #[test]
    fn a_clef_refusal_keeps_the_node_off_the_gateways_clef_until_it_is_asked_again() {
        let now = std::time::Instant::now();
        let minute = std::time::Duration::from_secs(60);
        assert!(!refused_within(None, now, RETAKE), "never refused");
        assert!(refused_within(Some(now), now + minute, RETAKE), "refused a minute ago");
        assert!(!refused_within(Some(now), now + RETAKE, RETAKE), "refused RETAKE ago: asked again");
        // The running node's: once refused, no Clef address, though it holds a pass and the gateway is on. A pass another
        // test holds is left as it is (that test reads its own back).
        CLEF_PASS.writing().get_or_insert_with(|| "0xn.1.0xs".to_string());
        refuse_clef();
        assert!(clef_refused());
        assert!(base().is_none() || CLEF_PASS.reading().is_some(), "a pass is held");
        assert_eq!(clef_base(), None, "refused: the node asks the model it had before");
    }

    /// The Clef pass is tried until the node's key opens, within the wait, then renewed each round; a key that never
    /// opens within the wait says why, and nothing is held.
    #[tokio::test]
    async fn the_clef_pass_is_held_once_the_key_opens_and_renewed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let tries = AtomicUsize::new(0);
        let hold = || if tries.fetch_add(1, Ordering::SeqCst) < 2 { Err("the key isn't open".to_string()) } else { Ok(()) };
        let ms = std::time::Duration::from_millis;
        assert_eq!(keep_clef_pass(hold, std::time::Duration::from_secs(5), ms(5), Some(2)).await, Ok(()));
        assert_eq!(tries.load(Ordering::SeqCst), 5, "two locked tries, the pass, then two renewals");
        let never = || Err::<(), _>("the key isn't open".to_string());
        assert_eq!(keep_clef_pass(never, ms(30), ms(5), Some(2)).await, Err("the key isn't open".to_string()));
        let failing_renewal = AtomicUsize::new(0);
        let renew_fails = || if failing_renewal.fetch_add(1, Ordering::SeqCst) == 0 { Ok(()) } else { Err("the store is locked".to_string()) };
        assert_eq!(keep_clef_pass(renew_fails, ms(30), ms(1), Some(1)).await, Ok(()), "a failed renewal keeps the pass held");
        let _ = clef_wanted();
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
