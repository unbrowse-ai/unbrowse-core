//! One site of a kept corpus, learned by example from its two walks, and called once for a word of your own.
//!
//!     cargo run -p unbrowse-learn --example lab_probe -- <corpus> <site> [word [file]]
//!
//! Without a word it prints the body the two walks bear out for the site's kept call: its steps, what a caller may
//! write, and the places nothing explains. With a word it then sends that one call to the site for the word, over
//! the Chrome-shaped transport under the walk's own user agent, with no session, and prints what came back for a
//! person to read: its first screen, and all of it in `file` when one is named. A step that may write is never
//! sent. One site, one word, one command: this is for driving a site by hand, and it judges nothing.

use std::collections::HashMap;

use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::lab::call::call;
use unbrowse_learn::lab::kept::{asked, by_site, kept_call};
use unbrowse_learn::lab::sighting::Walk;
use unbrowse_learn::lab::site::Live;
use unbrowse_learn::lab::synth::Lab;
use unbrowse_learn::lab::compile;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(corpus), Some(site)) = (args.first(), args.get(1)) else {
        eprintln!("usage: lab_probe <corpus> <site> [word [file]]");
        std::process::exit(2);
    };
    let sites = by_site(std::path::Path::new(corpus));
    let Some([first, second, ..]) = sites.get(site).map(Vec::as_slice) else {
        eprintln!("{site}: the corpus holds no two walks of it");
        std::process::exit(1);
    };
    let Some(at) = kept_call(first) else {
        eprintln!("{site}: the first walk kept no call that is in it");
        std::process::exit(1);
    };
    let walks = [Walk { trace: &first.trace, asked: asked(first), session: 1 }, Walk { trace: &second.trace, asked: asked(second), session: 1 }];
    let lab = Lab::new(&walks);
    let Some(body) = compile::route(&lab, at, site) else {
        eprintln!("{site}: no body could be written for the kept call");
        std::process::exit(1);
    };
    println!("{site}, learned from walks for {:?} and {:?}", first.value, second.value);
    for step in &body.steps {
        let open: Vec<String> = step.holes.iter().filter(|h| h.open).map(|h| h.at.to_string()).collect();
        println!("  {} {} {}  ({} holes{}{})", step.id, step.method, step.url, step.holes.len(), if step.writes { ", may write" } else { "" }, if open.is_empty() { String::new() } else { format!(", open: {open:?}") });
    }
    println!("  a caller may write: {:?}", body.slots.iter().map(|s| format!("{} (walked: {})", s.name, s.example.as_deref().unwrap_or(""))).collect::<Vec<_>>());
    let Some(word) = args.get(2) else { return };
    // The word goes in every slot the first walk filled with the case's own value.
    let slots: HashMap<String, String> = body.slots.iter().filter(|s| s.example.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(&first.value))).map(|s| (s.name.clone(), word.clone())).collect();
    if slots.is_empty() {
        eprintln!("no slot of the body holds the walk's own value {:?}: there is nowhere to write the word", first.value);
        std::process::exit(1);
    }
    let agent = first.trace.exchanges[at].request_header("user-agent").unwrap_or("Mozilla/5.0").to_string();
    let mut transport = ChromeFetch::new().expect("the transport").with_identity(&agent);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let began = std::time::Instant::now();
    match call(&body, &slots, &HashMap::new(), now, &mut Live { fetch: &mut transport, left: body.steps.len() }) {
        Err(stopped) => println!("\n{word:?}: stopped: {stopped:?}"),
        Ok(called) => {
            let reply = called.answer;
            let text = reply.response_body.as_deref().unwrap_or("");
            let says = text.to_lowercase().matches(&word.to_lowercase()).count();
            println!("\n{word:?}: {} in {} ms, {} bytes of {}, says the word {says} times", reply.status, began.elapsed().as_millis(), text.len(), reply.response_mime);
            let shown: String = match reply.own_json() {
                Some(json) => serde_json::to_string_pretty(&json).unwrap_or_default(),
                None => text.to_string(),
            };
            println!("{}", shown.chars().take(1800).collect::<String>());
            if let Some(file) = args.get(3) {
                match std::fs::write(file, &shown) {
                    Ok(()) => println!("\nthe whole reply is in {file}"),
                    Err(e) => eprintln!("{file}: {e}"),
                }
            }
        }
    }
}
