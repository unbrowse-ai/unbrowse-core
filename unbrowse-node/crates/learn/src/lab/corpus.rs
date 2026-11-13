//! The learner by example, read over kept walks. No site is asked.
//!
//! A corpus is a folder of cases outside the repository (a capture holds the session that walked), laid out as the
//! node's own corpus reader lays it out: `<corpus>/<case>/case.json` with the page and what it was asked,
//! `learn_<walk>.jsonl` with the walk's capture, and `learned.json` naming the call the learner kept. Two cases of
//! one site are two walks of one page for two values.
//!
//! `UNBROWSE_CORPUS=<folder> cargo test -p unbrowse-learn what_two_walks_say -- --nocapture` prints, for each site,
//! what the two walks say of every place of the kept call. It judges nothing. With no corpus named there is nothing
//! to read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::lab::sighting::Walk;
use crate::lab::synth::{Kind, Lab};
use crate::trace::Trace;

struct Case {
    site: String,
    url: String,
    value: String,
    /// The call the learner kept from this walk: its method, host and path.
    call: Option<String>,
    trace: Trace,
}

fn case(dir: &Path) -> Option<Case> {
    let json = |name: &str| std::fs::read_to_string(dir.join(name)).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let case = json("case.json")?;
    let said = |key: &str| case.get(key).and_then(|v| v.as_str()).map(String::from);
    let capture = std::fs::read_dir(dir).ok()?.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x == "jsonl"))?;
    let trace = crate::walk::trace_from_walk(dir, capture.file_stem()?.to_str()?)?;
    let call = json("learned.json").and_then(|l| l.get("call").and_then(|c| c.as_str()).filter(|c| !c.is_empty()).map(String::from));
    Some(Case { site: said("site")?, url: said("url")?, value: said("value").unwrap_or_default(), call, trace })
}

/// What a case's page was asked: its address's own pairs, and the case's value under a name of its own where the
/// address holds it somewhere else (in its path).
fn asked(case: &Case) -> Vec<(String, String)> {
    let mut out = url::Url::parse(&case.url).map(|u| crate::trace::asked_pairs(&u)).unwrap_or_default();
    if !case.value.is_empty() && !out.iter().any(|(_, v)| v.eq_ignore_ascii_case(&case.value)) {
        out.push(("word".into(), case.value.clone()));
    }
    out
}

#[test]
fn what_two_walks_say_of_each_place_of_each_kept_call() {
    let Some(corpus) = std::env::var_os("UNBROWSE_CORPUS").map(PathBuf::from) else { return };
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&corpus).expect("the corpus folder").flatten().map(|f| f.path()).filter(|p| p.join("case.json").exists()).collect();
    dirs.sort();
    let mut sites: BTreeMap<String, Vec<Case>> = BTreeMap::new();
    for dir in &dirs {
        if let Some(case) = case(dir) {
            sites.entry(case.site.clone()).or_default().push(case);
        }
    }
    let mut totals: BTreeMap<Kind, usize> = BTreeMap::new();
    let (mut read, mut unseen, mut unkept, mut tied) = (0usize, 0usize, 0usize, 0usize);
    for (site, cases) in &sites {
        let [first, second, ..] = cases.as_slice() else { continue };
        let Some(call) = &first.call else {
            unkept += 1;
            println!("{site}: the first walk kept no call");
            continue;
        };
        let Some(at) = first.trace.exchanges.iter().position(|e| (200..300).contains(&e.status) && format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), e.url.path()) == *call) else {
            unkept += 1;
            println!("{site}: {call} is not in the first walk");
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
        println!(
            "{site}: {call}{}\n    {} places: {} fixed ({ties} of them tied to a reply by one walk), {} the caller's {slots:?}, {} the session's, {} read, {} the clock, {} open {open:?}",
            if lab.sightings(at)[1].is_none() { " (the second walk never made it)" } else { "" },
            holes.len(),
            count(Kind::Fixed),
            count(Kind::Callers),
            count(Kind::Session),
            count(Kind::Read),
            count(Kind::Clock),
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
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&corpus).expect("the corpus folder").flatten().map(|f| f.path()).filter(|p| p.join("case.json").exists()).collect();
    dirs.sort();
    let mut sites: BTreeMap<String, Vec<Case>> = BTreeMap::new();
    for dir in &dirs {
        if let Some(case) = case(dir) {
            sites.entry(case.site.clone()).or_default().push(case);
        }
    }
    let (mut both, mut only, mut part, mut neither, mut unread) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut steps_total = 0usize;
    for (site, cases) in &sites {
        let [first, second, ..] = cases.as_slice() else { continue };
        let at = first.call.as_ref().and_then(|call| first.trace.exchanges.iter().position(|e| (200..300).contains(&e.status) && format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), e.url.path()) == *call));
        let Some(at) = at else {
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
}
