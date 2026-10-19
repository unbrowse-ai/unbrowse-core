//! Session state: what the door mints and what the log records.
//!
//! The shape both consumers share: a minted session (the values a browser walk
//! hands to plain HTTP) and the passive capture's lines (what route learning
//! reads). With these in core, the node stops parsing the same files with its
//! own structs and the CLI stops inventing its own.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// What a browser walk hands to the next caller: cookies and derived tokens.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MintedSession {
    /// Cookie name -> value.
    pub cookies: HashMap<String, String>,
    /// Non-cookie session values a walk issues (headers, tokens).
    pub tokens: HashMap<String, String>,
}

impl MintedSession {
    /// Every value the session carries, cookies and tokens alike.
    pub fn values(&self) -> impl Iterator<Item = (&String, &String)> {
        self.cookies.iter().chain(self.tokens.iter())
    }

    /// Merge another session's values over this one.
    pub fn absorb(&mut self, other: MintedSession) {
        self.cookies.extend(other.cookies);
        self.tokens.extend(other.tokens);
    }
}

/// The session's capture log: one JSON value per line.
pub fn read_capture(path: &Path) -> Vec<serde_json::Value> {
    let Ok(file) = File::open(path) else { return Vec::new() };
    BufReader::new(file)
        .lines()
        .filter_map(|l| l.ok())
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect()
}

/// The capture log for a session inside a capture directory.
pub fn capture_path(dir: &Path, session: &str) -> std::path::PathBuf {
    let name: String = session
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    dir.join(format!("{name}.jsonl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_absorb_over_their_own_values() {
        let mut base = MintedSession {
            cookies: HashMap::from([("a".into(), "1".into())]),
            tokens: HashMap::new(),
        };
        base.absorb(MintedSession {
            cookies: HashMap::from([("a".into(), "2".into()), ("b".into(), "3".into())]),
            tokens: HashMap::from([("t".into(), "x".into())]),
        });
        assert_eq!(base.cookies.get("a").map(String::as_str), Some("2"));
        assert_eq!(base.cookies.len(), 2);
        assert_eq!(base.tokens.len(), 1);
    }

    #[test]
    fn capture_lines_parse_and_bad_lines_skip() {
        let dir = std::env::temp_dir().join(format!("core-session-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = capture_path(&dir, "demo session");
        std::fs::write(&path, "{\"type\":\"exchange\"}\nnot json\n\n{\"type\":\"action\"}\n").unwrap();
        let lines = read_capture(&path);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["type"], "exchange");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
