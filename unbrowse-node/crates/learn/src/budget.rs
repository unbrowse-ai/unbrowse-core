//! What a site says of how many asks it has left. A site that counts its asks says so in its answers (a header that
//! names how many remain), and a learn that goes on asking optional questions spends the caller's share: the route
//! is learned, and its first real call is told to come back later. The count is read from any answer, kept by the
//! host that gave it, and asked of before a question the route can do without.

use crate::trace::Exchange;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a count is believed: a site's window moves on, and an old count must not hold questions back for good.
const BELIEVED: Duration = Duration::from_secs(600);

static LEFT: Mutex<Option<HashMap<String, (u64, Instant)>>> = Mutex::new(None);

/// The count an answer gives, if it gives one: a header whose name ends `ratelimit-remaining`, a whole number first.
pub fn said(ex: &Exchange) -> Option<u64> {
    ex.response_headers.iter().find(|(k, _)| k.to_ascii_lowercase().ends_with("ratelimit-remaining")).and_then(|(_, v)| {
        let digits: String = v.trim().chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    })
}

/// Notes what `ex` says its host has left. Within the time a count is believed the lower one stands: answers are
/// read out of order (a walk's, then the calls made after it, then the walk's again), and a count only falls.
pub fn note(ex: &Exchange) {
    let (Some(left), Some(host)) = (said(ex), ex.url.host_str()) else { return };
    note_for(host, left, Instant::now());
}

fn note_for(host: &str, left: u64, now: Instant) {
    let mut guard = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let lower = map.get(host).filter(|(_, at)| now.duration_since(*at) < BELIEVED).map_or(left, |(was, _)| left.min(*was));
    map.insert(host.to_string(), (lower, now));
}

/// What `host` last said it has left, while that is still believed.
pub fn left(host: &str) -> Option<u64> {
    left_at(host, Instant::now())
}

fn left_at(host: &str, now: Instant) -> Option<u64> {
    let guard = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref()?.get(host).filter(|(_, at)| now.duration_since(*at) < BELIEVED).map(|(n, _)| *n)
}

/// Whether `host` can spare `asks` more and still have `keep` left for the caller. A host that has said nothing can.
pub fn spares(host: &str, asks: u64, keep: u64) -> bool {
    left(host).is_none_or(|n| n >= asks + keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(host: &str, headers: &[(&str, &str)]) -> Exchange {
        Exchange {
            method: "POST".into(),
            url: format!("https://{host}/v1").parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            response_body: Some("{}".into()),
            response_mime: "application/json".into(),
            resource_type: None,
            main_frame: None,
        }
    }

    /// The walk that exposed it: a video search that allows twenty asks and says how many are left in each answer.
    /// The learn spent twelve on its own questions and the second look spent the rest, so the caller's first real
    /// search was told to try again later. A site that says how few it has left is spared the optional questions.
    #[test]
    fn a_site_that_says_how_few_asks_it_has_left_is_spared_the_optional_ones() {
        assert_eq!(said(&answer("a.example", &[("X-RateLimit-Remaining", "16")])), Some(16));
        assert_eq!(said(&answer("a.example", &[("ratelimit-remaining", "4, 4;w=60")])), Some(4));
        assert_eq!(said(&answer("a.example", &[("content-type", "application/json")])), None);
        assert!(spares("never-said.example", 8, 8), "a host that says nothing is asked as before");
        let start = Instant::now();
        note_for("counts.example", 16, start);
        assert!(spares("counts.example", 2, 8) && !spares("counts.example", 9, 8));
        // Read out of order, the lower count stands.
        note_for("counts.example", 9, start);
        note_for("counts.example", 16, start);
        assert_eq!(left("counts.example"), Some(9));
        assert!(!spares("counts.example", 2, 8));
        // An old count is not believed.
        assert_eq!(left_at("counts.example", start + BELIEVED + Duration::from_secs(1)), None);
    }
}
