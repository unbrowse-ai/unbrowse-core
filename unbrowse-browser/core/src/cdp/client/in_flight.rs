//! Unbrowse fork: the requests each page has in flight, kept by the connection, since CDP can't be asked for them.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::CdpEvent;

/// The requests each page has sent and not yet had answered, as seen from the connection's start. CDP has no way to ask
/// for them, so a network-idle wait subscribing after a click would never hear of the call that click sent.
#[derive(Default)]
pub(super) struct RequestsInFlight(HashMap<String, HashMap<String, Instant>>);

impl RequestsInFlight {
    /// How long a request counts as a page still loading. Past this it is a long poll or a stream the page keeps open
    /// for as long as it lives, and a wait that counted it would never end.
    const STILL_LOADING: std::time::Duration = std::time::Duration::from_secs(10);

    pub(super) fn note(&mut self, event: &CdpEvent, now: Instant) {
        let request = || event.params.get("requestId").and_then(|id| id.as_str());
        match (event.method.as_str(), event.session_id.as_deref()) {
            // A stream has no end to wait for.
            ("Network.requestWillBeSent", Some(_)) if event.params.get("type").and_then(|t| t.as_str()) == Some("EventSource") => {}
            ("Network.requestWillBeSent", Some(session)) => {
                let Some(id) = request() else { return };
                let page = self.0.entry(session.to_string()).or_default();
                // A redirect comes under the same id, and is the same wait.
                page.entry(id.to_string()).or_insert(now);
                page.retain(|_, sent| now.duration_since(*sent) < Self::STILL_LOADING);
            }
            ("Network.loadingFinished" | "Network.loadingFailed", Some(session)) => {
                if let (Some(page), Some(id)) = (self.0.get_mut(session), request()) {
                    page.remove(id);
                }
            }
            ("Target.detachedFromTarget", _) => {
                if let Some(session) = event.params.get("sessionId").and_then(|id| id.as_str()) {
                    self.0.remove(session);
                }
            }
            _ => {}
        }
    }

    pub(super) fn of(&self, session_id: &str, now: Instant) -> HashSet<String> {
        let Some(page) = self.0.get(session_id) else { return Default::default() };
        page.iter()
            .filter(|(_, sent)| now.duration_since(**sent) < Self::STILL_LOADING)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// What the page is waiting on, and only that: what ended, what never will, and what went with its page don't count.
    #[test]
    fn requests_in_flight_are_those_the_page_still_waits_on() {
        let event = |method: &str, session: Option<&str>, params: Value| CdpEvent {
            method: method.to_string(),
            params,
            session_id: session.map(String::from),
        };
        let sent = |id: &str| event("Network.requestWillBeSent", Some("page"), json!({ "requestId": id, "type": "Fetch" }));
        let now = std::time::Instant::now();
        let mut seen = RequestsInFlight::default();

        seen.note(&sent("call"), now);
        seen.note(&sent("done"), now);
        seen.note(&event("Network.loadingFinished", Some("page"), json!({ "requestId": "done" })), now);
        seen.note(&event("Network.requestWillBeSent", Some("page"), json!({ "requestId": "feed", "type": "EventSource" })), now);
        seen.note(&event("Network.requestWillBeSent", Some("other"), json!({ "requestId": "theirs" })), now);
        assert_eq!(seen.of("page", now).into_iter().collect::<Vec<_>>(), ["call"]);

        let later = now + RequestsInFlight::STILL_LOADING;
        assert!(seen.of("page", later).is_empty(), "a call open this long is a long poll");

        seen.note(&event("Target.detachedFromTarget", None, json!({ "sessionId": "other" })), now);
        assert!(seen.of("other", now).is_empty(), "the page has gone");
    }
}
