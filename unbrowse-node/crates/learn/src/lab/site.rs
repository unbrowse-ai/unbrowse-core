//! The site, as the learner asks it: live, or answered from a recording.
//!
//! Every ask a learn makes of a site goes through [`Site`]. Live, that is the transport. Offline it is a walk
//! answering as the site answered it ([`Recorded`]): a request is answered with the reply to the walked call it
//! is, and a request the walk never made is named as unheard, never guessed at. So a body can be run end to end
//! with no site asked, and what a learner would have had to ask is known.
//!
//! Only the recording is built. The live site, with the budget of asks it is held to and its refusal of any step
//! that may write, is phase 4 of `docs/REBUILD.md`.

use unbrowse_route as route;
use unbrowse_route::Place;

use crate::body::place_of;
use crate::lab::sighting::{same_operation, Walk};
use crate::slots::{is_browser_header, slots};
use crate::trace::Exchange;

/// What a site said to one ask.
#[derive(Clone, Debug)]
pub enum Said {
    /// Its reply, and where in the recording it is when it came from one.
    Reply { at: Option<usize>, reply: Exchange },
    /// The recording holds no such ask: the walked call nearest it, and the places where the ask differs.
    Unheard { nearest: Option<usize>, differs: Vec<String> },
}

/// A site that can be asked.
pub trait Site {
    fn ask(&mut self, step: &route::Step, built: &route::Built) -> Said;
}

/// A walk, answering as the site answered it.
pub struct Recorded<'a> {
    pub walk: &'a Walk<'a>,
}

/// The places of a step whose value is not the site's to match against a recording: a cookie (the session moves
/// through a walk), a header the browser writes by itself, a reading of the clock, and a hole nothing explains,
/// which is sent as one walk sent it.
fn loose(step: &route::Step, at: &Place) -> bool {
    match at {
        Place::Cookie(_) => true,
        Place::Header(name) if is_browser_header(name) => true,
        _ => step.holes.iter().any(|h| h.at == *at && (h.open || h.ways.iter().any(|w| w.expr.all().into_iter().any(|e| matches!(e, route::Expr::Stamp { .. }))))),
    }
}

/// Whether a walked call is at the step's address: the same method and origin, and the same path but for the
/// pieces the step makes for each call.
fn at_the_address(step: &route::Step, e: &Exchange) -> bool {
    let address = step.url.split('?').next().unwrap_or_default().replace('{', "%7B").replace('}', "%7D");
    let Ok(template) = url::Url::parse(&address) else { return false };
    let pieces = |u: &url::Url| u.path().split('/').map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().to_lowercase()).collect::<Vec<_>>();
    let (ours, theirs) = (pieces(&template), pieces(&e.url));
    e.method.eq_ignore_ascii_case(&step.method)
        && template.origin() == e.url.origin()
        && ours.len() == theirs.len()
        && ours.iter().zip(&theirs).all(|(ours, theirs)| ours.starts_with("{path[") || ours == theirs)
}

impl Site for Recorded<'_> {
    fn ask(&mut self, step: &route::Step, built: &route::Built) -> Said {
        let asked: Vec<&str> = self.walk.asked.iter().map(|(_, v)| v.as_str()).collect();
        let ask = Exchange {
            method: built.method.clone(),
            url: built.url.clone(),
            request_headers: built.headers.clone(),
            request_body: built.body.clone(),
            status: 0,
            response_headers: Vec::new(),
            response_body: None,
            response_mime: String::new(),
            resource_type: None,
            main_frame: None,
        };
        let sent = slots(&ask);
        let mut nearest: Option<(usize, Vec<String>)> = None;
        for (i, e) in self.walk.trace.exchanges.iter().enumerate() {
            if !at_the_address(step, e) || !same_operation(&ask, e, &asked) {
                continue;
            }
            let walked = slots(e);
            // Every place the walked call sent a value at, the ask sends the same, and it sends nothing more.
            let mut differs: Vec<String> = Vec::new();
            for s in walked.iter().filter(|s| !loose(step, &place_of(&s.loc))) {
                match sent.iter().find(|t| t.loc == s.loc) {
                    Some(t) if t.value == s.value => {}
                    Some(_) => differs.push(s.loc.to_string()),
                    None => differs.push(format!("{} (not sent)", s.loc)),
                }
            }
            for t in sent.iter().filter(|t| !loose(step, &place_of(&t.loc)) && !walked.iter().any(|s| s.loc == t.loc)) {
                differs.push(format!("{} (the walk sent none)", t.loc));
            }
            if differs.is_empty() {
                return Said::Reply { at: Some(i), reply: e.clone() };
            }
            if nearest.as_ref().is_none_or(|(_, least)| differs.len() < least.len()) {
                nearest = Some((i, differs));
            }
        }
        match nearest {
            Some((i, differs)) => Said::Unheard { nearest: Some(i), differs },
            None => Said::Unheard { nearest: None, differs: Vec::new() },
        }
    }
}
