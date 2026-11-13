//! The learner by example, read over kept walks. No site is asked.
//!
//! The corpus is read as `lab::kept` reads it.
//!
//! `UNBROWSE_CORPUS=<folder> cargo test -p unbrowse-learn what_two_walks_say -- --nocapture` prints, for each site,
//! what the two walks say of every place of the kept call. It judges nothing. With no corpus named there is nothing
//! to read.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::lab::kept::{asked, by_site, kept_call};
use crate::lab::sighting::Walk;
use crate::lab::synth::{Kind, Lab};

#[test]
fn what_two_walks_say_of_each_place_of_each_kept_call() {
    let Some(corpus) = std::env::var_os("UNBROWSE_CORPUS").map(PathBuf::from) else { return };
    let sites = by_site(&corpus);
    let mut totals: BTreeMap<Kind, usize> = BTreeMap::new();
    let (mut read, mut unseen, mut unkept, mut tied) = (0usize, 0usize, 0usize, 0usize);
    for (site, cases) in &sites {
        let [first, second, ..] = cases.as_slice() else { continue };
        let (Some(call), Some(at)) = (&first.call, kept_call(first)) else {
            unkept += 1;
            println!("{site}: the first walk kept no call that is in it");
            continue;
        };
        let walks = [Walk { trace: &first.trace, asked: asked(first), session: 1 }, Walk { trace: &second.trace, asked: asked(second), session: 1 }];
        let lab = Lab::new(&walks);
        if lab.sightings(at)[1].is_none() {
            unseen += 1;
        }
        let holes = lab.holes(at);
        read += 1;
        let count = |kind: Kind| holes.iter().filter(|h| h.kind == kind).count();
        for hole in &holes {
            *totals.entry(hole.kind).or_default() += 1;
        }
        let ties = holes.iter().filter(|h| h.tied.is_some()).count();
        tied += ties;
        let slots: Vec<String> = {
            let mut names: Vec<String> = holes.iter().filter(|h| h.kind == Kind::Callers).flat_map(|h| h.ways.iter().flat_map(|w| w.expr.slots()).map(String::from).collect::<Vec<_>>()).collect();
            names.sort();
            names.dedup();
            names
        };
        let open: Vec<String> = holes.iter().filter(|h| h.kind == Kind::Open).map(|h| h.at.to_string()).collect();
        let digests: Vec<String> = holes.iter().filter(|h| h.kind == Kind::Digest).map(|h| format!("{} = {}", h.at, serde_json::to_string(&h.ways[0].expr).unwrap_or_default())).collect();
        println!(
            "{site}: {call}{}\n    {} places: {} fixed ({ties} of them tied to a reply by one walk), {} the caller's {slots:?}, {} the session's, {} read, {} the clock, {} digests {digests:?}, {} open {open:?}",
            if lab.sightings(at)[1].is_none() { " (the second walk never made it)" } else { "" },
            holes.len(),
            count(Kind::Fixed),
            count(Kind::Callers),
            count(Kind::Session),
            count(Kind::Read),
            count(Kind::Clock),
            count(Kind::Digest),
            count(Kind::Open),
        );
        let browsers = count(Kind::Browsers);
        if browsers > 0 {
            println!("    and {browsers} the browser wrote by itself");
        }
    }
    println!("\n{read} sites read, {unkept} with no kept call to read, {unseen} whose second walk never made the call; places by kind: {totals:?}; {tied} fixed places one walk would have tied to a reply");
}

/// The body the learner writes for each site's kept call, called for each walk's own values against that walk's
/// recording: does it send what the walk sent, step by step, and come to the walk's own answer? Prints, and judges
/// nothing. Both walks were what the body was learned from, so this is the learner checking its own work; a word
/// neither walk asked is the site's to answer.
#[test]
fn a_body_learned_from_two_walks_is_called_against_each_walks_recording() {
    use crate::lab::call::{call, Stopped};
    use crate::lab::compile;
    use crate::lab::site::Recorded;
    let Some(corpus) = std::env::var_os("UNBROWSE_CORPUS").map(PathBuf::from) else { return };
    let sites = by_site(&corpus);
    let (mut both, mut only, mut part, mut neither, mut unread) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut steps_total = 0usize;
    // The kept calls that are not plain reads, and of those the ones the ledger's rule says only ask.
    let (mut posts, mut asking): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for (site, cases) in &sites {
        let [first, second, ..] = cases.as_slice() else { continue };
        let Some(at) = kept_call(first) else {
            unread += 1;
            continue;
        };
        let walks = [Walk { trace: &first.trace, asked: asked(first), session: 1 }, Walk { trace: &second.trace, asked: asked(second), session: 1 }];
        let lab = Lab::new(&walks);
        let found = lab.sightings(at);
        let Some(body) = compile::route(&lab, at, site) else {
            unread += 1;
            continue;
        };
        steps_total += body.steps.len();
        if let Some(kept) = body.step(&body.answer.step).filter(|s| !matches!(s.method.as_str(), "GET" | "HEAD")) {
            posts.push(format!("{site} {} {}", kept.method, kept.url));
            if !kept.writes {
                asking.push(site.clone());
            }
        }
        let mut said = Vec::new();
        let mut reached = 0;
        for (k, walk) in walks.iter().enumerate() {
            if found[k].is_none() {
                said.push(format!("walk {}: never made the call", k + 1));
                continue;
            }
            let slots: std::collections::HashMap<String, String> = walk.asked.iter().cloned().collect();
            // The session as the walk's own call carried it: a value a page copies from a cookie is made from the jar.
            let jar: std::collections::HashMap<String, String> = found[k].and_then(|i| walk.trace.exchanges.get(i)).map(|e| e.cookies().into_iter().collect()).unwrap_or_default();
            match call(&body, &slots, &jar, 0, &mut Recorded { walk }) {
                // A reply to another sighting of the same call is a reply to the same ask: the walk made it twice.
                Ok(called) => {
                    reached += 1;
                    if called.heard.last().and_then(|(_, at)| *at) != found[k] {
                        said.push(format!("walk {}: answered by another sighting of the same call ({:?})", k + 1, called.heard.last().and_then(|(_, at)| *at)));
                    }
                }
                Err(Stopped::Unheard { step, differs, .. }) => said.push(format!("walk {}: {step} unheard, differing at {differs:?}", k + 1)),
                Err(Stopped::Stuck { step, why }) => said.push(format!("walk {}: {step} could not be built: {why}", k + 1)),
                Err(Stopped::Refused(why)) => said.push(format!("walk {}: {why}", k + 1)),
            }
        }
        let made = found.iter().filter(|f| f.is_some()).count();
        println!("{site}: {} steps, {reached} of {made} walks' answers reached{}", body.steps.len(), if said.is_empty() { String::new() } else { format!("\n    {}", said.join("\n    ")) });
        match (reached, made) {
            (2, 2) => both.push(site.clone()),
            (1, 1) => only.push(site.clone()),
            (0, _) => neither.push(site.clone()),
            _ => part.push(site.clone()),
        }
    }
    println!(
        "\n{} sites' bodies reach both walks' answers; {} reach the one walk that made the call {only:?}; {} reach one walk of two {part:?}; {} reach none {neither:?}; {unread} sites had no kept call; {steps_total} steps in all",
        both.len(),
        only.len(),
        part.len(),
        neither.len()
    );
    println!("{} kept calls are not plain reads, and the ledger's rule says {} of them only ask {asking:?}:\n    {}", posts.len(), asking.len(), posts.join("\n    "));
}
