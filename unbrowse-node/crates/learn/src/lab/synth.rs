//! The expressions that rebuild each place of a call on every sighting of it.
//!
//! For each place a request sends a value, candidate expressions are proposed from what each walk held when the
//! call was made: what the page was asked, the cookies the request carried, the replies before it, the clock. A
//! candidate is kept only if the body's own evaluator, given one sighting's world, makes the value that sighting
//! sent, for every sighting ([`Lab::rebuilds`]). So what the learner believes a way does and what a call will do
//! with it are the same code, and a wrong candidate costs nothing: no site is asked.
//!
//! What moved between the sightings decides what can be said. A value the same on walks for two words is not the
//! word's. Whether it is fixed for everyone or this session's alone, walks that share a session cannot say, and the
//! hole says so ([`Hole::axes`]) and keeps what one walk would have tied it to ([`Hole::tied`]).

use std::cell::RefCell;
use std::collections::HashMap;

use unbrowse_route as route;
use unbrowse_route::{Expr, How, Outcome, Way};

use crate::graph::Wrap;
use crate::lab::sighting::{axes, sightings, Axes, Walk};
use crate::provenance::{a_plain_word, extract, find_origin_on, MIN_TRACEABLE};
use crate::slots::{bound_by_key, slots, Loc, Slot};
use crate::trace::Exchange;

/// What a place of a call turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// The same on every sighting.
    Fixed,
    /// What the page was asked, or made from it.
    Callers,
    /// The session's: a cookie, or a value that is one.
    Session,
    /// Read from an earlier reply, at the same place on every walk.
    Read,
    /// A reading of the clock.
    Clock,
    /// A header the browser writes by itself (its hints, its fetch metadata), which moved between the walks as the
    /// browser's own state did. It is sent as the walk's browser sent it.
    Browsers,
    /// It moved, and nothing the walks show makes it.
    Open,
}

/// A place of a call, across its sightings.
#[derive(Clone, Debug)]
pub struct Hole {
    pub at: Loc,
    /// What each walk's sighting sent here. None for a walk that never made the call, or made it without this place.
    pub sent: Vec<Option<String>>,
    pub kind: Kind,
    /// The ways that rebuild the value on every sighting, cheapest first. None for an open hole.
    pub ways: Vec<Way>,
    /// For a value the sightings sent the same: the earlier reply one walk shows holding it. One walk would tie the
    /// value to that reply; the walks that agree on it cannot say the tie is real.
    pub tied: Option<Expr>,
    /// What differed between the sightings this was seen on.
    pub axes: Axes,
}

/// How a caller's value may be written where it sits, plainest first.
const HOWS: [How; 7] = [How::Plain, How::Percent, How::Plus, How::Lower, How::Upper, How::Dashed, How::Json];

/// How far a clock's reading in a request may be from the date its reply carries: the page's clock and the
/// server's differ by a little, and a page reads its clock a while before it sends.
const NEAR_MS: u64 = 300_000;

/// One walk's sighting of the call.
struct Seen<'a> {
    /// Which walk.
    walk: usize,
    /// Where in that walk.
    at: usize,
    exchange: &'a Exchange,
    slots: Vec<Slot>,
}

/// The walks of one learn, and where each made the calls of the first.
pub struct Lab<'a> {
    pub walks: &'a [Walk<'a>],
    found: RefCell<HashMap<usize, Vec<Option<usize>>>>,
}

/// One sighting as a world: what a way is worked out against to see whether it makes what that sighting sent.
struct Sighted<'l, 'a> {
    lab: &'l Lab<'a>,
    walk: usize,
    at: usize,
    exchange: &'a Exchange,
}

impl route::World for Sighted<'_, '_> {
    fn slot(&self, name: &str) -> Option<String> {
        self.lab.walks[self.walk].asked.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }
    fn cookie(&self, name: &str) -> Option<String> {
        self.exchange.cookies().into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
    fn cookie_for(&self, name: &str, _host: Option<&str>) -> Option<String> {
        self.cookie(name)
    }
    fn read(&self, step: &str, at: &route::At) -> Option<String> {
        let source = self.lab.sightings(crate::body::exchange_of(step)?)[self.walk].filter(|&i| i < self.at)?;
        extract(&self.lab.walks[self.walk].trace.exchanges[source], &crate::body::at_back(at))
    }
    fn answered(&self, step: &str) -> bool {
        crate::body::exchange_of(step).is_some_and(|e| self.lab.sightings(e)[self.walk].is_some_and(|i| i < self.at))
    }
    fn fresh(&mut self, id: &str, _clock: route::Clock) -> String {
        id.to_string()
    }
    fn now_ms(&self) -> u64 {
        said_at(self.exchange).unwrap_or(0)
    }
    fn digits(&mut self, n: usize) -> String {
        "0".repeat(n)
    }
    fn file(&self, _named: &str, _fact: route::FileFact) -> Result<String, String> {
        Err("a walk holds no file".into())
    }
    fn same_site(&self, a: &str, b: &str) -> bool {
        let site = |origin: &str| url::Url::parse(origin).ok().and_then(|u| u.host_str().map(crate::identity::site_of));
        site(a).is_some() && site(a) == site(b)
    }
}

/// When a call was answered, by the date its reply carries, in milliseconds since 1970.
fn said_at(e: &Exchange) -> Option<u64> {
    crate::fresh::http_date(e.response_header("date")?).and_then(|s| u64::try_from(s).ok()).map(|s| s * 1000)
}

/// `value` with each reading of the clock near `now` struck out for what it is: `{ms}` for milliseconds, `{s}` for
/// seconds. None when it holds no such reading.
fn stamp_form(value: &str, now: u64) -> Option<String> {
    let chars: Vec<char> = value.chars().collect();
    let (mut out, mut at, mut found) = (String::new(), 0, false);
    while at < chars.len() {
        if !chars[at].is_ascii_digit() {
            // A brace of the value's own would read as a form's: such a value is not written as a stamp.
            if matches!(chars[at], '{' | '}') {
                return None;
            }
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && chars[at].is_ascii_digit() {
            at += 1;
        }
        let run: String = chars[start..at].iter().collect();
        match run.parse::<u64>() {
            Ok(v) if run.len() == 13 && v.abs_diff(now) <= NEAR_MS => {
                out.push_str("{ms}");
                found = true;
            }
            Ok(v) if run.len() == 10 && (v * 1000).abs_diff(now) <= NEAR_MS => {
                out.push_str("{s}");
                found = true;
            }
            _ => out.push_str(&run),
        }
    }
    found.then_some(out)
}

/// The key a place sends its value under, where it has one.
fn key_of(loc: &Loc) -> Option<&str> {
    match loc {
        Loc::Query(k) | Loc::Form(k) => Some(k.as_str()),
        Loc::Json(pointer) => pointer.rsplit('/').next(),
        _ => None,
    }
}

fn way(expr: Expr) -> Way {
    Way { rung: 0, expr }
}

impl<'a> Lab<'a> {
    pub fn new(walks: &'a [Walk<'a>]) -> Self {
        Lab { walks, found: RefCell::new(HashMap::new()) }
    }

    /// Where each walk made the call the first walk made at `at` ([`sightings`]), worked out once.
    pub fn sightings(&self, at: usize) -> Vec<Option<usize>> {
        if let Some(found) = self.found.borrow().get(&at) {
            return found.clone();
        }
        let found = sightings(self.walks, at);
        self.found.borrow_mut().insert(at, found.clone());
        found
    }

    /// Whether `expr`, worked out in each sighting's own world, makes what that sighting sent. A reading of the
    /// clock is held to being one, not to the millisecond: when the page read its clock is not in the walk.
    fn rebuilds(&self, expr: &Expr, seen: &[Seen<'a>], values: &[&str]) -> bool {
        let stamped = expr.all().into_iter().any(|e| matches!(e, Expr::Stamp { .. }));
        seen.iter().zip(values).all(|(s, sent)| {
            let mut world = Sighted { lab: self, walk: s.walk, at: s.at, exchange: s.exchange };
            let made = expr.eval(&mut route::expr::Cx { world: &mut world, host: s.exchange.url.host_str(), sent: None });
            match made {
                Ok(Outcome::Is(made)) if stamped => said_at(s.exchange).is_some_and(|now| stamp_form(&made, now) == stamp_form(sent, now)),
                Ok(Outcome::Is(made)) => made == *sent,
                _ => false,
            }
        })
    }

    /// What each walk's page was asked under the name the first walk asked at `j`: None when some walk was not
    /// asked it.
    fn asked_at(&self, seen: &[Seen<'a>], j: usize) -> Option<(&'a str, Vec<&'a str>)> {
        let (name, _) = self.walks[seen[0].walk].asked.get(j)?;
        let theirs: Option<Vec<&str>> = seen.iter().map(|s| self.walks[s.walk].asked.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())).collect();
        Some((name.as_str(), theirs?))
    }

    /// The asked values a place may be made from: those that moved between the sightings. With one sighting nothing
    /// has moved, and a value counts when it says enough to be told by itself, or sits under its own name.
    fn askable(&self, seen: &[Seen<'a>], loc: &Loc) -> Vec<(usize, &'a str, Vec<&'a str>)> {
        let first = &self.walks[seen[0].walk].asked;
        (0..first.len())
            .filter_map(|j| self.asked_at(seen, j).map(|(name, theirs)| (j, name, theirs)))
            .filter(|(_, name, theirs)| match seen.len() {
                1 => !bound_by_key(theirs[0]) || key_of(loc) == Some(*name),
                _ => theirs.iter().any(|v| *v != theirs[0]),
            })
            .collect()
    }

    /// The slot a caller's value is written from, with what the first walk sent as what it sends when nothing is
    /// given.
    fn slot(name: &str, walked: &str) -> Expr {
        Expr::Slot { name: name.to_string(), or: Some(walked.to_string()), optional: false }
    }

    /// The value is what the page was asked, written some way.
    fn callers(&self, seen: &[Seen<'a>], loc: &Loc) -> Vec<Expr> {
        let mut out = Vec::new();
        for (_, name, theirs) in self.askable(seen, loc) {
            for how in HOWS {
                let slot = Self::slot(name, theirs[0]);
                out.push(if how == How::Plain { slot } else { Expr::Written { of: Box::new(slot), how } });
            }
        }
        out
    }

    /// The value holds what the page was asked inside a longer text that is otherwise the same on every sighting.
    fn holding(&self, seen: &[Seen<'a>], loc: &Loc, values: &[&str]) -> Option<Expr> {
        let mark = |m: usize| format!("\u{e000}{m}\u{e001}");
        let mut asked: Vec<(&str, Vec<&str>)> = self.askable(seen, loc).into_iter().map(|(_, name, theirs)| (name, theirs)).collect();
        // The longest first: a word inside another asked value is not struck out of it.
        asked.sort_by_key(|(_, theirs)| std::cmp::Reverse(theirs[0].chars().count()));
        let mut text = values[0].to_string();
        let mut used: Vec<(&str, &[&str], How)> = Vec::new();
        for (name, theirs) in &asked {
            for how in HOWS {
                let form = how.write(theirs[0]);
                if form.chars().count() < 2 {
                    continue;
                }
                let struck = route::expr::swapped(&text, &form, &mark(used.len()));
                if struck != text {
                    text = struck;
                    used.push((name, theirs, how));
                }
            }
        }
        if used.is_empty() {
            return None;
        }
        for (k, value) in values.iter().enumerate().skip(1) {
            let mut theirs_text = value.to_string();
            for (m, (_, theirs, how)) in used.iter().enumerate() {
                theirs_text = route::expr::swapped(&theirs_text, &how.write(theirs[k]), &mark(m));
            }
            if theirs_text != text {
                return None;
            }
        }
        let mut parts = Vec::new();
        let mut rest = text.as_str();
        while let Some(start) = rest.find('\u{e000}') {
            if start > 0 {
                parts.push(Expr::text(&rest[..start]));
            }
            let end = start + rest[start..].find('\u{e001}')?;
            let (name, theirs, how) = used.get(rest[start + '\u{e000}'.len_utf8()..end].parse::<usize>().ok()?)?;
            let slot = Self::slot(name, theirs[0]);
            parts.push(if *how == How::Plain { slot } else { Expr::Written { of: Box::new(slot), how: *how } });
            rest = &rest[end + '\u{e001}'.len_utf8()..];
        }
        if !rest.is_empty() {
            parts.push(Expr::text(rest));
        }
        Some(Expr::Join { parts, with: String::new() })
    }

    /// The value is a text encoded again, and the text holds what the page was asked.
    fn holding_inside(&self, seen: &[Seen<'a>], loc: &Loc, values: &[&str]) -> Option<Expr> {
        let (wrap, _) = Wrap::of(values[0])?;
        let texts: Vec<String> = values.iter().map(|v| Wrap::of(v).filter(|(w, _)| *w == wrap).map(|(_, text)| text)).collect::<Option<_>>()?;
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let inner = self.holding(seen, loc, &texts)?;
        let how = match wrap {
            Wrap::Base64 => route::Wrap::Base64,
            Wrap::Base64NoPad => route::Wrap::Base64NoPad,
            Wrap::Base64Url => route::Wrap::Base64Url,
            Wrap::Base64UrlNoPad => route::Wrap::Base64UrlNoPad,
        };
        Some(Expr::Wrapped { of: Box::new(inner), how })
    }

    /// The value is a piece of what the page was asked: the same piece on every sighting.
    fn piece(&self, seen: &[Seen<'a>], loc: &Loc, values: &[&str]) -> Vec<Expr> {
        let len = values[0].chars().count();
        if len < 4 {
            return Vec::new();
        }
        self.askable(seen, loc)
            .into_iter()
            .filter_map(|(_, name, theirs)| {
                let from = theirs[0].find(values[0]).filter(|_| theirs[0].matches(values[0]).count() == 1).map(|at| theirs[0][..at].chars().count())?;
                Some(Expr::Slice { of: Box::new(Expr::Given { name: name.to_string() }), from, len })
            })
            .collect()
    }

    /// The value is a cookie the request carries.
    fn of_the_session(&self, seen: &[Seen<'a>], values: &[&str]) -> Vec<Expr> {
        if values[0].len() < MIN_TRACEABLE || a_plain_word(values[0]) {
            return Vec::new();
        }
        seen[0].exchange.cookies().into_iter().filter(|(_, v)| v == values[0]).map(|(name, _)| Expr::Cookie { name, here: false }).collect()
    }

    /// The value sits in an earlier reply of the first walk. Whether the same place of the same call's reply holds
    /// it on every other walk is for [`Lab::rebuilds`] to say.
    fn read(&self, seen: &[Seen<'a>], values: &[&str]) -> Option<Expr> {
        let first = &seen[0];
        let origin = find_origin_on(self.walks[first.walk].trace, first.at, values[0], first.exchange.url.host_str())?;
        let read = Expr::Read { step: crate::body::step_id(origin.exchange), at: crate::body::at_of(&origin.at) };
        Some(match origin.wrap {
            Some((before, after)) => Expr::Join { parts: vec![Expr::text(before), read, Expr::text(after)], with: String::new() },
            None => read,
        })
    }

    /// The value is, or holds, a reading of the clock.
    fn clock(&self, seen: &[Seen<'a>], values: &[&str]) -> Option<Expr> {
        let form = stamp_form(values[0], said_at(seen[0].exchange)?)?;
        Some(Expr::Stamp { form })
    }

    /// Every place of the call the first walk made at `at`, across its sightings, with the ways that rebuild it.
    pub fn holes(&self, at: usize) -> Vec<Hole> {
        let found = self.sightings(at);
        let seen: Vec<Seen<'a>> = found
            .iter()
            .enumerate()
            .filter_map(|(walk, at)| {
                let at = (*at)?;
                let exchange = self.walks[walk].trace.exchanges.get(at)?;
                Some(Seen { walk, at, exchange, slots: slots(exchange) })
            })
            .collect();
        let Some(first) = seen.first().filter(|s| s.walk == 0) else { return Vec::new() };
        let seen_on = {
            let made: Vec<&Walk> = seen.iter().map(|s| &self.walks[s.walk]).collect();
            let all = axes(self.walks);
            Axes { word: all.word && made.iter().any(|w| w.asked != made[0].asked), session: all.session && made.iter().any(|w| w.session != made[0].session) }
        };
        let mut out = Vec::new();
        for slot in &first.slots {
            let sent: Vec<Option<String>> = (0..self.walks.len()).map(|walk| seen.iter().find(|s| s.walk == walk).and_then(|s| s.slots.iter().find(|t| t.loc == slot.loc)).map(|t| t.value.clone())).collect();
            let hole = |kind: Kind, ways: Vec<Way>, tied: Option<Expr>| Hole { at: slot.loc.clone(), sent: sent.clone(), kind, ways, tied, axes: seen_on };
            // A cookie is the session's, whatever it holds.
            if let Loc::Cookie(name) = &slot.loc {
                out.push(hole(Kind::Session, vec![way(Expr::Cookie { name: name.clone(), here: false })], None));
                continue;
            }
            // A sighting that made the call without this place says the place is not always sent, and nothing more.
            let values: Option<Vec<&str>> = seen.iter().map(|s| s.slots.iter().find(|t| t.loc == slot.loc).map(|t| t.value.as_str())).collect();
            let browsers = matches!(&slot.loc, Loc::Header(name) if crate::slots::is_browser_header(name));
            let Some(values) = values else {
                // A header the browser writes by itself is sent or not as the browser's own state has it.
                out.push(if browsers { hole(Kind::Browsers, vec![way(Expr::text(slot.value.as_str()))], None) } else { hole(Kind::Open, Vec::new(), None) });
                continue;
            };
            let kept = |candidates: Vec<Expr>| candidates.into_iter().find(|e| self.rebuilds(e, &seen, &values));
            let same = values.iter().all(|v| *v == values[0]);
            if same && seen.len() > 1 {
                // The same on walks that differed: not what moved between them. Asked the same thing under its own
                // name on every walk, it is still the caller's to set.
                let own = self.walks[first.walk].asked.iter().find(|(name, v)| key_of(&slot.loc) == Some(name.as_str()) && v == values[0]);
                if let Some((name, v)) = own {
                    out.push(hole(Kind::Callers, vec![way(Self::slot(name, v))], None));
                } else if let Some(cookie) = kept(self.of_the_session(&seen, &values)) {
                    out.push(hole(Kind::Session, vec![way(cookie)], None));
                } else {
                    let tied = if matches!(slot.loc, Loc::Header(_)) { None } else { self.read(&seen, &values).filter(|e| self.rebuilds(e, &seen[..1], &values[..1])) };
                    out.push(hole(Kind::Fixed, vec![way(Expr::text(values[0]))], tied));
                }
                continue;
            }
            if let Some(expr) = kept(self.callers(&seen, &slot.loc))
                .or_else(|| kept(self.holding(&seen, &slot.loc, &values).into_iter().collect()))
                .or_else(|| kept(self.holding_inside(&seen, &slot.loc, &values).into_iter().collect()))
                .or_else(|| kept(self.piece(&seen, &slot.loc, &values)))
            {
                out.push(hole(Kind::Callers, vec![way(expr)], None));
            } else if let Some(expr) = kept(self.of_the_session(&seen, &values)) {
                out.push(hole(Kind::Session, vec![way(expr)], None));
            } else if let Some(expr) = kept(self.read(&seen, &values).into_iter().collect()) {
                out.push(hole(Kind::Read, vec![way(expr)], None));
            } else if let Some(expr) = kept(self.clock(&seen, &values).into_iter().collect()) {
                out.push(hole(Kind::Clock, vec![way(expr)], None));
            } else if browsers {
                out.push(hole(Kind::Browsers, vec![way(Expr::text(values[0]))], None));
            } else if seen.len() == 1 {
                // One sighting: sent as walked, and nothing yet says what it is.
                out.push(hole(Kind::Fixed, vec![way(Expr::text(values[0]))], None));
            } else {
                out.push(hole(Kind::Open, Vec::new(), None));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::sighting::tests::{call, trace, walk};

    fn at<'h>(holes: &'h [Hole], loc: &Loc) -> &'h Hole {
        holes.iter().find(|h| h.at == *loc).unwrap_or_else(|| panic!("no hole at {loc}"))
    }

    fn the_way(hole: &Hole) -> &Expr {
        &hole.ways.first().unwrap_or_else(|| panic!("{} is {:?} with no way", hole.at, hole.kind)).expr
    }

    fn query(k: &str) -> Loc {
        Loc::Query(k.into())
    }

    /// One walk ties a number an advert answered with to the search that also sends it. Two walks for two words
    /// send the same number: it is not the word's, and it is sent as it was. What one walk would have tied it to
    /// is kept beside it, since two walks of one session cannot say the tie is false.
    #[test]
    fn a_value_two_walks_sent_the_same_is_fixed_whatever_one_walk_tied_it_to() {
        let walked = |word: &str| {
            trace(vec![
                call("GET", "https://ads.shop.example/slot", &[], None, r#"{"placement":"8842190117"}"#),
                call("GET", &format!("https://shop.example/api/search?q={word}&placement=8842190117&size=20"), &[], None, "{}"),
            ])
        };
        let (first, second) = (walked("lamp"), walked("desk"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(1);
        let placement = at(&holes, &query("placement"));
        assert_eq!(placement.kind, Kind::Fixed);
        assert_eq!(the_way(placement), &Expr::text("8842190117"));
        assert!(matches!(placement.tied, Some(Expr::Read { .. })), "{:?}", placement.tied);
        assert_eq!(placement.axes, Axes { word: true, session: false });
        assert_eq!(at(&holes, &query("size")).tied, None, "a short number is tied to nothing");
        // One walk alone has only the tie to go on, and says so by its axes.
        let alone = [walk(&first, &[("q", "lamp")])];
        let holes = Lab::new(&alone).holes(1);
        assert_eq!((at(&holes, &query("placement")).kind, at(&holes, &query("placement")).axes), (Kind::Read, Axes::default()));
    }

    #[test]
    fn a_value_that_moves_with_the_word_is_the_callers_however_it_is_written() {
        let walked = |word: &str, plus: &str, dashed: &str, upper: &str, pct: &str| {
            trace(vec![call(
                "POST",
                &format!("https://shop.example/find/{dashed}/all?q={plus}&lang=en"),
                &[("referer", &format!("https://shop.example/search?q={pct}&from=home"))],
                Some(&format!(r#"{{"term":"{upper}","exact":"{word}","page":1}}"#)),
                "{}",
            )])
        };
        let (first, second) = (walked("desk lamp", "desk+lamp", "desk-lamp", "DESK LAMP", "desk%20lamp"), walked("red sofa", "red+sofa", "red-sofa", "RED SOFA", "red%20sofa"));
        let walks = [walk(&first, &[("q", "desk lamp")]), walk(&second, &[("q", "red sofa")])];
        let holes = Lab::new(&walks).holes(0);
        let slot = || Expr::Slot { name: "q".into(), or: Some("desk lamp".into()), optional: false };
        let written = |how| Expr::Written { of: Box::new(slot()), how };
        assert_eq!(the_way(at(&holes, &query("q"))), &slot(), "a query's value is read as it means, and written as a query writes it");
        assert_eq!(the_way(at(&holes, &Loc::Path(1))), &written(How::Dashed));
        assert_eq!(the_way(at(&holes, &Loc::Json("/term".into()))), &written(How::Upper));
        assert_eq!(the_way(at(&holes, &Loc::Json("/exact".into()))), &slot());
        assert_eq!(
            the_way(at(&holes, &Loc::Header("referer".into()))),
            &Expr::Join { parts: vec![Expr::text("https://shop.example/search?q="), written(How::Percent), Expr::text("&from=home")], with: String::new() }
        );
        assert_eq!(at(&holes, &query("lang")).kind, Kind::Fixed);
        assert_eq!(at(&holes, &Loc::Json("/page".into())).kind, Kind::Fixed);
        assert!(holes.iter().filter(|h| h.kind == Kind::Callers).count() == 5, "{:?}", holes.iter().map(|h| (h.at.to_string(), h.kind)).collect::<Vec<_>>());
    }

    #[test]
    fn the_callers_word_inside_a_longer_value_is_written_into_its_place() {
        let packed = |word: &str| Wrap::Base64.close(&format!(r#"{{"query":"{word}","rows":24}}"#));
        let walked = |word: &str| trace(vec![call("GET", &format!("https://shop.example/gql?variables=%7B%22term%22%3A%22{word}%22%2C%22n%22%3A10%7D&s={}", packed(word)), &[], None, "{}")]);
        let (first, second) = (walked("lamp"), walked("sofa"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "sofa")])];
        let holes = Lab::new(&walks).holes(0);
        let slot = || Expr::Slot { name: "q".into(), or: Some("lamp".into()), optional: false };
        assert_eq!(the_way(at(&holes, &query("variables"))), &Expr::Join { parts: vec![Expr::text(r#"{"term":""#), slot(), Expr::text(r#"","n":10}"#)], with: String::new() });
        assert_eq!(
            the_way(at(&holes, &query("s"))),
            &Expr::Wrapped { of: Box::new(Expr::Join { parts: vec![Expr::text(r#"{"query":""#), slot(), Expr::text(r#"","rows":24}"#)], with: String::new() }), how: route::Wrap::Base64 }
        );
    }

    /// A tie is real when it holds on every walk: each walk's own reply, at the same place, holds what that walk
    /// sent. A value an earlier reply holds on one walk and not on the other is not read from it.
    #[test]
    fn a_value_an_earlier_reply_holds_on_every_walk_is_read_from_it() {
        let walked = |word: &str, token: &str, stray: &str| {
            trace(vec![
                call("GET", "https://shop.example/api/session", &[], None, &format!(r#"{{"token":"{token}","seen":"{stray}"}}"#)),
                call("GET", &format!("https://shop.example/api/search?q={word}"), &[("x-token", token), ("x-trace", "b3f1c2a9d4e5")], None, "{}"),
            ])
        };
        let (first, second) = (walked("lamp", "tok_9f8e7d6c5b", "b3f1c2a9d4e5"), walked("desk", "tok_1a2b3c4d5e", "000000000000"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(1);
        let token = at(&holes, &Loc::Header("x-token".into()));
        assert_eq!(token.kind, Kind::Read);
        assert_eq!(the_way(token), &Expr::Read { step: "x0".into(), at: route::At::Json { pointer: "/token".into() } });
        // The trace header is the same on both walks though only the first walk's reply says it: fixed, not read.
        assert_eq!(at(&holes, &Loc::Header("x-trace".into())).kind, Kind::Fixed);
    }

    #[test]
    fn a_cookie_is_the_sessions_and_so_is_a_value_that_is_one() {
        let walked = |word: &str| trace(vec![call("GET", &format!("https://shop.example/api/search?q={word}"), &[("cookie", "sid=s%3Aabc; csrf=9d8c7b6a5f4e"), ("x-csrf-token", "9d8c7b6a5f4e")], None, "{}")]);
        let (first, second) = (walked("lamp"), walked("desk"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        assert_eq!(the_way(at(&holes, &Loc::Cookie("sid".into()))), &Expr::Cookie { name: "sid".into(), here: false });
        let header = at(&holes, &Loc::Header("x-csrf-token".into()));
        assert_eq!((header.kind, the_way(header)), (Kind::Session, &Expr::Cookie { name: "csrf".into(), here: false }));
    }

    #[test]
    fn a_reading_of_the_clock_is_read_anew() {
        // The replies are dated Wed, 11 Nov 2026 12:00:00 GMT: 1794398400 seconds.
        let walked = |word: &str, ms: &str, s: &str| trace(vec![call("GET", &format!("https://shop.example/api/search?q={word}&_={ms}&rid=r-{s}-web&build=1794000000000"), &[], None, "{}")]);
        let (first, second) = (walked("lamp", "1794398399120", "1794398399"), walked("desk", "1794398401877", "1794398401"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        assert_eq!((at(&holes, &query("_")).kind, the_way(at(&holes, &query("_")))), (Kind::Clock, &Expr::Stamp { form: "{ms}".into() }));
        assert_eq!(the_way(at(&holes, &query("rid"))), &Expr::Stamp { form: "r-{s}-web".into() });
        assert_eq!(at(&holes, &query("build")).kind, Kind::Fixed, "a number of the clock's length that is days old is no reading of it");
    }

    #[test]
    fn a_piece_of_what_the_page_was_asked_is_cut_from_it() {
        let walked = |date: &str, time: &str| trace(vec![call("GET", &format!("https://tables.example/api/find?date={date}&time={time}&covers=2"), &[], None, "{}")]);
        let (first, second) = (walked("2027-03-09", "20:30"), walked("2027-04-17", "18:00"));
        let walks = [walk(&first, &[("dateTime", "2027-03-09T20:30:00"), ("covers", "2")]), walk(&second, &[("dateTime", "2027-04-17T18:00:00"), ("covers", "2")])];
        let holes = Lab::new(&walks).holes(0);
        let piece = |from, len| Expr::Slice { of: Box::new(Expr::Given { name: "dateTime".into() }), from, len };
        assert_eq!(the_way(at(&holes, &query("date"))), &piece(0, 10));
        assert_eq!(the_way(at(&holes, &query("time"))), &piece(11, 5));
        // Asked the same on both walks, under its own name: still the caller's to set.
        let covers = at(&holes, &query("covers"));
        assert_eq!((covers.kind, the_way(covers)), (Kind::Callers, &Expr::Slot { name: "covers".into(), or: Some("2".into()), optional: false }));
    }

    /// A value that moved, which nothing the walks hold makes, is not guessed at: it is open, and says what was
    /// different about the walks it was seen on, so what is asked next (another session, the page's code) is known.
    #[test]
    fn a_value_that_moves_with_nothing_the_walks_show_is_open() {
        let walked = |word: &str, trace_id: &str| trace(vec![call("GET", &format!("https://shop.example/api/search?q={word}"), &[("x-trace-id", trace_id)], None, "{}")]);
        let (first, second) = (walked("lamp", "7f3a9c21e5b84d06"), walked("desk", "c40e18b72a9d5f63"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        let id = at(&holes, &Loc::Header("x-trace-id".into()));
        assert_eq!((id.kind, id.ways.len(), id.axes), (Kind::Open, 0, Axes { word: true, session: false }));
        assert_eq!(id.sent, [Some("7f3a9c21e5b84d06".to_string()), Some("c40e18b72a9d5f63".to_string())]);
    }

    /// A header the browser writes by itself moves with the browser's own state, not with anything the page was
    /// asked: it is not open, and is sent as the walk's browser sent it.
    #[test]
    fn a_header_the_browser_writes_by_itself_is_sent_as_the_walks_browser_sent_it() {
        let walked = |word: &str, width: &str| trace(vec![call("GET", &format!("https://shop.example/api/search?q={word}"), &[("sec-ch-viewport-width", width), ("x-app-width", width)], None, "{}")]);
        let (first, second) = (walked("lamp", "1280"), walked("desk", "1432"));
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        let hint = at(&holes, &Loc::Header("sec-ch-viewport-width".into()));
        assert_eq!((hint.kind, the_way(hint)), (Kind::Browsers, &Expr::text("1280")));
        assert_eq!(at(&holes, &Loc::Header("x-app-width".into())).kind, Kind::Open, "a header the page writes is the page's to explain");
        // Sent on one walk and not on the other, it is still the browser's.
        let bare = trace(vec![call("GET", "https://shop.example/api/search?q=desk", &[], None, "{}")]);
        let walks = [walk(&first, &[("q", "lamp")]), walk(&bare, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        assert_eq!(at(&holes, &Loc::Header("sec-ch-viewport-width".into())).kind, Kind::Browsers);
        assert_eq!(at(&holes, &Loc::Header("x-app-width".into())).kind, Kind::Open);
    }

    /// A walk that never made the call says nothing of it: its places are read from the walks that did.
    #[test]
    fn a_walk_that_never_made_the_call_is_no_sighting_of_it() {
        let first = trace(vec![call("GET", "https://shop.example/api/search?q=lamp&n=10", &[], None, "{}")]);
        let second = trace(vec![call("GET", "https://shop.example/api/other", &[], None, "{}")]);
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        let holes = Lab::new(&walks).holes(0);
        assert_eq!(at(&holes, &query("q")).sent, [Some("lamp".to_string()), None]);
        assert_eq!(at(&holes, &query("q")).kind, Kind::Callers, "one sighting reads as one walk does");
        assert_eq!(at(&holes, &query("q")).axes, Axes::default());
    }
}
