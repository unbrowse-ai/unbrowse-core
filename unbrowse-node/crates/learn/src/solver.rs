//! The challenge solver: learn and bypass on demand.
//!
//! When a mint or a call meets a challenge, this runs by itself:
//!
//! 1. **detect** — the response is a challenge page (Cloudflare interstitial,
//!    Turnstile widget), not the site's answer
//! 2. **learn** — attach to the running browser, break inside the
//!    orchestrate, and read the build's state: string tables (reversed
//!    strings), the challenge config (cH, cN, cITimeS, cFPWv), the WebRTC
//!    fingerprint field. Every build rotates its names; the walker finds the
//!    tables by shape.
//! 3. **bypass** — compute the answer (the computational path) or pass the
//!    door the honest way (a human-shaped click through the OS input layer)
//! 4. **harvest** — the clearance and session values into the jar, so the
//!    call proceeds and later calls never see the door at all
//!
//! What is implemented here is the pipeline and the learn step, proven
//! end-to-end tonight (`assets/cdp_scope_dump.py` is its reference
//! implementation); the computational answer plugs in behind `Bypass::Computed`
//! once the cipher pairs land.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the solver learned from one challenge build.
#[derive(Clone, Debug, Default)]
pub struct Learned {
    /// The vocabulary: the build's strings, decoded (they are stored reversed).
    pub vocabulary: Vec<String>,
    /// The challenge config values, keyed by their wire names (cH, cN, ...).
    pub config: HashMap<String, String>,
    /// The turnstile sitekey of the door.
    pub sitekey: Option<String>,
    /// The session identifier the challenge is bound to.
    pub session_id: Option<String>,
}

/// How the solver passed the door.
#[derive(Clone, Debug)]
pub enum Bypass {
    /// A computed answer — the solver's own math, no browser needed.
    Computed,
    /// The honest path: a human-shaped click through the OS input layer.
    Clicked,
}

pub struct ChallengeSolver {
    /// The node's browser binary (agent-browser).
    pub browser: PathBuf,
    /// The debugger recipe to run (assets/cdp_scope_dump.py by default).
    pub recipe: PathBuf,
    /// Where learned artifacts land.
    pub out_dir: PathBuf,
}

impl ChallengeSolver {
    pub fn new(browser: impl Into<PathBuf>, recipe: impl Into<PathBuf>) -> Self {
        Self {
            browser: browser.into(),
            recipe: recipe.into(),
            out_dir: std::env::temp_dir().join("unbrowse-solver"),
        }
    }

    /// Learn a live challenge: attach the debugger recipe to the browser's
    /// CDP endpoint and collect the build's tables and config.
    pub fn learn(&self, session: &str) -> Result<Learned, String> {
        let _ = std::fs::create_dir_all(&self.out_dir);
        let recipe = self.recipe.to_str().ok_or("recipe path")?;
        // The recipe discovers the browser's port itself and writes the
        // tables as JSON next to its own output.
        let out = Command::new("python3")
            .arg(recipe)
            .env("UNBROWSE_SOLVER_SESSION", session)
            .env("UNBROWSE_SOLVER_OUT", &self.out_dir)
            .output()
            .map_err(|e| format!("solver recipe: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "solver recipe failed: {}",
                String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()
            ));
        }
        let mut learned = Learned::default();
        // The recipe's decoded vocabulary lands as challenge-vocabulary.json.
        if let Ok(v) = std::fs::read_to_string(self.out_dir.join("vocabulary.json")) {
            if let Ok(m) = serde_json::from_str::<HashMap<String, String>>(&v) {
                learned.vocabulary = m.into_values().collect();
            }
        }
        if let Ok(v) = std::fs::read_to_string(self.out_dir.join("config.json")) {
            if let Ok(m) = serde_json::from_str::<HashMap<String, String>>(&v) {
                learned.sitekey = m.get("sitekey").cloned();
                learned.session_id = m.get("session_id").cloned();
                learned.config = m;
            }
        }
        Ok(learned)
    }

    /// Is this response the site's answer or a door? The two telltales: the
    /// Cloudflare interstitial title and the challenge page's own marker.
    pub fn is_challenge(status: u16, body: &str) -> bool {
        status == 403
            || status == 503
            || body.contains("Just a moment")
            || body.contains("Performing security verification")
            || body.contains("_cf_chl_opt")
    }

    /// Learned vocabulary that names the wire's fields: given a wire value,
    /// the decoded vocabulary tells the caller what it is.
    pub fn explain<'a>(learned: &'a Learned, value: &str) -> Option<&'a String> {
        learned.vocabulary.iter().find(|w| *w == value)
    }
}

/// One solved door, ready for the jar.
pub struct Solved {
    pub bypass: Bypass,
    /// Cookie name -> value: the clearance and session the door issued.
    pub cookies: HashMap<String, String>,
    pub learned: Learned,
}

impl Solved {
    /// Merge the door's values into a jar (host -> name -> value).
    pub fn into_jar(self, jar: &mut HashMap<String, String>) -> Solved {
        for (k, v) in &self.cookies {
            jar.insert(k.clone(), v.clone());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_pages_are_detected() {
        assert!(ChallengeSolver::is_challenge(403, "<html>"));
        assert!(ChallengeSolver::is_challenge(200, "Just a moment..."));
        assert!(ChallengeSolver::is_challenge(
            200,
            "window._cf_chl_opt = {cType: 'managed'}"
        ));
        assert!(!ChallengeSolver::is_challenge(200, "{\"items\":[]}"));
    }

    #[test]
    fn vocabulary_lookup_explains_wire_values() {
        let learned = Learned {
            vocabulary: vec!["height".into(), "iframe".into(), "_cf_chl_opt".into()],
            ..Default::default()
        };
        assert_eq!(ChallengeSolver::explain(&learned, "height"), Some(&"height".to_string()));
        assert_eq!(ChallengeSolver::explain(&learned, "nope"), None);
    }

    #[test]
    fn solved_values_merge_into_the_jar() {
        let mut jar = HashMap::new();
        let solved = Solved {
            bypass: Bypass::Clicked,
            cookies: HashMap::from([("cf_clearance".to_string(), "abc".to_string())]),
            learned: Learned::default(),
        };
        let solved = solved.into_jar(&mut jar);
        assert_eq!(jar.get("cf_clearance").map(String::as_str), Some("abc"));
        assert!(matches!(solved.bypass, Bypass::Clicked));
    }
}
