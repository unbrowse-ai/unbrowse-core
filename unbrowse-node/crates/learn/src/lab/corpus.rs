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
