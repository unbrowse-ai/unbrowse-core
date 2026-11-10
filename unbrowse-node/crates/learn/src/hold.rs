//! Sites on hold: where the owner is paying, the node sends nothing.
//!
//! While a card sits in a page of a site's browser (or the owner is deciding whether to pay with one there), the
//! payment is the owner's to submit: nothing the node sends on an agent's behalf may reach that site, since a route's
//! request (a checkout's confirm call, sent under the same session) could commit the order the owner hasn't checked.
//! The rule is the node's to state ([`set`]); every way this crate reaches a site asks it at the point the request
//! leaves, keyed by the host the request goes to: both transports on every hop ([`crate::http::ChromeFetch`],
//! [`crate::replay::HttpFetch`]), and the browser the node drives for a walled step, a heal's walk, a signing page and
//! a mint ([`crate::mint::BrowserMint`]). A request it refuses is never sent.
//!
//! A second rule covers what no host list can: while any checkout waits for the owner ([`set_waiting`]), nothing the
//! node sends may change state anywhere, since the order may be committed through a host the checkout reaches only
//! later. Every request but a `GET` or `HEAD` is refused on every host ([`check_request`]), a route the write rules
//! class as a write sends nothing at all (`RouteClient`), and the browser the node drives (which can send anything)
//! takes no step. Reads to other hosts go on.

use std::sync::{Arc, RwLock};

type Rule = dyn Fn(&str) -> Option<String> + Send + Sync;

static RULE: RwLock<Option<Arc<Rule>>> = RwLock::new(None);

/// Sets the rule: for a request to `host`, why it may not be sent, or `None` when it may.
pub fn set(rule: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
    *RULE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(rule));
}

type Waiting = dyn Fn() -> Option<String> + Send + Sync;

static WAITING: RwLock<Option<Arc<Waiting>>> = RwLock::new(None);

/// Sets the second rule: why nothing that changes state may be sent anywhere now (a checkout waits for the owner), or
/// `None` when it may.
pub fn set_waiting(rule: impl Fn() -> Option<String> + Send + Sync + 'static) {
    *WAITING.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(rule));
}

/// Why nothing that changes state may be sent anywhere now, if it may not.
pub fn waiting() -> Option<String> {
    let rule = WAITING.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    rule()
}

/// Whether `method` only reads: `GET` or `HEAD`. Anything else, an unknown method included, may change state.
pub fn reads(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

/// Why a request to `url` may not be sent now, if it may not.
pub fn refused(url: &url::Url) -> Option<String> {
    let rule = RULE.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    rule(url.host_str().unwrap_or_default())
}

/// [`refused`], as a replay's refusal: nothing was sent.
pub fn check(url: &url::Url) -> Result<(), crate::replay::ReplayError> {
    match refused(url) {
        Some(why) => Err(crate::replay::ReplayError::Refused(why)),
        None => Ok(()),
    }
}

/// Both rules for one request: refused to a held host, and, while a checkout waits, refused anywhere unless it only
/// reads ([`reads`]). Nothing refused is sent.
pub fn check_request(url: &url::Url, method: &str) -> Result<(), crate::replay::ReplayError> {
    check(url)?;
    match waiting().filter(|_| !reads(method)) {
        Some(why) => Err(crate::replay::ReplayError::Refused(why)),
        None => Ok(()),
    }
}

/// Why the browser the node drives (a walled step, a heal's walk, a signing page, a mint) may not go to `url` now: a
/// held host, or any host while a checkout waits, since a page it drives can send anything.
pub fn refused_in_a_browser(url: &url::Url) -> Option<String> {
    refused(url).or_else(waiting)
}

#[cfg(test)]
thread_local! {
    static WAITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// For a test: whether a checkout waits, on this thread alone, so tests running beside it never see it.
#[cfg(test)]
pub fn wait_here(on: bool) {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| set_waiting(|| WAITS.with(|w| w.get()).then(|| "a card checkout is waiting for the owner".to_string())));
    WAITS.with(|w| w.set(on));
}

#[cfg(test)]
mod tests {
    /// A site the rule holds is sent nothing by either transport: the request is refused before it leaves, on its
    /// first hop.
    #[test]
    fn a_held_site_is_sent_nothing_by_either_transport() {
        super::set(|host| (host == "held.invalid").then(|| "a card sits in a checkout there".to_string()));
        let req = crate::replay::Request { method: "POST".into(), url: url::Url::parse("https://held.invalid/checkout/confirm").unwrap(), exchange: 0, headers: vec![], body: Some(b"go".to_vec()) };
        let mut plain = crate::replay::HttpFetch::new().unwrap();
        let mut chrome = crate::http::ChromeFetch::new().unwrap();
        for e in [crate::replay::Fetch::fetch(&mut plain, &req).unwrap_err(), crate::replay::Fetch::fetch(&mut chrome, &req).unwrap_err()] {
            assert!(matches!(&e, crate::replay::ReplayError::Refused(why) if why.contains("card")), "{e:?}");
        }
        assert!(super::refused(&url::Url::parse("https://other.invalid/").unwrap()).is_none());
    }

    /// While a checkout waits for the owner, nothing that may change state is sent to any host, however unrelated:
    /// a POST (or any method but GET and HEAD) is refused by both transports before it leaves, and so is the browser the
    /// node drives. A read to an unrelated host goes. When nothing waits, the POST goes as before.
    #[test]
    fn while_a_checkout_waits_nothing_that_changes_state_leaves_for_any_host() {
        // The rule reads this thread's flag alone: tests beside this one are never waiting.
        super::wait_here(true);
        let url = url::Url::parse("https://unrelated-processor.invalid/v1/confirm").unwrap();
        for method in ["POST", "PUT", "PATCH", "DELETE", "PURGE"] {
            let e = super::check_request(&url, method).unwrap_err();
            assert!(matches!(&e, crate::replay::ReplayError::Refused(why) if why.contains("waiting")), "{method}: {e:?}");
        }
        let req = crate::replay::Request { method: "POST".into(), url: url.clone(), exchange: 0, headers: vec![], body: Some(b"go".to_vec()) };
        let mut plain = crate::replay::HttpFetch::new().unwrap();
        let mut chrome = crate::http::ChromeFetch::new().unwrap();
        for e in [crate::replay::Fetch::fetch(&mut plain, &req).unwrap_err(), crate::replay::Fetch::fetch(&mut chrome, &req).unwrap_err()] {
            assert!(matches!(&e, crate::replay::ReplayError::Refused(why) if why.contains("waiting")), "{e:?}");
        }
        assert!(super::refused_in_a_browser(&url).is_some(), "the browser the node drives takes no step");
        for method in ["GET", "HEAD", "get"] {
            assert!(super::check_request(&url, method).is_ok(), "a read to an unrelated host goes: {method}");
        }
        super::wait_here(false);
        assert!(super::check_request(&url, "POST").is_ok());
    }
}
