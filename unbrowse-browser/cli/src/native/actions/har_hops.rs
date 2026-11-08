//! Unbrowse fork: the headers a request really sent and received, matched to its hop in a chain of redirects.
//!
//! Chrome's main network events leave cookies out; its `Network.*ExtraInfo` reports carry them, on a stream of their
//! own. Route learning has to trace session state, so each HAR entry takes the headers of its own hop from them.

use std::collections::{HashMap, VecDeque};

use serde_json::Value;

use super::HarEntry;

impl HarEntry {
    /// When this request's answer came. A request that failed has no answer, so its send time stands in.
    pub(in crate::native) fn answered_at(&self) -> f64 {
        self.hop.answered_at.unwrap_or(self.seen_at)
    }
}

/// A request's place in the chain of redirects Chrome reports under one id.
#[derive(Clone, Default)]
pub struct HarHop {
    /// Chrome's id for the whole chain. `request_id` stops being it once a hop has its own answer.
    pub(super) chain: String,
    /// The DevTools session the request was seen on: the page's own, another tab's or a frame's.
    pub(super) session: Option<String>,
    /// Whether the headers really sent, and really received, have been matched to this hop.
    sent_known: bool,
    pub(super) answer_known: bool,
    /// When the answer's headers came, on the same clock as `seen_at`.
    answered_at: Option<f64>,
}

impl HarHop {
    /// The hop Chrome just reported under `chain`, on the DevTools session `session`.
    pub(super) fn new(chain: String, session: Option<String>) -> Self {
        Self { chain, session, ..Self::default() }
    }
}

/// The `Network.*ExtraInfo` reports waiting for the hop they belong to. They name only the chain, and
/// Chrome sends them as a stream of their own beside the main events: measured on Chrome 155, a three-hop redirect gives
/// all three `requestWillBeSent` first and all three pairs of reports after, or the other way round. Within a chain they
/// come in hop order, so the first report without a hop belongs to the first hop without a report. A hop answered from the
/// cache has no reports at all, and takes itself out of the line.
#[derive(Default)]
pub struct HarExtras {
    sent: HashMap<String, VecDeque<Vec<(String, String)>>>,
    answered: HashMap<String, VecDeque<Vec<(String, String)>>>,
}

impl HarExtras {
    pub(super) fn clear(&mut self) {
        self.sent.clear();
        self.answered.clear();
    }

    /// The headers a hop of `chain` really sent: to the first hop still without them, or parked until it is seen.
    pub(super) fn report_sent(&mut self, entries: &mut [HarEntry], chain: &str, headers: Vec<(String, String)>) {
        match entries.iter_mut().find(|e| e.hop.chain == chain && !e.hop.sent_known) {
            Some(entry) => {
                entry.request_headers = headers;
                entry.hop.sent_known = true;
            }
            None => self.sent.entry(chain.to_string()).or_default().push_back(headers),
        }
    }

    /// The headers a hop of `chain` really received: to the first answered hop still without them, or parked until one is.
    pub(super) fn report_answered(&mut self, entries: &mut [HarEntry], chain: &str, headers: Vec<(String, String)>) {
        match entries.iter_mut().find(|e| e.hop.chain == chain && e.status.is_some() && !e.hop.answer_known) {
            Some(entry) => {
                entry.response_headers = headers;
                entry.hop.answer_known = true;
            }
            None => self.answered.entry(chain.to_string()).or_default().push_back(headers),
        }
    }

    /// A hop was just seen: it takes what was reported sent for it ahead of its event.
    pub(super) fn hop_seen(&mut self, entry: &mut HarEntry) {
        if let Some(headers) = self.sent.get_mut(&entry.hop.chain).and_then(|parked| parked.pop_front()) {
            entry.request_headers = headers;
            entry.hop.sent_known = true;
        }
    }

    /// A hop was just answered: from the cache it has no reports coming, otherwise it takes what arrived ahead of its event.
    pub(super) fn hop_answered(&mut self, entry: &mut HarEntry, response: &Value) {
        entry.hop.answered_at = Some(super::super::capture::now_secs());
        let flag = |name: &str| response.get(name).and_then(Value::as_bool).unwrap_or(false);
        if flag("fromDiskCache") || flag("fromPrefetchCache") || flag("fromServiceWorker") {
            entry.hop.sent_known = true;
            entry.hop.answer_known = true;
        } else if let Some(headers) = self.answered.get_mut(&entry.hop.chain).and_then(|parked| parked.pop_front()) {
            entry.response_headers = headers;
            entry.hop.answer_known = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_har_entry;
    use super::*;
    use serde_json::json;

    fn hop_of(chain: &str, status: Option<i64>) -> HarEntry {
        let mut entry = test_har_entry(chain, status);
        entry.hop.chain = chain.to_string();
        entry
    }

    fn says(text: &str) -> Vec<(String, String)> {
        vec![("h".to_string(), text.to_string())]
    }

    /// Chrome's reports and its main events are two streams. Whichever comes first, each hop ends up with its own.
    #[test]
    fn a_hop_gets_its_own_reports_whichever_stream_comes_first() {
        // The main events first, as Chrome 155 does for a navigation that redirects.
        let (mut extras, mut hops) = (HarExtras::default(), vec![hop_of("c", Some(302)), hop_of("c", Some(200))]);
        extras.report_sent(&mut hops, "c", says("sent-1"));
        extras.report_answered(&mut hops, "c", says("got-1"));
        extras.report_sent(&mut hops, "c", says("sent-2"));
        extras.report_answered(&mut hops, "c", says("got-2"));
        assert_eq!((hops[0].request_headers.clone(), hops[0].response_headers.clone()), (says("sent-1"), says("got-1")));
        assert_eq!((hops[1].request_headers.clone(), hops[1].response_headers.clone()), (says("sent-2"), says("got-2")));

        // The reports first, as it does for a fetch.
        let (mut extras, mut hops) = (HarExtras::default(), Vec::new());
        extras.report_sent(&mut hops, "c", says("sent-1"));
        extras.report_answered(&mut hops, "c", says("got-1"));
        extras.report_sent(&mut hops, "c", says("sent-2"));
        extras.report_answered(&mut hops, "c", says("got-2"));
        for (sent, got) in [("sent-1", "got-1"), ("sent-2", "got-2")] {
            let mut hop = hop_of("c", None);
            extras.hop_seen(&mut hop);
            hop.status = Some(200);
            extras.hop_answered(&mut hop, &json!({}));
            assert_eq!((hop.request_headers, hop.response_headers), (says(sent), says(got)));
        }
    }

    /// A hop out of the cache has no reports, so the next hop's aren't read as its own.
    #[test]
    fn a_hop_from_the_cache_leaves_the_reports_to_the_next() {
        let (mut extras, mut hops) = (HarExtras::default(), vec![hop_of("c", Some(301)), hop_of("c", Some(200))]);
        extras.hop_answered(&mut hops[0], &json!({ "fromDiskCache": true }));
        extras.report_answered(&mut hops, "c", says("got-2"));
        assert!(hops[0].response_headers.is_empty());
        assert_eq!(hops[1].response_headers, says("got-2"));
    }

    /// A slow call is written for having no body only some time after its answer came, not after it was sent.
    #[test]
    fn a_requests_wait_counts_from_its_answer() {
        let mut hop = hop_of("c", Some(200));
        hop.seen_at = 100.0;
        assert_eq!(hop.answered_at(), 100.0, "a request that failed has only its send time");
        hop.hop.answered_at = Some(109.0);
        assert_eq!(hop.answered_at(), 109.0);
    }
}
