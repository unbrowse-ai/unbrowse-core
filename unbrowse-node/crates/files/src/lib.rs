//! The formats of the files the node writes. Each file carries its format's version, `"v": n`, so a node can tell a
//! file it knows how to read from one a newer node wrote.
//!
//! - A file of named fields (an object of the node's own) carries `v` beside them: `{"v": 1, "paused": false, ...}`.
//!   A reader that doesn't know `v` (the window, the SDKs, a node from before versions) reads the rest as it always
//!   did.
//! - A file holding a list, or a map keyed by names that aren't the node's (a jar's cookies), is wrapped:
//!   `{"v": 1, "items": [...]}`, so no item can be taken for the version.
//!
//! Version 0 is a file from before files carried versions: no `v`, or not wrapped. Each format lists its steps, one per
//! version: step `n` reads version `n` as version `n + 1`, so the number of steps is the version this build writes. A
//! reader runs every step from the file's version up to its own, so a file of any older version reads, and a step
//! never runs backwards. A file of a version past this build's own was written by a newer node: it is refused with a
//! message saying so, and never written over ([`Format::writable`]), so going back to the newer node finds it as it
//! was left.
//!
//! Every format is one entry in [`ALL`], named for its file. A file the node writes is added here, with a fixture of
//! the oldest form a node ever wrote it in under `fixtures/`, which its reader is tested on.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map, Value};

/// Reads one version of a format's contents as the next. The contents are the file without its version: the fields
/// without `v`, or the items unwrapped.
pub type Step = fn(Value) -> Result<Value, String>;

/// Version 1 of a format is the file as it was before files carried versions, with `v` added: nothing in it changes.
pub fn as_it_was(contents: Value) -> Result<Value, String> {
    Ok(contents)
}

/// How a format carries its version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// An object of the node's own fields, with `v` among them.
    Fields,
    /// Anything else, wrapped as `{"v": n, "items": ...}`.
    Items,
}

/// One file's format.
#[derive(Clone, Copy)]
pub struct Format {
    /// What the format is called, in messages and in its fixture's name.
    pub name: &'static str,
    /// Where the file is, under the node's home (`~/.unbrowse`) unless it says otherwise.
    pub file: &'static str,
    pub shape: Shape,
    /// The steps from each older version: `steps[n]` reads version `n` as version `n + 1`.
    pub steps: &'static [Step],
}

/// Why a file wasn't read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A newer node wrote it: this one reads up to version `reads`.
    Newer { found: u64, reads: u64 },
    /// It isn't this format's JSON at all: torn, edited by hand, or something else.
    Unreadable(String),
}

impl Refusal {
    /// What the owner is told about the file at `path`.
    pub fn message(&self, path: &Path) -> String {
        match self {
            Refusal::Newer { found, reads } => format!(
                "{} was written by a newer Unbrowse node (its format is version {found}; this node reads up to version {reads}). It is \
                 left as it is and never written over: update this node, or move the file aside to start it afresh",
                path.display()
            ),
            Refusal::Unreadable(e) => format!("{} doesn't read ({e})", path.display()),
        }
    }

    pub fn is_newer(&self) -> bool {
        matches!(self, Refusal::Newer { .. })
    }
}

impl Format {
    /// The version this build writes.
    pub const fn version(&self) -> u64 {
        self.steps.len() as u64
    }

    /// A file's version and its contents without it. A file without one is version 0.
    pub fn split(&self, file: Value) -> Result<(u64, Value), String> {
        match self.shape {
            Shape::Fields => {
                let Value::Object(mut fields) = file else { return Err(format!("{} is an object", self.name)) };
                match fields.remove("v") {
                    None => Ok((0, Value::Object(fields))),
                    Some(v) => v.as_u64().map(|n| (n, Value::Object(fields))).ok_or_else(|| format!("its version is a whole number, not {v}")),
                }
            }
            Shape::Items => match file {
                Value::Object(mut o) if o.len() == 2 && o.get("v").is_some_and(Value::is_u64) && o.contains_key("items") => {
                    let v = o.remove("v").and_then(|v| v.as_u64()).unwrap_or(0);
                    Ok((v, o.remove("items").unwrap_or(Value::Null)))
                }
                bare => Ok((0, bare)),
            },
        }
    }

    /// A file's contents as this build's version: an older one stepped forward, a newer one refused.
    pub fn decode(&self, bytes: &[u8]) -> Result<Value, Refusal> {
        let file: Value = serde_json::from_slice(bytes).map_err(|e| Refusal::Unreadable(e.to_string()))?;
        self.decode_value(file)
    }

    /// The same, for a file already parsed (a line of a log).
    pub fn decode_value(&self, file: Value) -> Result<Value, Refusal> {
        let (found, mut contents) = self.split(file).map_err(Refusal::Unreadable)?;
        if found > self.version() {
            return Err(Refusal::Newer { found, reads: self.version() });
        }
        for step in &self.steps[found as usize..] {
            contents = step(contents).map_err(Refusal::Unreadable)?;
        }
        Ok(contents)
    }

    /// A file's contents as `T`.
    pub fn read<T: DeserializeOwned>(&self, bytes: &[u8]) -> Result<T, Refusal> {
        serde_json::from_value(self.decode(bytes)?).map_err(|e| Refusal::Unreadable(e.to_string()))
    }

    /// The file at `path` as `T`: `None` when there is none.
    pub fn read_at<T: DeserializeOwned>(&self, path: &Path) -> Result<Option<T>, Refusal> {
        match std::fs::read(path) {
            Ok(bytes) => self.read(&bytes).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Refusal::Unreadable(e.to_string())),
        }
    }

    /// `value` as this build writes it: with its version.
    pub fn encode<T: Serialize + ?Sized>(&self, value: &T) -> Result<Value, String> {
        let contents = serde_json::to_value(value).map_err(|e| e.to_string())?;
        let v = Value::from(self.version());
        match self.shape {
            Shape::Fields => {
                let Value::Object(fields) = contents else { return Err(format!("{} is an object", self.name)) };
                if fields.contains_key("v") {
                    return Err(format!("{} has a field of its own named v", self.name));
                }
                let mut out = Map::with_capacity(fields.len() + 1);
                out.insert("v".into(), v);
                out.extend(fields);
                Ok(Value::Object(out))
            }
            Shape::Items => {
                let mut out = Map::with_capacity(2);
                out.insert("v".into(), v);
                out.insert("items".into(), contents);
                Ok(Value::Object(out))
            }
        }
    }

    /// The bytes of `value` as this build writes it, compact.
    pub fn to_vec<T: Serialize + ?Sized>(&self, value: &T) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&self.encode(value)?).map_err(|e| e.to_string())
    }

    /// The same, indented for the owner to read.
    pub fn to_vec_pretty<T: Serialize + ?Sized>(&self, value: &T) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(&self.encode(value)?).map_err(|e| e.to_string())
    }

    /// Whether the file at `path` may be written over: not when a newer node wrote it. A file that is missing or
    /// doesn't read may be: there is nothing in it this node could be losing for a newer one.
    pub fn writable(&self, path: &Path) -> Result<(), Refusal> {
        let Ok(bytes) = std::fs::read(path) else { return Ok(()) };
        let Ok(file) = serde_json::from_slice::<Value>(&bytes) else { return Ok(()) };
        match self.split(file) {
            Ok((found, _)) if found > self.version() => Err(Refusal::Newer { found, reads: self.version() }),
            _ => Ok(()),
        }
    }
}

const V1: &[Step] = &[as_it_was];

const fn fields(name: &'static str, file: &'static str) -> Format {
    Format { name, file, shape: Shape::Fields, steps: V1 }
}

const fn items(name: &'static str, file: &'static str) -> Format {
    Format { name, file, shape: Shape::Items, steps: V1 }
}

// The node's own records (`app/src/store.rs`).
pub const SETTINGS: Format = fields("settings", "settings.json");
pub const ROUTE: Format = fields("route", "routes/<id>.json");
/// One line of the activity log: the log is appended to, never written over, so each line carries its version.
pub const ACTIVITY: Format = fields("activity", "activity.jsonl (each line)");
pub const PRICING: Format = fields("pricing", "pricing.json");
pub const HELD: Format = items("held", "held.json");
// Agents and the vault.
pub const AGENTS: Format = items("agents", "agents.json");
pub const VAULT: Format = items("vault", "vault.json");
pub const VAULT_SEALED: Format = items("vault-sealed", "vault.sealed.json");
pub const CARDS: Format = items("cards", "cards.json");
pub const PASSKEYS: Format = items("passkeys", "passkeys.json");
// The owner's choices and the node's own bookkeeping.
pub const TELEMETRY: Format = fields("telemetry", "telemetry.json");
pub const LINK: Format = fields("link", "owner.json");
pub const BROWSER: Format = fields("browser", "browser.json");
pub const REPORTS: Format = fields("reports", "reports.json");
pub const REPORTS_STATE: Format = fields("reports-state", "reports-state.json");
pub const REPORTS_QUEUE: Format = items("reports-queue", "reports-queue.json");
pub const AUTOLIST: Format = fields("autolist", "autolist.json");
pub const LISTINGS: Format = fields("listings", "listings-<chain>-<settlement>.json");
// Updates (`app/src/update.rs`).
pub const TRUST: Format = fields("trust", "trust.json");
pub const KEPT_MANIFEST: Format = fields("kept-manifest", "kept-manifest.json");
// The chain (`app/src/chain.rs`), under the chain's folder (`devnet/` on the devnet).
pub const DEVNET_NETWORK: Format = fields("devnet-network", "devnet/network.json");
pub const DEPLOYMENT: Format = fields("deployment", "<chain>/deployment.json");
pub const NETWORK: Format = fields("network", "networks/<network>.json");
pub const RECEIPTS: Format = items("receipts", "<chain>/receipts/<agent>-<epoch>.json");
pub const OWED: Format = items("owed", "<chain>/owed.json");
pub const WATCHING: Format = items("watching", "<chain>/watching.json");
pub const HANDED: Format = items("handed", "<chain>/handed.json");
pub const SPONSOR: Format = fields("sponsor", "<network>/sponsor.json");
pub const ERC8004: Format = fields("erc8004", "erc8004-<owner>.json");
// The peer network (`app/src/peers.rs`, `crates/net`).
pub const PEER_KEY: Format = fields("peer-key", "peer-key.json");
pub const PEER_PORT: Format = fields("peer-port", "peer-port.json");
pub const PEER_PUBLISHED: Format = fields("peer-published", "peer-published.json");
pub const PEER_TABLE: Format = items("peer-table", "peer-table.json");
pub const SET_ASIDE: Format = items("set-aside", "set-aside.json");
pub const DARK_ENTRIES: Format = items("dark-entries", "dark-entries.json");
/// A node's advertisement to the other nodes on this machine, in `~/.unbrowse-network` (`app/src/network.rs`).
pub const NODE_AD: Format = fields("node-ad", "~/.unbrowse-network/<address>.json");
// The learner's session store (`crates/learn`), beside the node's records.
pub const JAR: Format = items("jar", "jars/<host>.json");
pub const GRAPH: Format = fields("graph", "jars/<host>.graph.json");

/// Every format, one entry per file.
pub const ALL: &[&Format] = &[
    &SETTINGS,
    &ROUTE,
    &ACTIVITY,
    &PRICING,
    &HELD,
    &AGENTS,
    &VAULT,
    &VAULT_SEALED,
    &CARDS,
    &PASSKEYS,
    &TELEMETRY,
    &LINK,
    &BROWSER,
    &REPORTS,
    &REPORTS_STATE,
    &REPORTS_QUEUE,
    &AUTOLIST,
    &LISTINGS,
    &TRUST,
    &KEPT_MANIFEST,
    &DEVNET_NETWORK,
    &DEPLOYMENT,
    &NETWORK,
    &RECEIPTS,
    &OWED,
    &WATCHING,
    &HANDED,
    &SPONSOR,
    &ERC8004,
    &PEER_KEY,
    &PEER_PORT,
    &PEER_PUBLISHED,
    &PEER_TABLE,
    &SET_ASIDE,
    &DARK_ENTRIES,
    &NODE_AD,
    &JAR,
    &GRAPH,
];

/// The fixture of the oldest form a node ever wrote a format's file in, which its reader is tested on:
/// `fixtures/<name>.json` in this crate.
pub fn fixture(format: &Format) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(format!("{}.json", format.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn renamed(mut v: Value) -> Result<Value, String> {
        let o = v.as_object_mut().ok_or("an object")?;
        if let Some(old) = o.remove("old") {
            o.insert("new".into(), old);
        }
        Ok(v)
    }

    fn doubled(mut v: Value) -> Result<Value, String> {
        if let Some(n) = v.get("new").and_then(Value::as_u64) {
            v["new"] = json!(n * 2);
        }
        Ok(v)
    }

    const THREE: Format = Format { name: "three", file: "three.json", shape: Shape::Fields, steps: &[as_it_was, renamed, doubled] };
    const LIST: Format = Format { name: "list", file: "list.json", shape: Shape::Items, steps: &[as_it_was, as_it_was] };

    /// A file of every older version reads as the newest, each step run once and in order, never backwards.
    #[test]
    fn an_older_file_reads_through_every_step_forward() {
        let want = json!({ "new": 8 });
        assert_eq!(THREE.decode(br#"{"old": 4}"#).unwrap(), want, "from before versions");
        assert_eq!(THREE.decode(br#"{"v": 1, "old": 4}"#).unwrap(), want);
        assert_eq!(THREE.decode(br#"{"v": 2, "new": 4}"#).unwrap(), want);
        assert_eq!(THREE.decode(br#"{"v": 3, "new": 8}"#).unwrap(), want, "the newest is read as it is");
        assert_eq!(LIST.decode(b"[1, 2]").unwrap(), json!([1, 2]), "a bare list is from before versions");
        assert_eq!(LIST.decode(br#"{"v": 1, "items": [1, 2]}"#).unwrap(), json!([1, 2]));
    }

    /// A file a newer node wrote is refused, saying so, and may not be written over; an older one, a torn one or
    /// none at all may.
    #[test]
    fn a_newer_file_is_refused_and_never_written_over() {
        let newer = THREE.decode(br#"{"v": 4, "new": 8}"#).unwrap_err();
        assert_eq!(newer, Refusal::Newer { found: 4, reads: 3 });
        let said = newer.message(Path::new("/home/me/.unbrowse/three.json"));
        assert!(said.contains("newer Unbrowse node") && said.contains("version 4") && said.contains("never written over"), "{said}");
        assert_eq!(LIST.decode(br#"{"v": 3, "items": []}"#).unwrap_err(), Refusal::Newer { found: 3, reads: 2 });

        let dir = std::env::temp_dir().join(format!("unbrowse-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("three.json");
        assert!(THREE.writable(&path).is_ok(), "none there");
        std::fs::write(&path, br#"{"v": 4, "new": 8}"#).unwrap();
        assert!(THREE.writable(&path).unwrap_err().is_newer());
        assert!(THREE.read_at::<Value>(&path).unwrap_err().is_newer());
        std::fs::write(&path, br#"{"v": 2, "new": 8}"#).unwrap();
        assert!(THREE.writable(&path).is_ok(), "an older one");
        std::fs::write(&path, br#"{"v": 4, "ne"#).unwrap();
        assert!(THREE.writable(&path).is_ok(), "a torn one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a node writes carries its version, and reads back as what was written.
    #[test]
    fn a_written_file_carries_its_version_and_reads_back() {
        let bytes = THREE.to_vec(&json!({ "new": 8, "other": "x" })).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["v"], 3);
        assert_eq!(THREE.read::<Value>(&bytes).unwrap(), json!({ "new": 8, "other": "x" }));
        let bytes = LIST.to_vec(&[1, 2]).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({ "v": 2, "items": [1, 2] }));
        assert!(THREE.encode(&json!({ "v": "mine" })).is_err(), "a field of its own named v would be taken for the version");
    }

    /// A map whose keys aren't the node's, with a key named `v`, is wrapped, so its `v` is never read as a version.
    #[test]
    fn an_item_named_v_is_never_the_version() {
        let jar = json!({ "v": "cookie-value", "sid": "s" });
        let bytes = JAR.to_vec(&jar).unwrap();
        assert_eq!(JAR.read::<Value>(&bytes).unwrap(), jar);
        assert_eq!(JAR.decode(jar.to_string().as_bytes()).unwrap(), jar, "an old jar with a cookie named v reads as a jar");
    }

    /// Every format the node writes has one entry, a version, and a fixture of its oldest form that reads.
    #[test]
    fn every_format_has_a_version_and_an_old_fixture_that_reads() {
        let mut names = std::collections::HashSet::new();
        for f in ALL {
            assert!(names.insert(f.name), "{} is named once", f.name);
            assert!(f.version() >= 1, "{}", f.name);
            let bytes = std::fs::read(fixture(f)).unwrap_or_else(|e| panic!("{}: {e}", fixture(f).display()));
            let (v, _) = f.split(serde_json::from_slice(&bytes).unwrap()).unwrap();
            assert!(v <= 1, "{}'s fixture is the oldest form: from before versions, or the first", f.name);
            assert!(f.decode(&bytes).is_ok(), "{}", f.name);
        }
    }
}
