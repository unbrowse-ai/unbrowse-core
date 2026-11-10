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
//! A second rule covers what no host list can: while any checkout waits for the owner ([`set_waiting`]), the node sends
//! no request at all, of any method, to any host ([`check_request`]), runs no route (`RouteClient`), and drives no page
//! in its own browser, since the order may be committed through a host the checkout reaches only later, and a `GET`
//! can commit as well as a `POST`: a request's method is no evidence that it changes nothing. The agent's own reads of
//! pages in the browser on sites the hold doesn't cover are judged apart (`browse::reads_a_page`).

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


type BrowserRule = dyn Fn(Option<&str>, &str) -> Option<String> + Send + Sync;

static BROWSER_RULE: RwLock<Option<Arc<BrowserRule>>> = RwLock::new(None);

/// Sets the rule the browsers' egress proxy meets (`proxy`): for a connection from the browser labelled `label` (a
/// site's own browser) to `host`, why it may not be made now, or `None` when it may.
pub fn set_browser(rule: impl Fn(Option<&str>, &str) -> Option<String> + Send + Sync + 'static) {
    *BROWSER_RULE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(rule));
}

/// Why a connection from the browser labelled `label` to `host` may not be made now, if it may not.
pub fn browser_refused(label: Option<&str>, host: &str) -> Option<String> {
    let rule = BROWSER_RULE.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    rule(label, host)
}

fn changes() -> &'static tokio::sync::watch::Sender<u64> {
    static CHANGES: std::sync::OnceLock<tokio::sync::watch::Sender<u64>> = std::sync::OnceLock::new();
    CHANGES.get_or_init(|| tokio::sync::watch::channel(0).0)
}

/// Says the hold changed (begun, grown, released): every connection the browsers' proxy carries meets the rule again,
/// and one it now refuses is closed.
pub fn changed() {
    changes().send_modify(|n| *n += 1);
}

/// What a carried connection listens on to hear that the hold changed.
pub fn watch() -> tokio::sync::watch::Receiver<u64> {
    changes().subscribe()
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

/// Both rules for one request: refused to a held host, and, while a checkout waits, refused to every host, whatever
/// its method (`_method` is no evidence of safety: a `GET` can commit an order). Nothing refused is sent.
pub fn check_request(url: &url::Url, _method: &str) -> Result<(), crate::replay::ReplayError> {
    check(url)?;
    match waiting() {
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

    /// While a checkout waits for the owner, no request of any method leaves for any host, however unrelated: a GET to
    /// a processor's `/confirm?order=…` commits as surely as a POST, so method is no evidence of safety. Both transports
    /// refuse a GET and a HEAD as they refuse a POST, before anything leaves, and so does the browser the node drives.
    /// When nothing waits, they go as before.
    #[test]
    fn a_state_changing_get_to_an_unheld_destination_is_blocked_while_any_hold_waits() {
        super::wait_here(true);
        let url = url::Url::parse("https://ninth-processor.invalid/confirm?order=42").unwrap();
        for method in ["GET", "HEAD", "get", "POST", "PUT", "PATCH", "DELETE", "PURGE"] {
            let e = super::check_request(&url, method).unwrap_err();
            assert!(matches!(&e, crate::replay::ReplayError::Refused(why) if why.contains("waiting")), "{method}: {e:?}");
        }
        for method in ["GET", "HEAD", "POST"] {
            let req = crate::replay::Request { method: method.into(), url: url.clone(), exchange: 0, headers: vec![], body: None };
            let mut plain = crate::replay::HttpFetch::new().unwrap();
            let mut chrome = crate::http::ChromeFetch::new().unwrap();
            for e in [crate::replay::Fetch::fetch(&mut plain, &req).unwrap_err(), crate::replay::Fetch::fetch(&mut chrome, &req).unwrap_err()] {
                assert!(matches!(&e, crate::replay::ReplayError::Refused(why) if why.contains("waiting")), "{method}: {e:?}");
            }
        }
        assert!(super::refused_in_a_browser(&url).is_some(), "the browser the node drives takes no step");
        super::wait_here(false);
        assert!(super::check_request(&url, "GET").is_ok() && super::check_request(&url, "POST").is_ok());
    }
}
