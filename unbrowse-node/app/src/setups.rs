//! Runs what a site needs done by hand (`unbrowse_learn::setup`) in the site's own browser: a sign-in when a call finds
//! its session gone, a choice when the site asks it again. What the steps earn lands in the site's jar, and the call
//! goes on from there.
//!
//! A sign-in typed again and again is how an account gets locked, so one that didn't take isn't tried again for an hour,
//! and the owner hears of it. A secret goes in through the vault's own checked fill (`browse::fill_from_vault`), which
//! holds it to the login's site and to a password or code field; only a route this node learned reaches here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use unbrowse_learn::setup::{self, Kind, Setup, Step};

use crate::store;

/// How long a sign-in that didn't take rests before the node tries it again.
const REST_AFTER_FAILING: Duration = Duration::from_secs(3600);

/// How long a step waits for the element it aims at, and how long the last step gets to land.
const STEP_WAIT_MS: &str = "15000";
const LANDING_MS: &str = "2500";

/// How often, and how many times, the node looks for the page a sign-in lands on before calling it failed.
const LOOK_EVERY_MS: &str = "1000";
const LOOKS_AFTER_SENDING: usize = 20;

static FAILED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn path(site: &str) -> PathBuf {
    store::home().join("setups").join(format!("{site}.json"))
}

pub fn load(site: &str) -> Vec<Setup> {
    store::read_json(&path(site), &unbrowse_files::SETUPS)
}

/// Keeps what the browsing in `session` shows `site` needs done.
pub fn note(site: &str, session: &unbrowse_learn::session::Session) {
    let fresh = setup::read(session, site);
    if fresh.is_empty() {
        return;
    }
    let kept = load(site);
    let merged = setup::merge(kept.clone(), fresh);
    if merged != kept {
        if let Err(e) = store::write_json(&path(site), &unbrowse_files::SETUPS, &merged) {
            eprintln!("   [setup] {site}: {e}");
        }
    }
}

fn resting(site: &str) -> bool {
    FAILED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).get(site).is_some_and(|at| at.elapsed() < REST_AFTER_FAILING)
}

fn rest(site: &str) {
    FAILED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(site.to_string(), Instant::now());
}

fn command(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// How many elements the browser's answer to `get count` says it found.
fn counted(said: &str) -> usize {
    said.split(|c: char| !c.is_ascii_digit()).find(|p| !p.is_empty()).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Takes `s`'s steps through `act` (a browser command) and `vault` (a fill the vault types). A sign-in's first field
/// not being on its page means the site didn't ask: the session is alive, and nothing is typed. One whose last login
/// field is still there after it was sent didn't take.
fn steps(s: &Setup, act: &mut dyn FnMut(&[String]) -> Result<String, String>, vault: &mut dyn FnMut(&[String]) -> Result<String, String>) -> Result<(), String> {
    act(&command(&["open", &s.page]))?;
    let aimed = |f: fn(&Step) -> bool| s.steps.iter().filter(|x| f(x)).filter_map(Step::at).next_back();
    if s.kind == Kind::SignIn {
        if let Some(first) = s.steps.iter().find_map(Step::at) {
            let _ = act(&command(&["wait", first, "--timeout", LANDING_MS]));
            if counted(&act(&command(&["get", "count", first]))?) == 0 {
                return Ok(());
            }
        }
    }
    for step in &s.steps {
        if let Some(at) = step.at() {
            act(&command(&["wait", at, "--timeout", STEP_WAIT_MS])).map_err(|e| format!("the page has no {at}: {e}"))?;
        }
        match step {
            Step::Fill { at, value } if value.starts_with("vault:") => vault(&command(&["fill", at, value])).map(drop)?,
            Step::Fill { at, value } => act(&command(&["fill", at, value])).map(drop)?,
            Step::Select { at, value } => act(&command(&["select", at, value])).map(drop)?,
            Step::Check { at } => act(&command(&["check", at])).map(drop)?,
            Step::Uncheck { at } => act(&command(&["uncheck", at])).map(drop)?,
            Step::Click { at } => act(&command(&["click", at])).map(drop)?,
            Step::Press { key } => act(&command(&["press", key])).map(drop)?,
        }
    }
    // A site takes its time over a sign-in: the page it lands on is watched for, never assumed after a fixed wait, since a
    // slow answer read as a failed one rests a login that worked.
    let Some(login) = aimed(|x| matches!(x, Step::Fill { value, .. } if value.starts_with("vault:"))).filter(|_| s.kind == Kind::SignIn) else {
        act(&command(&["wait", LANDING_MS]))?;
        return Ok(());
    };
    for _ in 0..LOOKS_AFTER_SENDING {
        act(&command(&["wait", LOOK_EVERY_MS]))?;
        if counted(&act(&command(&["get", "count", login]))?) == 0 {
            return Ok(());
        }
    }
    Err("the login was sent, and the page still asks for it".into())
}

/// Runs `s` for `site`, leaving the browser open: the caller ends it with `browse::heal_done`. `node` opens the vault; a
/// choice needs none.
pub fn run(s: &Setup, site: &str, who: &str, node: Option<&crate::Node>) -> Result<(), String> {
    if s.kind == Kind::SignIn && resting(site) {
        return Err("signing in didn't take a while ago, so the node isn't trying again yet".into());
    }
    let mut act = |args: &[String]| crate::browse::act(args, Some(site), who, crate::browse::HEAL);
    let mut vault = |args: &[String]| {
        let node = node.ok_or("nothing here can open the vault")?;
        crate::browse::fill_from_vault(args, Some(site), who, crate::browse::HEAL, node.key()?)
    };
    let done = steps(s, &mut act, &mut vault);
    if done.is_err() && s.kind == Kind::SignIn {
        rest(site);
    }
    store::log_activity(&store::Activity {
        at: store::now(),
        who: who.to_string(),
        site: site.to_string(),
        what: match s.kind {
            Kind::SignIn => "Signed in again with the steps it learned".to_string(),
            Kind::Choice => format!("Answered \"{}\" as the owner's browsing did", s.asks.as_deref().unwrap_or("the site's question")),
        },
        kind: "setup".into(),
        result: if done.is_ok() { "done" } else { "failed" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: done.as_ref().err().map(|e| e.chars().take(200).collect()),
    });
    done
}

/// Runs `s`, ends the browsing, and hands back the session it left for `host`.
pub fn earn(s: &Setup, host: &str, site: &str, who: &str, node: Option<&crate::Node>) -> Option<HashMap<String, String>> {
    let done = run(s, site, who, node);
    if done.is_ok() {
        crate::learn::refresh_jar(host, site);
    }
    crate::browse::heal_done(site);
    match done {
        Ok(()) => Some(store::read_json(&store::jar_path(host), &unbrowse_files::JAR)),
        Err(e) => {
            eprintln!("   [setup] {site}: {e}");
            None
        }
    }
}

/// What a call hands the route client: signs the site in again, when the node knows how.
pub fn signing_in(site: String, host: String, who: String, node: Option<Arc<crate::Node>>) -> Option<Box<dyn FnMut() -> Option<HashMap<String, String>> + Send>> {
    let s = load(&site).into_iter().find(|s| s.kind == Kind::SignIn)?;
    Some(Box::new(move || earn(&s, &host, &site, &who, node.as_deref())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn sign_in() -> Setup {
        Setup {
            kind: Kind::SignIn,
            page: "https://shop.example/login".into(),
            asks: None,
            earns: Vec::new(),
            steps: vec![
                Step::Fill { at: "#email".into(), value: "me@mail.example".into() },
                Step::Fill { at: "#password".into(), value: "vault:shop.example:me".into() },
                Step::Click { at: "#go".into() },
            ],
        }
    }

    /// Plays the browser: `fields` says how many of each selector the page holds, before and after the login is sent.
    fn play(s: &Setup, before: usize, after: usize) -> (Result<(), String>, Vec<String>, Vec<String>) {
        let sent = RefCell::new(false);
        let (log, typed) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let mut act = |a: &[String]| {
            log.borrow_mut().push(a.join(" "));
            if a[0] == "click" {
                *sent.borrow_mut() = true;
            }
            Ok(if a[0] == "get" { format!("{}", if *sent.borrow() { after } else { before }) } else { String::new() })
        };
        let mut vault = |a: &[String]| {
            typed.borrow_mut().push(a.join(" "));
            Ok(String::new())
        };
        let done = steps(s, &mut act, &mut vault);
        (done, log.into_inner(), typed.into_inner())
    }

    /// The login goes through the vault's fill, as its name: the browser command line never holds it.
    #[test]
    fn a_login_goes_in_through_the_vault() {
        let (done, log, typed) = play(&sign_in(), 1, 0);
        assert_eq!(done, Ok(()));
        assert_eq!(typed, ["fill #password vault:shop.example:me"]);
        assert!(log.iter().any(|l| l == "fill #email me@mail.example"));
        assert!(!log.iter().any(|l| l.contains("vault:")), "{log:?}");
    }

    /// The site didn't ask: the session is alive, and a sign-in typed over it would only risk it.
    #[test]
    fn a_session_still_alive_types_nothing() {
        let (done, log, typed) = play(&sign_in(), 0, 0);
        assert_eq!(done, Ok(()));
        assert!(typed.is_empty());
        assert!(!log.iter().any(|l| l.starts_with("fill") || l.starts_with("click")));
    }

    /// The login field still there after sending is a wrong password or a new question: that's a failure, whatever the
    /// browser said of each step.
    #[test]
    fn a_page_still_asking_after_the_login_went_is_a_failure() {
        let (done, _, _) = play(&sign_in(), 1, 1);
        assert!(done.unwrap_err().contains("still asks"));
    }

    /// The walk that exposed it: a slow site was still on the sign-in page at a fixed wait, which read as a wrong password
    /// and rested a login that worked. The page is watched until the field goes.
    #[test]
    fn a_slow_sign_in_is_waited_for() {
        let looks = RefCell::new(0);
        let mut act = |a: &[String]| {
            if a[0] == "get" {
                *looks.borrow_mut() += 1;
                return Ok(if *looks.borrow() < 6 { "1" } else { "0" }.to_string());
            }
            Ok(String::new())
        };
        let mut vault = |_: &[String]| Ok(String::new());
        assert_eq!(steps(&sign_in(), &mut act, &mut vault), Ok(()));
    }

    /// Failing rests the site, so calls that keep failing never keep typing a login.
    #[test]
    fn a_sign_in_that_failed_rests() {
        assert!(!resting("rest.example"));
        rest("rest.example");
        assert!(resting("rest.example"));
        assert!(run(&sign_in(), "rest.example", "agent", None).unwrap_err().contains("isn't trying again"));
    }

    #[test]
    fn counts_are_read_from_what_the_browser_said() {
        assert_eq!(counted("3"), 3);
        assert_eq!(counted("{\"count\":12}"), 12);
        assert_eq!(counted(""), 0);
    }
}
