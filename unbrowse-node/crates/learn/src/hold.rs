//! Sites on hold: where the owner is paying, the node sends nothing.
//!
//! While a card sits in a page of a site's browser (or the owner is deciding whether to pay with one there), the
//! payment is the owner's to submit: nothing the node sends on an agent's behalf may reach that site, since a route's
//! request (a checkout's confirm call, sent under the same session) could commit the order the owner hasn't checked.
//! The rule is the node's to state ([`set`]); every way this crate reaches a site asks it at the point the request
//! leaves, keyed by the host the request goes to: both transports on every hop ([`crate::http::ChromeFetch`],
//! [`crate::replay::HttpFetch`]), and the browser the node drives for a walled step, a heal's walk, a signing page and
//! a mint ([`crate::mint::BrowserMint`]). A request it refuses is never sent.

use std::sync::{Arc, RwLock};

type Rule = dyn Fn(&str) -> Option<String> + Send + Sync;

static RULE: RwLock<Option<Arc<Rule>>> = RwLock::new(None);

/// Sets the rule: for a request to `host`, why it may not be sent, or `None` when it may.
pub fn set(rule: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
    *RULE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(rule));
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
}
