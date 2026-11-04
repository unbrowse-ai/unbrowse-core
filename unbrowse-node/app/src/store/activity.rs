//! The activity (`activity.jsonl`): one line per thing the node did for an agent or the owner, newest last.

use std::fs;
use std::io::Write;

use serde::{Deserialize, Serialize};

use super::*;

/// One thing the node did. Amounts are what moved (negative out, positive in): USDC for fees, deposits and earnings,
/// UNB for the bond. The field is still named `unb` for the files and replies that already carry it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Activity {
    pub at: u64,
    /// Who asked: an agent's name, "You", or "Node" for the node's own work.
    pub who: String,
    pub site: String,
    pub what: String,
    /// call, learn, list, deposit, withdraw, bond, key, claim, approval, vault
    pub kind: String,
    /// passed, failed, waiting, declined, done
    pub result: String,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub unb: Option<f64>,
    #[serde(default)]
    pub tx: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

impl Activity {
    /// A line of the activity at this moment: who did what on which site, of which kind and how it went, with no
    /// timing, amount, transaction or note until the setters below add them.
    pub fn new(who: impl Into<String>, site: impl Into<String>, what: impl Into<String>, kind: impl Into<String>, result: impl Into<String>) -> Activity {
        Activity { at: now(), who: who.into(), site: site.into(), what: what.into(), kind: kind.into(), result: result.into(), ms: None, unb: None, tx: None, note: None }
    }

    /// How long it took, in milliseconds.
    pub fn ms(mut self, ms: impl Into<Option<u64>>) -> Activity {
        self.ms = ms.into();
        self
    }

    /// What it moved, as the struct's `unb` field holds it: USDC for fees, deposits and earnings, UNB for the bond.
    pub fn amount(mut self, amount: impl Into<Option<f64>>) -> Activity {
        self.unb = amount.into();
        self
    }

    /// The transaction it sent.
    pub fn tx(mut self, tx: impl Into<Option<String>>) -> Activity {
        self.tx = tx.into();
        self
    }

    /// What the owner should know besides.
    pub fn note(mut self, note: impl Into<Option<String>>) -> Activity {
        self.note = note.into();
        self
    }
}

pub fn log_activity(a: &Activity) {
    log_activity_in(&home(), a)
}

/// The same, into the activity log kept in `dir`.
/// Appends `a` to the activity log in `dir`. The activity is the owner's record of what agents and the node did, so a
/// line that can't be written is said in the log rather than lost without a word; what it records goes on either way.
pub fn log_activity_in(dir: &std::path::Path, a: &Activity) {
    let path = dir.join("activity.jsonl");
    if let Err(e) = append_activity(dir, &path, a) {
        eprintln!("activity: couldn't write {} to {}: {e}", a.what, path.display());
    }
}

fn append_activity(dir: &std::path::Path, path: &std::path::Path, a: &Activity) -> Result<(), String> {
    unbrowse_learn::client::private_dir(dir).map_err(|e| e.to_string())?;
    // Narrowing a folder kept from before is best done, never a reason to drop the line.
    if let Err(e) = unbrowse_learn::client::narrow(dir) {
        eprintln!("activity: couldn't narrow {} to the owner: {e}", dir.display());
    }
    // Who called what on which site, for the owner alone.
    let mut f = unbrowse_learn::client::private_file(path, true).map_err(|e| e.to_string())?;
    let line = unbrowse_files::ACTIVITY.to_vec(a)?;
    writeln!(f, "{}", String::from_utf8_lossy(&line)).map_err(|e| e.to_string())
}

/// The newest `limit` lines, newest first.
pub fn read_activity(limit: usize) -> Vec<Activity> {
    let Ok(s) = fs::read_to_string(home().join("activity.jsonl")) else { return Vec::new() };
    // A line a newer node appended is left out: this node can't say what it means.
    let line = |l: &str| serde_json::from_value(unbrowse_files::ACTIVITY.decode(l.as_bytes()).ok()?).ok();
    let mut out: Vec<Activity> = s.lines().rev().filter_map(line).take(limit).collect();
    out.truncate(limit);
    out
}
