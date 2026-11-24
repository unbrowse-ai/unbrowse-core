//! `unbrowse-node browser …` from a shell: which browser the node walks in, and whether a walk may open a window.

use crate::{browsers, store};

const HEADLESS_ON: &str = "on: nothing opens a window; a walk that would need one answers how: browse or says why it can't";

const HEADLESS_OFF: &str = "off: a walk a site refused may open a window, which passes doors a headless browser can't";

/// `unbrowse-node browser …`: the browser add-on, from a shell. The node needs it only to learn a page or to browse
/// one by hand; everything else runs without it.
///
///   unbrowse-node browser [status] [--json]          whether the node has its browser, and which parts it lacks
///   unbrowse-node browser install [--from <path>]    the browser program for this machine (from its release, or the
///                                                    program or package at <path>) and, when there's no Chromium,
///                                                    Chrome for Testing
///   unbrowse-node browser remove [--chromium]        the browser program the node installed (and the Chrome for
///                                                    Testing it downloaded)
///   unbrowse-node browser fetch [on|off]             whether the node fetches the browser itself when something needs it
///   unbrowse-node browser headless [on|off]          whether the node's browser stays headless whatever a site does
pub(crate) fn run(args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = |r: Result<Vec<String>, String>| match r {
        Ok(lines) => {
            lines.iter().for_each(|l| println!("{l}"));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    match words.as_slice() {
        [] | ["status"] | ["status", "--json"] | ["--json"] => {
            let v = browsers::view();
            if words.contains(&"--json") {
                println!("{}", serde_json::json!({ "state": v.state, "program": v.program, "chromium": v.using, "fetch": v.fetch, "missing": browsers::lacking(browsers::Need::Hands) }));
                return 0;
            }
            println!("browser: {}", v.state);
            println!("  program: {}", v.program.as_deref().unwrap_or("none"));
            println!("  chromium: {}", v.using.as_deref().unwrap_or("none"));
            println!("  fetches it when needed: {}", if v.fetch { "yes" } else { "no (unbrowse browser fetch on)" });
            if v.state == "missing" {
                println!("The node runs without it: search, call and the owner's commands work. Learning a page needs a Chromium, and browsing one by hand needs both: `{}` gets them.", browsers::INSTALL);
            }
            0
        }
        ["install"] => said(browsers::install(None)),
        ["install", "--from", from] => said(browsers::install(Some(std::path::Path::new(from)))),
        ["remove"] => said(browsers::remove(false)),
        ["remove", "--chromium"] => said(browsers::remove(true)),
        ["fetch"] => {
            println!("{}", if browsers::fetch_allowed() { "on: the node fetches its browser the first time something needs it" } else { "off: a goal that needs the browser answers browser_missing until it's installed" });
            0
        }
        ["fetch", on @ ("on" | "off")] => {
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.fetch_browser = *on == "on";
            match store::save_settings(&s) {
                Ok(()) => {
                    println!("{}", if s.fetch_browser { "on: the node fetches its browser the first time something needs it" } else { "off: the node never fetches its browser by itself" });
                    0
                }
                Err(e) => {
                    eprintln!("saving the setting: {e}");
                    1
                }
            }
        }
        ["headless"] => {
            println!("{}", if browsers::headless_only() { HEADLESS_ON } else { HEADLESS_OFF });
            0
        }
        ["headless", on @ ("on" | "off")] => {
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.headless_only = *on == "on";
            match store::save_settings(&s) {
                Ok(()) => {
                    println!("{}", if s.headless_only { HEADLESS_ON } else { HEADLESS_OFF });
                    0
                }
                Err(e) => {
                    eprintln!("saving the setting: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node browser [status [--json] | install [--from <path>] | remove [--chromium] | fetch [on|off] | headless [on|off]]");
            2
        }
    }
}
