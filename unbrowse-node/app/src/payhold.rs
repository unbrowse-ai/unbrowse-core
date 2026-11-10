//! The checkout hold: from the moment the owner is asked about paying with a card on a site until the owner says the
//! checkout is finished or dismissed, nothing an agent sets off reaches that site, nor any host the checkout names.
//!
//! One rule, one record. A hold is begun when the node first asks the owner about a card for a site
//! (`api::browse::approve_checkout`) and grows with every host the checkout is measured to name: its frames, its forms'
//! actions, and the hosts the browser's own record shows its pages submitting to. It is crossed by every agent
//! command on a site (`browse::card_gate`) and every request the node sends (`unbrowse_learn::hold`, through
//! `browse::card_holds_host`). Nothing an agent does ends it: not closing the tab, not navigating, not the node
//! restarting (it is kept on disk, the owner's alone, and a file that doesn't read holds every site until the owner
//! dismisses it). It ends only by the owner: a "done" or "dismiss" in their window or dialog (`checkout_release`),
//! the owner's own "done" on the hand-off of the page, or their "no" to the card. A safety expiry of a day ends a hold
//! nobody released.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::store;
use crate::sync::Locked;

/// How long a hold nobody released lasts, in seconds.
pub const SAFETY_EXPIRY: u64 = 24 * 60 * 60;

/// One site's checkout hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    /// The site of the browser the checkout is in.
    pub site: String,
    /// Every other site the checkout names, as far as the browser shows: frames, form actions, submissions.
    #[serde(default)]
    pub hosts: Vec<String>,
    pub since: u64,
    pub until: u64,
    /// What the owner is told when the page is handed to them: what changed that the node didn't do.
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl Hold {
    /// Whether this hold covers `site`.
    pub fn covers(&self, site: &str) -> bool {
        self.site == site || self.hosts.iter().any(|h| h == site)
    }
}

/// The holds, as read from disk: `Err` when the file is there but doesn't read, which holds every site.
#[derive(Debug)]
pub struct Holds {
    list: Result<Vec<Hold>, String>,
    path: Option<PathBuf>,
}

impl Holds {
    /// The holds kept at `path`. A missing file is none; one that doesn't read is `Err`, and holds everything.
    pub fn load(path: &Path) -> Holds {
        let list = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
            Ok(t) => serde_json::from_str::<Vec<Hold>>(&t).map_err(|e| e.to_string()),
        };
        Holds { list, path: Some(path.to_path_buf()) }
    }

    /// Holds kept in memory only: a test's, away from any home.
    #[cfg(test)]
    pub fn in_memory() -> Holds {
        Holds { list: Ok(Vec::new()), path: None }
    }

    fn live(&mut self, now: u64) -> Option<&mut Vec<Hold>> {
        let list = self.list.as_mut().ok()?;
        list.retain(|h| h.until > now);
        Some(list)
    }

    /// Why `site` is held, if it is.
    pub fn held(&mut self, site: &str, now: u64) -> Option<String> {
        let Some(list) = self.live(now) else {
            return Some("the node's record of checkouts in progress doesn't read, so every site is held until the owner dismisses it (unbrowse-node checkout dismiss all)".into());
        };
        list.iter().find(|h| h.covers(site)).map(|h| format!("a card checkout on {} is in the owner's hands until they say it is finished or dismissed", h.site))
    }

    /// Begins a hold on `site`, or adds `hosts` to the one it has.
    pub fn begin(&mut self, site: &str, hosts: &[String], now: u64) -> Result<(), String> {
        let Some(list) = self.live(now) else { return Ok(()) };
        let at = match list.iter().position(|h| h.site == site) {
            Some(at) => at,
            None => {
                list.push(Hold { site: site.into(), hosts: Vec::new(), since: now, until: now + SAFETY_EXPIRY, warnings: Vec::new() });
                list.len() - 1
            }
        };
        for host in hosts {
            if !host.is_empty() && *host != list[at].site && !list[at].hosts.contains(host) {
                list[at].hosts.push(host.clone());
            }
        }
        self.save()
    }

    /// Notes what the owner must be told about `site`'s checkout when it is handed to them.
    pub fn warn(&mut self, site: &str, warning: &str, now: u64) -> Result<(), String> {
        let Some(list) = self.live(now) else { return Ok(()) };
        if let Some(h) = list.iter_mut().find(|h| h.site == site) {
            if !h.warnings.iter().any(|w| w == warning) {
                h.warnings.push(warning.to_string());
            }
        }
        self.save()
    }

    /// The hold `site` is in, if any.
    pub fn of(&mut self, site: &str, now: u64) -> Option<Hold> {
        self.live(now)?.iter().find(|h| h.covers(site)).cloned()
    }

    /// Every live hold; `Err` when the record doesn't read.
    pub fn list(&mut self, now: u64) -> Result<Vec<Hold>, String> {
        match self.live(now) {
            Some(l) => Ok(l.clone()),
            None => Err(self.list.as_ref().err().cloned().unwrap_or_default()),
        }
    }

    /// Ends the hold on `site` (`*`: every hold, and a record that didn't read, which is written afresh). Only the
    /// owner's own act calls this. Returns how many ended.
    pub fn release(&mut self, site: &str, now: u64) -> Result<usize, String> {
        if site == "*" {
            let n = self.list.as_ref().map(Vec::len).unwrap_or(1);
            self.list = Ok(Vec::new());
            self.save()?;
            return Ok(n);
        }
        let Some(list) = self.live(now) else { return Err("the record of checkouts in progress doesn't read: dismiss all of them".into()) };
        let before = list.len();
        list.retain(|h| h.site != site);
        let n = before - list.len();
        self.save()?;
        Ok(n)
    }

    fn save(&self) -> Result<(), String> {
        let (Some(path), Ok(list)) = (&self.path, &self.list) else { return Ok(()) };
        let text = serde_json::to_string(list).map_err(|e| e.to_string())?;
        let part = path.with_extension("json.part");
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&part).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes())).map_err(|e| e.to_string())?;
        std::fs::rename(&part, path).map_err(|e| e.to_string())?;
        let _ = unbrowse_core::keystore::keep_private(path);
        Ok(())
    }
}

fn file() -> PathBuf {
    store::home().join("checkout-holds.json")
}

/// One reader or writer of the holds at a time in this process.
static ONE: Mutex<()> = Mutex::new(());

/// The holds, read from disk each time: the node, the owner's window and the owner's shell (`checkout`) are one record,
/// and a release from any of them holds at once everywhere. The file is small: a site or two.
fn with<T>(f: impl FnOnce(&mut Holds) -> T) -> T {
    #[cfg(test)]
    if !store::has_scratch_home() {
        static MEMORY: Mutex<Option<Holds>> = Mutex::new(None);
        let mut m = MEMORY.locked();
        return f(m.get_or_insert_with(Holds::in_memory));
    }
    let _one = ONE.locked();
    f(&mut Holds::load(&file()))
}

/// Says, at the node's start, a record that doesn't read: every site is held until the owner dismisses it.
pub fn restore() {
    if let Err(e) = list() {
        eprintln!("{} can't be read ({e}): every site is held until the owner dismisses the checkouts (unbrowse-node checkout dismiss all)", file().display());
    }
}

/// Why `site` is held, if it is.
pub fn held(site: &str) -> Option<String> {
    with(|h| h.held(site, store::now()))
}

/// Begins a hold on `site`, or adds `hosts` to it. A hold that can't be written is still kept in memory, and said.
pub fn begin(site: &str, hosts: &[String]) {
    if let Err(e) = with(|h| h.begin(site, hosts, store::now())) {
        eprintln!("couldn't keep the checkout hold on {site} on disk: {e}");
    }
}

/// Notes `warning` for the owner about `site`'s checkout.
pub fn warn(site: &str, warning: &str) {
    let _ = with(|h| h.warn(site, warning, store::now()));
}

/// The hold covering `site`, if any.
pub fn of(site: &str) -> Option<Hold> {
    with(|h| h.of(site, store::now()))
}

/// Every live hold.
pub fn list() -> Result<Vec<Hold>, String> {
    with(|h| h.list(store::now()))
}

/// Ends the hold on `site` (`*`: all). The owner's own act only: a command in their window or dialog, their "done" on
/// the hand-off, or their "no" to the card.
pub fn release(site: &str) -> Result<usize, String> {
    with(|h| h.release(site, store::now()))
}

/// [`release`], said in the activity log as the owner's: the checkout `how` they called it (finished or dismissed).
pub fn release_by(site: &str, how: &str) -> Result<usize, String> {
    let n = release(site)?;
    if n > 0 {
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "you".into(),
            site: site.to_string(),
            what: format!("Said the card checkout was {how}: agents may act on the site again"),
            kind: "vault".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: None,
            note: None,
        });
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hold covers its site and every host the checkout named; nothing ends it but `release`; it outlives a restart
    /// (it is read back from disk); a record that doesn't read holds every site until the owner dismisses all; and a
    /// hold nobody released lapses after a day.
    #[test]
    fn a_checkout_hold_ends_only_by_the_owner_and_outlives_a_restart() {
        let dir = std::env::temp_dir().join(format!("payhold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("checkout-holds.json");
        let mut h = Holds::load(&path);
        assert!(h.held("shop.example", 100).is_none());
        h.begin("shop.example", &["payments.example".into(), "provider.example".into()], 100).unwrap();
        for site in ["shop.example", "payments.example", "provider.example"] {
            assert!(h.held(site, 101).is_some(), "{site}");
        }
        assert!(h.held("other.example", 101).is_none());
        // A restart: the hold is read back.
        let mut again = Holds::load(&path);
        assert!(again.held("payments.example", 102).is_some(), "the hold outlived the restart");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Only release ends it.
        assert_eq!(again.release("shop.example", 103), Ok(1));
        assert!(Holds::load(&path).held("shop.example", 104).is_none());
        // A day later, a hold nobody released lapses.
        let mut h = Holds::load(&path);
        h.begin("late.example", &[], 1000).unwrap();
        assert!(h.held("late.example", 1000 + SAFETY_EXPIRY - 1).is_some());
        assert!(h.held("late.example", 1000 + SAFETY_EXPIRY).is_none());
        // A record that doesn't read holds every site, and only the owner's dismiss-all clears it.
        std::fs::write(&path, "not json").unwrap();
        let mut broken = Holds::load(&path);
        assert!(broken.held("anything.example", 1).is_some());
        assert!(broken.release("anything.example", 1).is_err());
        assert!(broken.release("*", 1).is_ok());
        assert!(Holds::load(&path).held("anything.example", 2).is_none());
    }
}
