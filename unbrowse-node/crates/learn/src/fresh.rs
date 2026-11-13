//! Ids the page's own code makes up for one call, which tie the call's steps together.
//!
//! An upload is named by the client before any byte goes: the page reads the clock and sends the reading as the
//! upload's id, in the upload's address, in its headers and in the later call that publishes it. Such a value must be
//! new on every call (the site refuses an upload id it has already seen), and the same everywhere within one call.
//! It is read from the walk as a property of the value, never of a site: digits shaped like a clock reading taken
//! just before the request that first sends it (13 for milliseconds, which may sit inside a longer value such as
//! `fb_uploader_<id>`; 10 for seconds, only as a whole value), that no response carried before, sent to more than one
//! address. The reading must be within two minutes of that first request's date: a server's token that embeds the
//! time it was issued, and a page's own timestamp, are older than that by the time an upload starts, and stay what
//! the rest of the graph says they are.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::slots::{slots, Loc};
use crate::trace::{Exchange, Trace};

/// Which clock reading an id is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clock {
    /// Milliseconds since the Unix epoch, 13 digits.
    Millis,
    /// Seconds since the Unix epoch, 10 digits.
    Seconds,
    /// No clock at all: an id drawn at random, written as a UUID is (`080dbce1-3f6b-4a45-b181-2c6c26f285ca`).
    Random,
}

/// Whether a value is written as a UUID is: thirty-two hex digits in groups of 8, 4, 4, 4 and 12.
pub fn a_random_id(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.iter().map(|g| g.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12] && groups.iter().all(|g| g.chars().all(|c| c.is_ascii_hexdigit()))
}

const DAY_SECS: i64 = 86_400;

/// How far a made-up id's reading may be from the date of the request that first sends it: the clock is read when
/// the file is picked, and the server's clock and the page's may differ by a little.
const MADE_WITHIN_SECS: i64 = 120;

#[cfg(test)]
thread_local! {
    /// The time a test holds this thread's clock at, where it holds it: two calls a test holds to each other read the
    /// same clock, as one call's makers do.
    pub(crate) static HELD: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// Milliseconds since the epoch, now.
pub fn now_millis() -> i64 {
    #[cfg(test)]
    if let Some(now) = HELD.with(|held| held.get()) {
        return now;
    }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A new reading of `clock` for this call; `n` keeps two ids made in the same call apart.
pub fn make(clock: Clock, n: usize) -> String {
    match clock {
        Clock::Millis => (now_millis() + n as i64).to_string(),
        Clock::Seconds => (now_millis() / 1000 + n as i64).to_string(),
        Clock::Random => {
            // The standard library's own randomly keyed hasher is draw enough for an id nobody has to guess.
            use std::hash::{BuildHasher, Hasher};
            let draw = |salt: usize| {
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_usize(salt);
                h.write_i64(now_millis());
                format!("{:016x}", h.finish())
            };
            let hex = format!("{}{}", draw(n), draw(n + 1));
            format!("{}-{}-4{}-a{}-{}", &hex[..8], &hex[8..12], &hex[13..16], &hex[17..20], &hex[20..32])
        }
    }
}

/// An HTTP date (`Sat, 31 Oct 2026 02:42:19 GMT`) as seconds since the epoch.
pub(crate) fn http_date(v: &str) -> Option<i64> {
    let parts: Vec<&str> = v.split_whitespace().collect();
    let [_, day, month, year, time, ..] = parts.as_slice() else { return None };
    let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let m = months.iter().position(|x| month.eq_ignore_ascii_case(x))? as i64 + 1;
    let (d, y): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let hms: Vec<i64> = time.split(':').filter_map(|p| p.parse().ok()).collect();
    let [h, mi, s] = hms.as_slice() else { return None };
    // Days from the civil date, after Howard Hinnant's algorithm.
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * DAY_SECS + h * 3600 + mi * 60 + s)
}

/// When exchange `i` happened, in seconds: its answer's date, else the nearest one before it, else after it, else now
/// for a walk whose answers carry no date.
fn sent_at(t: &Trace, i: usize) -> i64 {
    let date = |e: &Exchange| e.response_header("date").and_then(http_date);
    t.exchanges[..=i]
        .iter()
        .rev()
        .find_map(date)
        .or_else(|| t.exchanges[i..].iter().find_map(date))
        .unwrap_or_else(|| now_millis() / 1000)
}

/// Every run of 10 or 13 digits in `text`, standing alone as digits.
fn readings(text: &str) -> Vec<(String, Clock)> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        match i - start {
            13 => out.push((text[start..i].to_string(), Clock::Millis)),
            10 => out.push((text[start..i].to_string(), Clock::Seconds)),
            _ => {}
        }
    }
    out
}

fn near(reading: &str, clock: Clock, at: i64) -> bool {
    let Ok(v) = reading.parse::<i64>() else { return false };
    match clock {
        Clock::Millis => (v / 1000 - at).abs() <= MADE_WITHIN_SECS,
        Clock::Seconds => (v - at).abs() <= MADE_WITHIN_SECS,
        // A random id reads as no time at all.
        Clock::Random => false,
    }
}

/// The values a request sends that an id could sit in: everything but its cookies, which are the session's.
fn sent(ex: &Exchange) -> Vec<String> {
    slots(ex).into_iter().filter(|s| !matches!(s.loc, Loc::Cookie(_))).map(|s| s.value).collect()
}

fn answered(ex: &Exchange, id: &str) -> bool {
    ex.response_body.as_deref().is_some_and(|b| b.contains(id)) || ex.response_headers.iter().any(|(_, v)| v.contains(id))
}

/// The ids the walk's own code made up for the call, with the clock each reads. `b`, a second sighting, rules out a
/// reading it sends too: a value two walks share is the site's, not the call's.
pub(crate) fn ids(a: &Trace, b: Option<&Trace>) -> Vec<(String, Clock)> {
    let mut out: Vec<(String, Clock)> = Vec::new();
    let mut ruled_out: BTreeSet<String> = BTreeSet::new();
    for (i, ex) in a.exchanges.iter().enumerate() {
        for value in sent(ex) {
            for (id, clock) in readings(&value) {
                if out.iter().any(|(o, _)| *o == id) || ruled_out.contains(&id) {
                    continue;
                }
                // Ten digits inside a longer value are too often a part of something else (a token's issue time).
                if clock == Clock::Seconds && value != id {
                    continue;
                }
                let made_here = near(&id, clock, sent_at(a, i))
                    && !a.exchanges[..i].iter().any(|e| answered(e, &id))
                    && !a.inputs.iter().any(|inp| inp.value.contains(&id))
                    && !b.is_some_and(|b| b.exchanges.iter().any(|e| sent(e).iter().any(|v| v.contains(&id))));
                // Steps, not requests: an upload's chunks and the probes among them go to one address.
                let places: BTreeSet<String> = a.exchanges[i..]
                    .iter()
                    .filter(|e| e.method != "OPTIONS" && sent(e).iter().any(|v| holds(v, &id)))
                    .map(|e| format!("{}{}", e.url.host_str().unwrap_or_default(), e.url.path()))
                    .collect();
                if made_here && places.len() >= 2 {
                    out.push((id, clock));
                } else {
                    ruled_out.insert(id);
                }
            }
        }
    }
    out
}

/// Whether `value` holds `id` as a reading of its own: the same digits at the head of a longer run are another number,
/// and most often a server's token saying when it was issued, which a new id would break.
pub(crate) fn holds(value: &str, id: &str) -> bool {
    readings(value).iter().any(|(r, _)| r == id)
}

/// Whether a request sends `id` anywhere but its cookies.
pub(crate) fn carries(ex: &Exchange, id: &str) -> bool {
    sent(ex).iter().any(|v| holds(v, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_http_date_reads_as_seconds_since_the_epoch() {
        assert_eq!(http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(http_date("Fri, 30 Oct 2026 18:09:54 GMT"), Some(1_793_383_794));
        assert_eq!(http_date("not a date"), None);
    }

    /// Seconds are the head of the same moment in milliseconds, so an id read off the clock and a token a server stamped
    /// at that moment share their digits. The token holds no such id.
    #[test]
    fn digits_at_the_head_of_a_longer_run_are_not_the_id() {
        assert!(holds("1735108752.1793970892", "1793970892"));
        assert!(holds("fb_uploader_1793970892", "1793970892"));
        assert!(!holds("AHbIdTjQ-:1793970892572", "1793970892"));
    }

    #[test]
    fn only_a_reading_that_stands_alone_as_digits_is_a_clock() {
        let r = readings("fb_uploader_1793383794019 and 17933837940190 and v1793383794");
        assert_eq!(r, vec![("1793383794019".to_string(), Clock::Millis), ("1793383794".to_string(), Clock::Seconds)]);
    }
}
