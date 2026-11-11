//! Kept walks, read again with no site asked.
//!
//! A change to picking, to inputs or to default fields is judged on the site in front of it and can undo another. The
//! walk is the asset: its capture, kept with the page and the goal it was walked for, reads offline as it read live
//! (`walk_pick`, `route_of` and `fields::defaults_on` are the live learn's own), so the learner runs over every kept
//! walk in seconds and no site is asked.
//!
//! A corpus is a folder of cases. It lives outside the repository: a capture holds the session that walked.
//!
//! ```text
//! <corpus>/<case>/case.json           {"url": "...", "goal": "..."}
//! <corpus>/<case>/learn_<walk>.jsonl  the walk's capture, as the node wrote it
//! <corpus>/<case>/learned.json        what the learner read from it, once kept
//! ```
//!
//! `UNBROWSE_CORPUS=<folder> cargo test -p unbrowse-node-app the_corpus_reads_as_it_was_kept -- --nocapture` reads
//! every case and fails on each that reads otherwise than its `learned.json`. `UNBROWSE_CORPUS_KEEP=1` writes what is
//! read now as `learned.json` instead: for a case's first reading, or once a change is meant. With no corpus named
//! there is nothing to read and the test passes.

use super::*;

/// What the learner reads from one walk, in the words a person compares: the call, who picked it, the caller's
/// values and the fields a call of it hands back.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Learned {
    /// The call kept: its method, host and path, without its query.
    pub call: String,
    pub by: String,
    pub inputs: Vec<String>,
    /// The fields a call hands back by default, when the walk's answer is data.
    pub fields: Vec<String>,
    /// Why nothing was kept, when nothing was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub none: Option<String>,
}

/// The learn of `pick_and_keep`, from the walk alone: no model, no agent's rejection, no trial against the site.
///
/// `visited` is what the kept capture records of where its browser was (`walk::addresses_from_walk`), read as a live
/// walk's is: a capture without a whole record is None, a walk that may have been at an address with a fragment.
pub(super) fn read(url: &str, goal: &str, mut trace: Trace, probes: &[unbrowse_learn::trace::Probe], visited: Option<&[String]>) -> Learned {
    let none = |why: String| Learned { none: Some(why), ..Learned::default() };
    let Some(host) = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)) else { return none("not a URL".into()) };
    if let Err(why) = by_loading(goal) {
        return none(why);
    }
    if let Some(why) = page_unreached(&trace, url) {
        return none(why.to_string());
    }
    let site = walked_site(&trace.exchanges, &host);
    let view = view_of("corpus", url, &site, &trace, 0);
    let (in_path, _) = path_inputs(url, goal, &trace);
    let query_values = asked_values(url, &in_path);
    let pick = {
        let scores = rule_scores(&trace, &view, goal, &query_values, &[]);
        let shown = page_shown(&trace.exchanges, url, &[]);
        let passes = |i: usize| may_answer(&trace, i, goal, url, &query_values, &shown, &view.site);
        walk_pick(&trace, &view, goal, &query_values, scores, &passes, None)
    };
    let Some((index, by, _)) = pick else { return none(NEEDS_HANDS.into()) };
    let picked = trace.exchanges[index].clone();
    trace.inputs = walk_inputs(url, &in_path, &trace.exchanges);
    let route = match route_of(&trace, index, goal, url, true, probes, &[], visited) {
        Ok(route) => route,
        Err(why) => return none(why),
    };
    // The fields, as a first call of the route chooses them (`run`): from the answer, by what the caller asked for.
    let asked: Vec<String> = route.inputs.iter().filter(|i| !i.secret && !i.file).filter_map(|i| i.default.clone()).filter(|v| !unbrowse_learn::slots::bound_by_key(v)).collect();
    let fields = picked.own_json().map(|v| unbrowse_learn::fields::defaults_on(&unbrowse_learn::fields::paths(&v), goal, &asked, &route.root)).unwrap_or_default();
    Learned {
        call: format!("{} {}{}", picked.method, picked.url.host_str().unwrap_or_default(), picked.url.path()),
        by: by.into(),
        inputs: route.inputs.iter().map(|i| i.name.clone()).collect(),
        fields,
        none: None,
    }
}

/// One case of a corpus read now, beside what was kept for it: `Err` says why the folder is no case.
fn read_case(dir: &std::path::Path) -> Result<(Learned, Option<Learned>), String> {
    let case: serde_json::Value = std::fs::read_to_string(dir.join("case.json")).map_err(|e| format!("no case.json: {e}")).and_then(|t| serde_json::from_str(&t).map_err(|e| format!("case.json: {e}")))?;
    let said = |key: &str| case.get(key).and_then(|v| v.as_str()).map(String::from).ok_or(format!("case.json names no {key}"));
    let (url, goal) = (said("url")?, said("goal")?);
    let capture = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x == "jsonl")).ok_or("no capture")?;
    let session = capture.file_stem().and_then(|s| s.to_str()).ok_or("the capture has no name")?;
    let trace = trace_from_walk(dir, session).ok_or("the capture holds no walk")?;
    let probes = unbrowse_learn::walk::probes_from_walk(dir, session);
    let kept = std::fs::read_to_string(dir.join("learned.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    // Where the kept walk's browser was, as its capture records it: never assumed clean.
    let visited = unbrowse_learn::walk::addresses_from_walk(dir, session);
    Ok((read(&url, &goal, trace, &probes, visited.as_deref()), kept))
}

#[test]
fn the_corpus_reads_as_it_was_kept() {
    let Some(corpus) = std::env::var_os("UNBROWSE_CORPUS").map(std::path::PathBuf::from) else { return };
    let keep = std::env::var_os("UNBROWSE_CORPUS_KEEP").is_some();
    store::scratch_home("corpus");
    let mut cases: Vec<std::path::PathBuf> = std::fs::read_dir(&corpus).expect("the corpus folder").flatten().map(|f| f.path()).filter(|p| p.join("case.json").exists()).collect();
    cases.sort();
    let (mut same, mut new, mut changed) = (0, 0, Vec::new());
    for dir in &cases {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match read_case(dir) {
            Err(why) => changed.push(format!("{name}: {why}")),
            Ok((now, kept)) => {
                let said = |l: &Learned| l.none.clone().map(|why| format!("nothing ({why})")).unwrap_or_else(|| format!("{} by {}, inputs {:?}, fields {:?}", l.call, l.by, l.inputs, l.fields));
                match &kept {
                    Some(was) if *was == now => same += 1,
                    Some(was) if !keep => changed.push(format!("{name}:\n    was {}\n    now {}", said(was), said(&now))),
                    _ => {
                        new += 1;
                        println!("{name}: {}", said(&now));
                    }
                }
                if keep {
                    std::fs::write(dir.join("learned.json"), serde_json::to_string_pretty(&now).expect("a reading is JSON")).expect("the case folder takes its reading");
                }
            }
        }
    }
    println!("corpus: {} cases, {same} read as kept, {new} read for the first time{}, {} read otherwise", cases.len(), if keep { " or kept anew" } else { "" }, changed.len());
    assert!(changed.is_empty(), "walks that read otherwise than they were kept:\n{}", changed.join("\n"));
}

/// The reader itself, on a walk small enough to read by eye: the site's search call is kept over the page that
/// renders it, the address's value is the caller's, and the records' names are what a call hands back.
#[test]
fn a_kept_walk_reads_its_call_its_inputs_and_its_fields() {
    store::scratch_home("corpus-reader");
    let walked = |method: &str, url: &str, body: &str, doc: bool| Exchange {
        method: method.into(),
        url: url::Url::parse(url).unwrap(),
        request_headers: Vec::new(),
        request_body: None,
        status: 200,
        response_headers: Vec::new(),
        response_body: Some(body.into()),
        response_mime: if doc { "text/html".into() } else { "application/json".into() },
        resource_type: Some(if doc { "Document" } else { "XHR" }.into()),
        main_frame: Some(true),
    };
    let url = "https://shop.example/search?q=lamps";
    let lamps: Vec<String> = (0..12).map(|n| format!(r#"{{"id":{n},"title":"Brass lamp {n}","price":"EUR {}"}}"#, 40 + n)).collect();
    let trace = Trace {
        exchanges: vec![
            walked("GET", url, "<html><body><div id='app'></div></body></html>", true),
            walked("GET", "https://shop.example/api/search?q=lamps", &format!(r#"{{"query":"lamps","results":[{}]}}"#, lamps.join(",")), false),
        ],
        inputs: Vec::new(),
    };
    let learned = read(url, "search the shop for lamps", trace, &[], None);
    assert_eq!(learned.none, None);
    assert_eq!((learned.call.as_str(), learned.by.as_str()), ("GET shop.example/api/search", "the rule"));
    assert_eq!(learned.inputs, vec!["q".to_string()]);
    assert!(learned.fields.iter().any(|f| f == "results[].title"), "the records' names are handed back: {:?}", learned.fields);
}
