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

/// Which call two walks say is the answer (`lab::answer`), beside the call a learner kept from the first walk
/// (`learned.json`), for every site walked twice. Prints, with a count of agreements, and judges nothing: where the
/// two differ it says what the two walks' own evidence says of each (whether its reply changed with the value, how
/// many lines say the value back, whether it is the page) and so which of them it favours, and why.
#[test]
fn which_call_two_walks_say_is_the_answer_beside_the_kept_call() {
    use crate::lab::answer::{answer, apart, own_lines_back, says_back, told, Told};
    use crate::lab::sighting::place;
    let Some(corpus) = std::env::var_os("UNBROWSE_CORPUS").map(PathBuf::from) else { return };
    let sites = by_site(&corpus);
    let named = |e: &crate::trace::Exchange| format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), e.url.path());
    let (mut agree, mut differ, mut unsettled, mut unkept, mut both_ways) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut read = 0usize;
    for (site, cases) in &sites {
        let [first, second, ..] = cases.as_slice() else { continue };
        read += 1;
        let walks = [Walk { trace: &first.trace, asked: asked(first), session: 1 }, Walk { trace: &second.trace, asked: asked(second), session: 1 }];
        let (a, b) = apart(&walks[0], &walks[1]);
        // What the two walks say of one call of the first: whether it heard, how many lines say its value back and
        // how many of those the other walk's reply does not hold, whether it is the page, and whether it reads.
        let evidence = |i: usize| {
            let e = &first.trace.exchanges[i];
            (told(&first.trace, i, &a, &second.trace, &b), says_back(&first.trace, i, &a), own_lines_back(&first.trace, i, &a, &second.trace, &b), e.is_main_document(), e.method == "GET")
        };
        let said = |(t, back, own, page, _): (Told, usize, usize, bool, bool)| format!("{t:?}, {back} lines back, {own} of them its own{}", if page { ", the page" } else { "" });
        let pick = answer(&walks);
        // Read the other way, the second walk's pick: the same call when its place, the words struck out, is.
        let theirs = answer(&[Walk { trace: &second.trace, asked: asked(second), session: 1 }, Walk { trace: &first.trace, asked: asked(first), session: 1 }]);
        fn words(v: &[String]) -> Vec<&str> {
            v.iter().map(String::as_str).collect()
        }
        let same_both_ways = matches!((pick, theirs), (Some(x), Some(y)) if place(&first.trace.exchanges[x], &words(&a)) == place(&second.trace.exchanges[y], &words(&b)));
        both_ways += usize::from(same_both_ways);
        let kept = kept_call(first);
        let ours = pick.map(|i| format!("{} ({})", named(&first.trace.exchanges[i]), said(evidence(i)))).unwrap_or_else(|| "none".into());
        let theirs_said = kept.map(|i| format!("{} ({})", named(&first.trace.exchanges[i]), said(evidence(i)))).unwrap_or_else(|| first.call.clone().map(|c| format!("{c} (not in the walk as answered)")).unwrap_or_else(|| "none".into()));
        let verdict = match (pick, kept) {
            (Some(p), Some(k)) if named(&first.trace.exchanges[p]) == named(&first.trace.exchanges[k]) => {
                agree.push(site.clone());
                "AGREE".to_string()
            }
            (None, None) => {
                unsettled.push(site.clone());
                unkept.push(site.clone());
                "the walks settle nothing, and nothing was kept".to_string()
            }
            (Some(p), None) => {
                unkept.push(site.clone());
                let (_, back, _, _, _) = evidence(p);
                format!("nothing kept to set it beside; the walks say the lab's pick heard and says its value back on {back} lines")
            }
            (None, Some(k)) => {
                unsettled.push(site.clone());
                let (t, back, _, _, _) = evidence(k);
                format!("the walks settle nothing: no call both heard and says its value back on two lines; of the kept call they say {t:?} with {back} lines back")
            }
            (Some(p), Some(k)) => {
                differ.push(site.clone());
                let (lt, lb, lo, lp, lr) = evidence(p);
                let (kt, kb, _, kp, kr) = evidence(k);
                debug_assert_eq!(lt, Told::Hears);
                // The rule reads whether a reply changed and how often it says the value; whether those lines are its
                // own is said beside it, since a reply that changed for another reason says the value as often.
                let caveat = if lo < 2 { format!("; but {lo} of the lab's {lb} lines are its own: the other walk's reply holds the rest, so it changed for another reason than the value") } else { String::new() };
                let reason = match kt {
                    Told::Deaf => "DIFFER: the walks favour the lab's pick: the kept call answered the same for both values".to_string(),
                    Told::Unseen => format!("DIFFER: the walks say nothing of the kept call (the second walk made no such call, or its reply says too little to tell apart); of the lab's pick, that it heard and says its value back on {lb} lines"),
                    Told::Hears if kb < 2 => format!("DIFFER: the walks favour the lab's pick: the kept call's reply changed but says its value back on {kb} line(s), the lab's on {lb}"),
                    Told::Hears if kp && !lp => format!("DIFFER: both heard; the kept call is the page ({kb} lines back) and the lab's a call that says it back on {lb}, at least half as often: the same answer without the page around it"),
                    Told::Hears if lr && !kr && kb * 2 >= lb.max(kb) => format!("DIFFER: both heard and say their value back as often ({lb} and {kb} lines); the lab's reads (GET) and the kept call sends a body"),
                    Told::Hears => format!("DIFFER: both heard; the lab's pick says its value back on {lb} lines, the kept call on {kb}{}", if lp { " (the lab's is the page)" } else { "" }),
                };
                format!("{reason}{caveat}")
            }
        };
        println!("{site}: {verdict}\n    lab:  {ours}{}\n    kept: {theirs_said}", if same_both_ways { " (the same read the other way)" } else { "" });
    }
    println!(
        "\n{read} sites walked twice; the lab's pick and the kept call agree on {} {agree:?}, differ on {} {differ:?}; the walks settle nothing on {} {unsettled:?}; {} have no kept call in the walk; on {both_ways} the pick read the other way is the same call",
        agree.len(),
        differ.len(),
        unsettled.len(),
        unkept.len()
    );
}
