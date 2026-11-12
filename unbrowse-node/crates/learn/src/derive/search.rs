//! The search for how a page made a digest (`learn.derivation`): which standard digest, of which text.
//!
//! A signature is, most often, a digest of things the request already says (its path, the caller's word, a clock
//! reading it also sends) joined with text the page's script holds (a separator, a key). The search tries those: every
//! short run of the request's own values and the script's nearby text, then longer runs of values joined by one
//! separator, with or without a key in front or behind. It answers only an expression whose digest is the recorded
//! value, byte for byte. Nothing here knows a site: the candidates are read from the request and from the walk.

use std::collections::BTreeSet;

use super::expr::{Alg, Expr, Out, Part};
use super::Vector;
use crate::slots::Loc;
use crate::trace::Trace;

/// The most digests one search computes: a signature the search can't explain within this is left unexplained.
const MOST_TRIES: usize = 4_000_000;

/// How much of a script is read on each side of where it names the value.
const BEFORE: usize = 900;
const AFTER: usize = 300;

/// The digests and writings a value could be, from its length and letters alone.
fn shapes(value: &str) -> Vec<(Alg, Out)> {
    let mut out = Vec::new();
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    let hex_upper = |c: char| c.is_ascii_digit() || ('A'..='F').contains(&c);
    for alg in Alg::ALL {
        if value.len() == alg.len() * 2 && value.chars().all(hex) {
            out.push((alg, Out::Hex));
        } else if value.len() == alg.len() * 2 && value.chars().all(hex_upper) {
            out.push((alg, Out::HexUpper));
        }
    }
    if out.is_empty() {
        use base64::Engine;
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(value) {
            out.extend(Alg::ALL.into_iter().filter(|a| a.len() == bytes.len()).map(|a| (a, Out::Base64)));
        }
    }
    out
}

/// The quoted texts a page's code holds near where it names `name`, nearest first: the separators and keys a
/// signature is built with sit beside the line that writes it.
pub fn literals_near(name: &str, walked: &Trace) -> Vec<String> {
    let quoted = regex::Regex::new(r#"["']([^"'\\\n]{1,48})["']"#).expect("static pattern");
    let mut found: Vec<(usize, String)> = Vec::new();
    for e in &walked.exchanges {
        let code = e.resource_type.as_deref().is_some_and(|t| t == "Script" || t == "Document") || e.response_mime.contains("javascript") || e.response_mime.contains("html");
        let Some(body) = e.response_body.as_deref().filter(|_| code) else { continue };
        for (at, _) in body.match_indices(name) {
            let from = (0..=at.saturating_sub(BEFORE)).rev().find(|i| body.is_char_boundary(*i)).unwrap_or(0);
            let to = (at + name.len() + AFTER..=body.len()).find(|i| body.is_char_boundary(*i)).unwrap_or(body.len());
            for m in quoted.captures_iter(&body[from..to]) {
                let text = m[1].to_string();
                let where_ = from + m.get(1).map(|g| g.start()).unwrap_or(0);
                if text != name {
                    found.push((where_.abs_diff(at), text));
                }
            }
        }
    }
    found.sort();
    let mut seen = BTreeSet::new();
    found.into_iter().filter(|(_, t)| seen.insert(t.clone())).map(|(_, t)| t).take(12).collect()
}

/// A thing a signed text may be built from, with what it read as on the walk.
#[derive(Clone)]
struct Atom {
    expr: Expr,
    text: String,
    /// The page's own fixed text, not something the request says.
    fixed: bool,
}

/// What the request says of itself that a signature could cover: the values it sends (the ones a call changes
/// first: its query, its headers, its body's leaves, then its cookies and path), and its parts.
fn said(vector: &Vector) -> Vec<Atom> {
    let rank = |loc: &Loc| match loc {
        Loc::Query(_) | Loc::Header(_) => 0,
        Loc::Json(_) | Loc::Form(_) | Loc::Part(..) => 1,
        Loc::Cookie(_) => 2,
        Loc::Path(_) | Loc::Url => 3,
    };
    let mut sent: Vec<&(Loc, String)> = vector.sent.iter().filter(|(_, v)| !v.is_empty()).collect();
    sent.sort_by_key(|(loc, _)| rank(loc));
    let mut atoms: Vec<Atom> = Vec::new();
    let mut seen = BTreeSet::new();
    for (loc, text) in sent {
        if seen.insert(text.clone()) && atoms.len() < 8 {
            atoms.push(Atom { expr: Expr::Sent { loc: loc.clone() }, text: text.clone(), fixed: false });
        }
    }
    for part in Part::ALL {
        let text = vector.request(|r| Expr::Request { part }.make(r));
        if let Some(text) = text.filter(|t| !t.is_empty() && seen.insert(t.clone())) {
            atoms.push(Atom { expr: Expr::Request { part }, text, fixed: false });
        }
    }
    atoms
}

/// The expression that makes `vector.output`, the value the walk sent at `loc`: a standard digest of the request's
/// own values and the text the page's code holds near the value's name. None when the value is not shaped like a
/// digest, or nothing tried reproduces it.
pub fn digest(vector: &Vector, loc: &Loc, walked: &Trace) -> Option<Expr> {
    let shapes = shapes(&vector.output);
    if shapes.is_empty() {
        return None;
    }
    let name = match loc {
        Loc::Header(name) | Loc::Query(name) | Loc::Form(name) => name.as_str(),
        _ => return None,
    };
    let values = said(vector);
    let fixed: Vec<Atom> = literals_near(name, walked).into_iter().map(|text| Atom { expr: Expr::Text { text: text.clone() }, text, fixed: true }).collect();
    let tries = std::cell::Cell::new(0usize);
    let mut is_it = |parts: &[&Atom]| -> Option<Expr> {
        tries.set(tries.get() + shapes.len());
        let text: String = parts.iter().map(|a| a.text.as_str()).collect();
        let (alg, out) = shapes.iter().copied().find(|(alg, out)| out.write(&alg.digest(text.as_bytes())) == vector.output)?;
        let of = match parts {
            [one] => one.expr.clone(),
            many => Expr::Join { parts: many.iter().map(|a| a.expr.clone()).collect() },
        };
        Some(Expr::Digest { alg, of: Box::new(of), out })
    };

    // Short runs of anything: a value, or a few values and texts in some order.
    let all: Vec<&Atom> = values.iter().chain(&fixed).collect();
    let mut run: Vec<&Atom> = Vec::new();
    if let Some(found) = runs(&all, 4, &mut run, &mut is_it) {
        return Some(found);
    }
    // Longer runs of the request's values joined by one separator, bare or with a key before or after.
    let no_text = Atom { expr: Expr::Text { text: String::new() }, text: String::new(), fixed: true };
    let separators: Vec<&Atom> = std::iter::once(&no_text).chain(fixed.iter().filter(|a| a.text.chars().count() <= 3)).collect();
    let keys: Vec<&Atom> = fixed.iter().filter(|a| a.text.chars().count() > 3).collect();
    let said: Vec<&Atom> = values.iter().collect();
    for k in 2..=said.len().min(6) {
        let mut order: Vec<&Atom> = Vec::new();
        let found = orders(&said, k, &mut order, &mut |order: &[&Atom]| {
            for sep in &separators {
                let mut joined: Vec<&Atom> = Vec::with_capacity(order.len() * 2 + 1);
                for (i, a) in order.iter().enumerate() {
                    if i > 0 && !sep.text.is_empty() {
                        joined.push(sep);
                    }
                    joined.push(a);
                }
                if let Some(found) = is_it(&joined) {
                    return Some(found);
                }
                for key in &keys {
                    for (front, back) in [(Some(*key), None), (None, Some(*key))] {
                        let with: Vec<&Atom> = front.into_iter().chain(joined.iter().copied()).chain(back).collect();
                        if let Some(found) = is_it(&with) {
                            return Some(found);
                        }
                    }
                }
            }
            (tries.get() >= MOST_TRIES).then(|| Expr::Text { text: String::new() })
        });
        match found {
            // The search ran out before it found anything.
            Some(Expr::Text { .. }) => return None,
            Some(found) => return Some(found),
            None => {}
        }
    }
    None
}

/// Every run of 1 to `most` of `atoms`, in every order and with repeats, that says something of the request.
fn runs<'a>(atoms: &[&'a Atom], most: usize, run: &mut Vec<&'a Atom>, is_it: &mut impl FnMut(&[&Atom]) -> Option<Expr>) -> Option<Expr> {
    if !run.is_empty() && run.iter().any(|a| !a.fixed) {
        if let Some(found) = is_it(run) {
            return Some(found);
        }
    }
    if run.len() == most {
        return None;
    }
    for a in atoms {
        run.push(a);
        let found = runs(atoms, most, run, is_it);
        run.pop();
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Every order of `k` different ones of `atoms`.
fn orders<'a>(atoms: &[&'a Atom], k: usize, order: &mut Vec<&'a Atom>, each: &mut impl FnMut(&[&Atom]) -> Option<Expr>) -> Option<Expr> {
    if order.len() == k {
        return each(order);
    }
    for a in atoms {
        if order.iter().any(|o| std::ptr::eq(*o, *a)) {
            continue;
        }
        order.push(a);
        let found = orders(atoms, k, order, each);
        order.pop();
        if found.is_some() {
            return found;
        }
    }
    None
}
