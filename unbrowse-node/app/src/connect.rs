//! Connects the MCP clients on this machine to the node: Claude Code, Claude Desktop, Cursor and Codex, each through its
//! own config file, with no terminal. The window's Connect button (`agent_connect`) and `unb connect --client` both come
//! here. Every client gets the same stdio entry, `<unb> mcp --agent first` with the node's address in its environment:
//! no token in any file, argument or line printed, since `unb mcp` reads the agent's token from the owner's grant.
//!
//! Each write keeps the file as it was beside it (`<file>.before-unbrowse-<time>`, owner-only), touches only the
//! `unbrowse` entry, replaces one an older Unbrowse wrote, and leaves one no Unbrowse wrote alone, saying so. The entry is
//! started and asked for its tools before any file is written, so a client is never pointed at a server that doesn't
//! answer. What each run changed is kept in a record, and `undo` puts every entry back as it was.
//!
//! Only std, serde_json, toml_edit and `legacy` (the classifier of older entries): both the node and `unb` include it.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::legacy::{self, Kind, Machine};

/// The name every client knows the node's server by.
pub const NAME: &str = "unbrowse";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    Codex,
}

pub const ALL: [Client; 4] = [Client::ClaudeCode, Client::ClaudeDesktop, Client::Cursor, Client::Codex];

impl Client {
    pub fn id(self) -> &'static str {
        match self {
            Client::ClaudeCode => "claude_code",
            Client::ClaudeDesktop => "claude_desktop",
            Client::Cursor => "cursor",
            Client::Codex => "codex",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Client::ClaudeCode => "Claude Code",
            Client::ClaudeDesktop => "Claude Desktop",
            Client::Cursor => "Cursor",
            Client::Codex => "Codex",
        }
    }

    /// A client by its id, or as a command line spells it (`claude-desktop`).
    pub fn from_id(id: &str) -> Option<Client> {
        let id = id.trim().to_ascii_lowercase().replace('-', "_");
        ALL.into_iter().find(|c| c.id() == id)
    }

    /// Whether the client reads its config only as it starts, so a running one needs reopening. Claude Code and Codex
    /// start a new process for each session, which reads it afresh.
    pub fn restart_needed(self) -> bool {
        matches!(self, Client::ClaudeDesktop | Client::Cursor)
    }

    /// The file its MCP servers are kept in.
    pub fn config(self, m: &Machine) -> PathBuf {
        match self {
            Client::ClaudeCode => m.claude_json(),
            Client::ClaudeDesktop => claude_desktop_dir(m).join("claude_desktop_config.json"),
            Client::Cursor => m.home.join(".cursor").join("mcp.json"),
            Client::Codex => m.codex_toml(),
        }
    }

    /// Whether the client is installed here: the folder it keeps its settings in exists.
    pub fn found(self, m: &Machine) -> bool {
        match self {
            Client::ClaudeCode => m.claude_json().exists() || m.claude_dir().exists(),
            Client::ClaudeDesktop => claude_desktop_dir(m).exists(),
            Client::Cursor => m.home.join(".cursor").exists(),
            Client::Codex => m.codex_toml().parent().is_some_and(Path::exists),
        }
    }
}

/// Claude Desktop's folder: Application Support on a Mac, `%APPDATA%` on Windows, the config home elsewhere.
fn claude_desktop_dir(m: &Machine) -> PathBuf {
    if cfg!(target_os = "macos") {
        m.home.join("Library").join("Application Support").join("Claude")
    } else if cfg!(windows) {
        m.home.join("AppData").join("Roaming").join("Claude")
    } else {
        m.xdg_config_home.clone().unwrap_or_else(|| m.home.join(".config")).join("Claude")
    }
}

/// The entry a client starts: `unb mcp --agent first`, the node's address in its environment.
pub fn entry(unb: &Path, node: &str) -> Value {
    json!({ "command": unb.display().to_string(), "args": ["mcp", "--agent", "first"], "env": { "UNBROWSE_NODE": node } })
}

/// The entry as `client` keeps it: Claude Code names its transport, the others take the bare entry.
fn entry_for(client: Client, entry: &Value) -> Value {
    let mut e = entry.clone();
    if client == Client::ClaudeCode {
        e["type"] = json!("stdio");
    }
    e
}

fn same(a: &Value, b: &Value) -> bool {
    a.get("command") == b.get("command") && a.get("args") == b.get("args") && a.get("env") == b.get("env") && a.get("url").is_none() && b.get("url").is_none()
}

/// One client as the window lists it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Status {
    pub id: &'static str,
    pub name: &'static str,
    pub found: bool,
    /// Its `unbrowse` entry is this node's, exactly as connect writes it.
    pub connected: bool,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Every client this machine could have, found or not, and whether each is connected to the node by `entry`.
pub fn clients(m: &Machine, entry: &Value) -> Vec<Status> {
    ALL.into_iter()
        .map(|c| {
            let file = c.config(m);
            let (connected, note) = match current(c, &file) {
                Err(e) => (false, Some(e)),
                Ok(None) => (false, None),
                Ok(Some(have)) if same(&have, &entry_for(c, entry)) => (true, None),
                Ok(Some(have)) => match legacy::classify(&have, &m.node) {
                    Kind::Unknown => (false, Some(format!("{} already has an \"unbrowse\" server that Unbrowse didn't add: it is left as it is", c.name()))),
                    Kind::Legacy => (false, Some("an older Unbrowse's server is there: Connect replaces it".into())),
                    Kind::Core => (false, Some("an Unbrowse server for another address or agent is there: Connect replaces it".into())),
                },
            };
            Status { id: c.id(), name: c.name(), found: c.found(m), connected, path: file.display().to_string(), note }
        })
        .collect()
}

// ---- reading and writing each client's file ----

fn read_text(file: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("couldn't read {}: {e}", file.display())),
    }
}

fn parse_json(file: &Path, text: Option<&str>) -> Result<Map<String, Value>, String> {
    match text.map(str::trim) {
        None | Some("") => Ok(Map::new()),
        Some(t) => match serde_json::from_str::<Value>(t) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err(format!("{} isn't a JSON object, so it was left as it is", file.display())),
        },
    }
}

/// The client's `unbrowse` entry now, if it has one. A file that can't be read as its client's format is an error, and
/// nothing is written to it.
fn current(c: Client, file: &Path) -> Result<Option<Value>, String> {
    let text = read_text(file)?;
    match c {
        Client::Codex => codex_entry(file, text.as_deref().unwrap_or("")),
        _ => Ok(parse_json(file, text.as_deref())?.get("mcpServers").and_then(|s| s.get(NAME)).cloned()),
    }
}

/// Codex's `[mcp_servers.unbrowse]`, as JSON. One written inline (`mcp_servers = { … }`, `mcp_servers.unbrowse = …`)
/// is one this file can't rewrite line by line: an error names it, and the owner edits it.
fn codex_entry(file: &Path, text: &str) -> Result<Option<Value>, String> {
    let doc: toml_edit::DocumentMut = text.parse().map_err(|_| format!("{} isn't valid TOML, so it was left as it is", file.display()))?;
    let Some(servers) = doc.get("mcp_servers") else { return Ok(None) };
    let Some(table) = servers.as_table() else {
        return Err(format!("{} keeps mcp_servers on one line: add the unbrowse server there by hand", file.display()));
    };
    let Some(ours) = table.get(NAME) else { return Ok(None) };
    let Some(t) = ours.as_table() else {
        return Err(format!("{} keeps mcp_servers.unbrowse on one line: change it there by hand", file.display()));
    };
    let mut e = Map::new();
    for (k, v) in t.iter() {
        e.insert(k.to_string(), toml_json(v));
    }
    Ok(Some(Value::Object(e)))
}

fn toml_json(item: &toml_edit::Item) -> Value {
    match item {
        toml_edit::Item::Value(v) => toml_value(v),
        toml_edit::Item::Table(t) => Value::Object(t.iter().map(|(k, v)| (k.to_string(), toml_json(v))).collect()),
        _ => Value::Null,
    }
}

fn toml_value(v: &toml_edit::Value) -> Value {
    match v {
        toml_edit::Value::String(s) => json!(s.value()),
        toml_edit::Value::Integer(i) => json!(i.value()),
        toml_edit::Value::Boolean(b) => json!(b.value()),
        toml_edit::Value::Array(a) => Value::Array(a.iter().map(toml_value).collect()),
        toml_edit::Value::InlineTable(t) => Value::Object(t.iter().map(|(k, v)| (k.to_string(), toml_value(v))).collect()),
        _ => Value::Null,
    }
}

/// Whether a TOML header line opens `[mcp_servers.unbrowse]` or one of its sub-tables.
fn our_codex_header(line: &str) -> Option<bool> {
    let t = line.trim_start();
    if !t.starts_with('[') {
        return None;
    }
    let t: String = t.split('#').next().unwrap_or("").chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect();
    Some(t == "[mcp_servers.unbrowse]" || t.starts_with("[mcp_servers.unbrowse."))
}

/// `text` without the `[mcp_servers.unbrowse]` table and its sub-tables, and what was taken out.
fn codex_without(text: &str) -> (String, String) {
    let (mut kept, mut taken, mut dropping) = (String::new(), String::new(), false);
    for line in text.split_inclusive('\n') {
        if let Some(ours) = our_codex_header(line) {
            dropping = ours;
        }
        if dropping { taken.push_str(line) } else { kept.push_str(line) }
    }
    (kept, taken)
}

/// A TOML basic string: JSON's escapes are TOML's.
fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn codex_table(entry: &Value) -> String {
    let args: Vec<String> = entry["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(toml_str).collect();
    let mut t = format!("[mcp_servers.{NAME}]\ncommand = {}\nargs = [{}]\n", toml_str(entry["command"].as_str().unwrap_or("unb")), args.join(", "));
    if let Some(env) = entry["env"].as_object().filter(|e| !e.is_empty()) {
        t.push_str(&format!("\n[mcp_servers.{NAME}.env]\n"));
        for (k, v) in env {
            t.push_str(&format!("{k} = {}\n", toml_str(v.as_str().unwrap_or_default())));
        }
    }
    t
}

/// `text` with the client's `unbrowse` entry set to `to` (or taken out, for `None`). For Codex, `previous` is the text
/// to put back in its place, as `undo` restores it.
fn rewrite(c: Client, file: &Path, text: Option<&str>, to: Option<&Value>, previous: Option<&str>) -> Result<String, String> {
    match c {
        Client::Codex => {
            let (kept, _) = codex_without(text.unwrap_or(""));
            let mut out = kept.trim_end().to_string();
            let add = match (to, previous) {
                (Some(e), _) => Some(codex_table(e)),
                (None, Some(p)) if !p.trim().is_empty() => Some(p.to_string()),
                _ => None,
            };
            if let Some(add) = add {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(add.trim_end());
            }
            out.push('\n');
            // What is written must read back as TOML with the entry meant: anything else is refused, the file unchanged.
            out.parse::<toml_edit::DocumentMut>().map_err(|_| format!("the new {} wouldn't be valid TOML: left as it is", file.display()))?;
            Ok(out)
        }
        _ => {
            let mut doc = parse_json(file, text)?;
            let servers = doc.entry("mcpServers").or_insert_with(|| json!({}));
            let Some(servers) = servers.as_object_mut() else {
                return Err(format!("{}'s mcpServers isn't an object, so it was left as it is", file.display()));
            };
            match to {
                Some(e) => {
                    servers.insert(NAME.into(), e.clone());
                }
                None => {
                    servers.remove(NAME);
                }
            }
            serde_json::to_string_pretty(&Value::Object(doc)).map(|s| s + "\n").map_err(|e| e.to_string())
        }
    }
}

/// Writes `text` to `file` whole or not at all (a file beside it, renamed over it), keeping the file's mode; a new file
/// is the owner's alone.
fn write_whole(file: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let part = file.with_extension(format!("{}.unbrowse-part", file.extension().and_then(|e| e.to_str()).unwrap_or("")));
    let mode = std::fs::metadata(file).ok().map(|m| m.permissions());
    {
        let mut f = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("{}: {e}", part.display()))?;
        f.sync_all().ok();
    }
    match mode {
        Some(p) => std::fs::set_permissions(&part, p).map_err(|e| e.to_string())?,
        None => private(&part),
    }
    std::fs::rename(&part, file).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("{}: {e}", file.display())
    })
}

fn private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

// ---- a run ----

/// What one client's write changed, kept so `undo` can put it back.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Change {
    pub client: String,
    pub file: PathBuf,
    /// The `unbrowse` entry before (JSON clients), or null when there was none.
    pub previous: Value,
    /// Codex: the `[mcp_servers.unbrowse]` text taken out.
    #[serde(default)]
    pub previous_text: String,
    /// The file didn't exist before.
    pub created: bool,
    /// The file as it was, kept beside it.
    pub backup: Option<PathBuf>,
    /// The file exactly as connect wrote it: undo puts the backup back whole only while the file is still this.
    pub written: String,
}

/// How one client came out, as the window shows it.
#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct Outcome {
    pub id: &'static str,
    pub name: &'static str,
    pub ok: bool,
    pub restart_needed: bool,
    pub error: Option<String>,
}

/// The time a run is named by: `20261121T051822Z`.
pub fn stamp(unix: u64) -> String {
    let days = unix / 86_400;
    let secs = unix % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Claude Code's own CLI, which a GUI app's short PATH (`/usr/bin:/bin:/usr/sbin:/sbin`) doesn't reach: UNBROWSE_CLAUDE,
/// then PATH, then where its installers put it. `UNBROWSE_CLAUDE=none` edits its file instead.
pub fn find_claude(m: &Machine) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("UNBROWSE_CLAUDE").filter(|p| !p.is_empty()) {
        return (p != "none").then(|| PathBuf::from(p));
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend([m.home.join(".local/bin"), m.home.join(".claude/local"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    dirs.into_iter().map(|d| d.join("claude")).find(|p| p.is_file())
}

/// `claude mcp add --scope user unbrowse --env K=V -- <command> <args>`: the program and its words, never a token.
fn claude_add_args(entry: &Value) -> Vec<String> {
    let mut args: Vec<String> = ["mcp", "add", "--scope", "user", NAME].map(String::from).to_vec();
    for (k, v) in entry["env"].as_object().into_iter().flatten() {
        args.push("--env".into());
        args.push(format!("{k}={}", v.as_str().unwrap_or_default()));
    }
    args.push("--".into());
    args.push(entry["command"].as_str().unwrap_or("unb").to_string());
    args.extend(entry["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)));
    args
}

fn run_claude(claude: &Path, home: &Path, args: &[String]) -> Result<(), String> {
    let out = std::process::Command::new(claude)
        .args(args)
        .current_dir(home)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("couldn't run {}: {e}", claude.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    Err(if said.is_empty() { format!("claude exited {}", out.status) } else { format!("claude: {said}") })
}

/// Sets `client`'s entry to `entry`, keeping the file as it was beside it. `None`: it already was, nothing written.
/// Claude Code is changed through its CLI (`claude`) when there is one, since a running Claude Code rewrites its file;
/// without one its file is edited.
pub fn write(client: Client, m: &Machine, entry: &Value, at: &str, claude: Option<&Path>) -> Result<Option<Change>, String> {
    let file = client.config(m);
    let want = entry_for(client, entry);
    let text = read_text(&file)?;
    let have = current(client, &file)?;
    if let Some(have) = &have {
        if same(have, &want) {
            return Ok(None);
        }
        if legacy::classify(have, &m.node) == Kind::Unknown {
            return Err(format!("{} already has an \"unbrowse\" server that Unbrowse didn't add, so it was left as it is: remove it in {} to connect this node", client.name(), file.display()));
        }
    }
    let new = rewrite(client, &file, text.as_deref(), Some(&want), None)?;
    let backup = match &text {
        Some(t) => {
            let b = PathBuf::from(format!("{}.before-unbrowse-{at}", file.display()));
            std::fs::write(&b, t).map_err(|e| format!("couldn't keep {}: {e}", b.display()))?;
            private(&b);
            Some(b)
        }
        None => None,
    };
    match (client, claude) {
        (Client::ClaudeCode, Some(cli)) => {
            if have.is_some() {
                run_claude(cli, &m.home, &["mcp", "remove", "--scope", "user", NAME].map(String::from))?;
            }
            run_claude(cli, &m.home, &claude_add_args(entry))?;
        }
        _ => write_whole(&file, &new)?,
    }
    let new = read_text(&file)?.unwrap_or(new);
    let previous_text = if client == Client::Codex { codex_without(text.as_deref().unwrap_or("")).1 } else { String::new() };
    let previous = if client == Client::Codex { Value::Null } else { have.unwrap_or(Value::Null) };
    Ok(Some(Change { client: client.id().into(), file, previous, previous_text, created: text.is_none(), backup, written: new }))
}

/// One run's record: what it changed, in `dir/<at>.json`, owner-only.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub at: String,
    pub changes: Vec<Change>,
}

/// Connects `chosen` to the node by `entry`. The entry is started and asked for its tools first (`verify`): if it doesn't
/// answer, nothing is written anywhere. What changed is kept under `records` for `undo`.
pub fn connect(m: &Machine, chosen: &[Client], entry: &Value, records: &Path, at: &str, claude: Option<&Path>, verify: &mut dyn FnMut(&Value) -> Result<usize, String>) -> Vec<Outcome> {
    let outcome = |c: Client, error: Option<String>| Outcome { id: c.id(), name: c.name(), ok: error.is_none(), restart_needed: error.is_none() && c.restart_needed(), error };
    if let Err(why) = verify(entry) {
        let why = format!("the node's MCP server didn't answer, so nothing was changed: {why}");
        return chosen.iter().map(|c| outcome(*c, Some(why.clone()))).collect();
    }
    let mut changes = Vec::new();
    let mut out = Vec::new();
    for c in chosen {
        match write(*c, m, entry, at, claude) {
            Ok(change) => {
                changes.extend(change);
                out.push(outcome(*c, None));
            }
            Err(e) => out.push(outcome(*c, Some(e))),
        }
    }
    if !changes.is_empty() {
        let record = Record { at: at.into(), changes };
        let kept = std::fs::create_dir_all(records)
            .map_err(|e| e.to_string())
            .and_then(|_| serde_json::to_vec_pretty(&record).map_err(|e| e.to_string()))
            .and_then(|b| std::fs::write(records.join(format!("{at}.json")), b).map_err(|e| e.to_string()));
        match kept {
            Ok(()) => private(&records.join(format!("{at}.json"))),
            Err(e) => eprintln!("connect: couldn't keep what it changed, so undo won't find this run: {e}"),
        }
    }
    out
}

/// The client by its kept id.
fn client_of(c: &Change) -> Option<Client> {
    Client::from_id(&c.client)
}

/// Puts back what the last connect run changed and returns the files it restored. A file connect created is removed
/// while it holds only what connect wrote. A file the client changed since is edited, not replaced: only the
/// `unbrowse` entry goes back to what it was, so nothing the client wrote in between is lost.
pub fn undo(records: &Path) -> Result<Vec<(Client, PathBuf)>, String> {
    let mut runs: Vec<PathBuf> = std::fs::read_dir(records)
        .map_err(|_| "connect hasn't changed anything to undo".to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    runs.sort();
    let last = runs.pop().ok_or("connect hasn't changed anything to undo")?;
    let record: Record = serde_json::from_slice(&std::fs::read(&last).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", last.display()))?;
    let mut restored = Vec::new();
    let mut failed = Vec::new();
    for ch in &record.changes {
        let Some(c) = client_of(ch) else { continue };
        let now = read_text(&ch.file)?;
        let done = if now.as_deref() == Some(ch.written.as_str()) {
            match (&ch.backup, ch.created) {
                (_, true) => std::fs::remove_file(&ch.file).map_err(|e| e.to_string()),
                (Some(b), false) => std::fs::read_to_string(b).map_err(|e| e.to_string()).and_then(|t| write_whole(&ch.file, &t)),
                (None, false) => Err("its copy from before is gone".into()),
            }
        } else {
            let previous = (!ch.previous.is_null()).then_some(&ch.previous);
            rewrite(c, &ch.file, now.as_deref(), previous, Some(&ch.previous_text)).and_then(|t| write_whole(&ch.file, &t))
        };
        match done {
            Ok(()) => restored.push((c, ch.file.clone())),
            Err(e) => failed.push(format!("{}: {e}", ch.file.display())),
        }
    }
    if !failed.is_empty() {
        return Err(format!("couldn't put back {}", failed.join("; ")));
    }
    std::fs::rename(&last, last.with_extension("undone")).map_err(|e| e.to_string())?;
    Ok(restored)
}

/// How long an entry has to answer `tools/list`: a node started on demand takes a few seconds.
const VERIFY_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// Starts the entry's program as its client would and asks it `initialize` then `tools/list`: how many tools it lists.
pub fn verify(entry: &Value) -> Result<usize, String> {
    use std::io::{BufRead, BufReader};
    let program = entry["command"].as_str().ok_or("the entry runs no program")?;
    let mut cmd = std::process::Command::new(program);
    cmd.args(entry["args"].as_array().into_iter().flatten().filter_map(Value::as_str));
    for (k, v) in entry["env"].as_object().into_iter().flatten() {
        cmd.env(k, v.as_str().unwrap_or_default());
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start {program}: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let stdout = child.stdout.take().ok_or("no stdout")?;
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let stderr = child.stderr.take();
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "unbrowse-connect", "version": env!("CARGO_PKG_VERSION") } } });
    let wait_for = |id: u64, rx: &std::sync::mpsc::Receiver<Value>| -> Result<Value, String> {
        let deadline = std::time::Instant::now() + VERIFY_WAIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(v) if v["id"] == json!(id) => {
                    return match v.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("an error").to_string()),
                        None => Ok(v["result"].clone()),
                    };
                }
                Ok(_) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Err(format!("no answer in {}s", VERIFY_WAIT.as_secs())),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("it stopped before answering".into()),
            }
        }
    };
    let result = (|| {
        writeln!(stdin, "{init}").map_err(|e| e.to_string())?;
        wait_for(1, &rx)?;
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).map_err(|e| e.to_string())?;
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).map_err(|e| e.to_string())?;
        let tools = wait_for(2, &rx)?;
        match tools["tools"].as_array() {
            // The one tool an unconnected `unb mcp` lists says how to connect: not the node's server.
            Some(t) if t.len() == 1 && t[0]["name"] == "unbrowse_connect" => Err(t[0]["description"].as_str().unwrap_or("not connected").to_string()),
            Some(t) if !t.is_empty() => Ok(t.len()),
            _ => Err("it listed no tools".to_string()),
        }
    })();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    result.map_err(|why| {
        let mut said = String::new();
        if let Some(mut e) = stderr {
            let _ = std::io::Read::read_to_string(&mut e, &mut said);
        }
        match said.lines().rev().find(|l| !l.trim().is_empty()) {
            Some(last) => format!("{why}: {}", last.trim()),
            None => why,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: &str = "http://127.0.0.1:7788";
    const SECRET: &str = "unb_0123456789abcdef0123456789abcdef0123456789abcdef";

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn home(name: &str) -> (Home, Machine) {
        let dir = std::env::temp_dir().join(format!("unb-connect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let m = Machine { home: dir.clone(), claude_config_dir: None, codex_home: None, unbrowse_config_dir: None, xdg_config_home: None, node: NODE.into() };
        (Home(dir), m)
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn ours() -> Value {
        entry(Path::new("/Applications/Unbrowse.app/Contents/MacOS/unb"), NODE)
    }

    fn ok(_: &Value) -> Result<usize, String> {
        Ok(12)
    }

    fn every_client_installed(m: &Machine) {
        put(&m.home.join(".claude.json"), r#"{"numStartups": 3, "mcpServers": {"github": {"command": "gh-mcp"}}}"#);
        std::fs::create_dir_all(claude_desktop_dir(m)).unwrap();
        put(&m.home.join(".cursor/mcp.json"), r#"{"mcpServers": {"linear": {"url": "https://mcp.linear.app/sse"}}}"#);
        put(&m.home.join(".codex/config.toml"), "model = \"o4\"\n\n[mcp_servers.github]\ncommand = \"gh-mcp\"\n\n[profiles.fast]\nmodel = \"mini\"\n");
    }

    /// Each client's entry is written where it reads it, every other server and setting stays, and the list then says
    /// each is connected.
    #[test]
    fn connect_writes_each_client_and_keeps_everything_else() {
        let (_h, m) = home("all");
        every_client_installed(&m);
        let rec = m.home.join("records");
        let got = connect(&m, &ALL, &ours(), &rec, "20261121T000000Z", None, &mut ok);
        assert!(got.iter().all(|o| o.ok), "{got:?}");
        assert_eq!(got.iter().filter(|o| o.restart_needed).map(|o| o.id).collect::<Vec<_>>(), ["claude_desktop", "cursor"]);
        let cc: Value = serde_json::from_str(&std::fs::read_to_string(m.home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(cc["numStartups"], 3);
        assert_eq!(cc["mcpServers"]["github"]["command"], "gh-mcp");
        assert_eq!(cc["mcpServers"]["unbrowse"]["type"], "stdio");
        assert_eq!(cc["mcpServers"]["unbrowse"]["args"], json!(["mcp", "--agent", "first"]));
        let desk: Value = serde_json::from_str(&std::fs::read_to_string(Client::ClaudeDesktop.config(&m)).unwrap()).unwrap();
        assert_eq!(desk["mcpServers"]["unbrowse"]["env"]["UNBROWSE_NODE"], NODE);
        let cursor: Value = serde_json::from_str(&std::fs::read_to_string(m.home.join(".cursor/mcp.json")).unwrap()).unwrap();
        assert_eq!(cursor["mcpServers"]["linear"]["url"], "https://mcp.linear.app/sse");
        let codex = std::fs::read_to_string(m.home.join(".codex/config.toml")).unwrap();
        let doc: toml_edit::DocumentMut = codex.parse().unwrap();
        assert_eq!(doc["model"].as_str(), Some("o4"));
        assert_eq!(doc["profiles"]["fast"]["model"].as_str(), Some("mini"));
        assert_eq!(doc["mcp_servers"]["github"]["command"].as_str(), Some("gh-mcp"));
        assert_eq!(doc["mcp_servers"]["unbrowse"]["command"].as_str(), Some("/Applications/Unbrowse.app/Contents/MacOS/unb"));
        assert_eq!(doc["mcp_servers"]["unbrowse"]["env"]["UNBROWSE_NODE"].as_str(), Some(NODE));
        let list = clients(&m, &ours());
        assert!(list.iter().all(|s| s.found && s.connected && s.note.is_none()), "{list:?}");
        // A second run changes nothing and keeps no record.
        let again = connect(&m, &ALL, &ours(), &rec, "20261121T000001Z", None, &mut ok);
        assert!(again.iter().all(|o| o.ok));
        assert!(!rec.join("20261121T000001Z.json").exists());
    }

    /// No token reaches any file connect writes or keeps.
    #[test]
    fn no_token_in_any_file() {
        let (_h, m) = home("token");
        every_client_installed(&m);
        connect(&m, &ALL, &ours(), &m.home.join("records"), "20261121T000000Z", None, &mut ok);
        fn walk(p: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(p).unwrap().flatten() {
                if e.path().is_dir() { walk(&e.path(), out) } else { out.push(e.path()) }
            }
        }
        let mut files = vec![];
        walk(&m.home, &mut files);
        assert!(files.len() >= 6);
        for f in files {
            let t = std::fs::read_to_string(&f).unwrap_or_default();
            assert!(!t.contains("unb_") && !t.contains(SECRET), "{}", f.display());
        }
    }

    /// A server named unbrowse that no Unbrowse wrote is left alone and reported; an older Unbrowse's is replaced.
    #[test]
    fn an_entry_not_ours_stays_and_an_old_one_is_replaced() {
        let (_h, m) = home("theirs");
        put(&m.home.join(".cursor/mcp.json"), r#"{"mcpServers": {"unbrowse": {"command": "my-fork", "args": ["serve"]}}}"#);
        put(&m.home.join(".claude.json"), r#"{"mcpServers": {"unbrowse": {"command": "npx", "args": ["-y", "unbrowse", "mcp"]}}}"#);
        let before = std::fs::read_to_string(m.home.join(".cursor/mcp.json")).unwrap();
        let list = clients(&m, &ours());
        assert!(list.iter().find(|s| s.id == "cursor").unwrap().note.as_deref().unwrap().contains("didn't add"));
        assert!(list.iter().find(|s| s.id == "claude_code").unwrap().note.as_deref().unwrap().contains("older"));
        let got = connect(&m, &[Client::Cursor, Client::ClaudeCode], &ours(), &m.home.join("records"), "20261121T000000Z", None, &mut ok);
        assert!(!got[0].ok && got[0].error.as_deref().unwrap().contains("left as it is"));
        assert!(got[1].ok);
        assert_eq!(std::fs::read_to_string(m.home.join(".cursor/mcp.json")).unwrap(), before, "byte for byte");
        let cc: Value = serde_json::from_str(&std::fs::read_to_string(m.home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(cc["mcpServers"]["unbrowse"]["args"], json!(["mcp", "--agent", "first"]));
    }

    /// A server that doesn't answer gets nothing written anywhere.
    #[test]
    fn a_failed_verify_writes_nothing() {
        let (_h, m) = home("verify");
        every_client_installed(&m);
        let before: Vec<Option<String>> = ALL.iter().map(|c| std::fs::read_to_string(c.config(&m)).ok()).collect();
        let got = connect(&m, &ALL, &ours(), &m.home.join("records"), "20261121T000000Z", None, &mut |_| Err("no answer in 90s".into()));
        assert!(got.iter().all(|o| !o.ok && o.error.as_deref().unwrap().contains("nothing was changed")));
        let after: Vec<Option<String>> = ALL.iter().map(|c| std::fs::read_to_string(c.config(&m)).ok()).collect();
        assert_eq!(before, after);
        assert!(!m.home.join("records").exists());
    }

    /// Undo puts every file back byte for byte, removes a file connect created, and keeps a client's own later edit.
    #[test]
    fn undo_puts_every_file_back() {
        let (_h, m) = home("undo");
        every_client_installed(&m);
        let before: Vec<Option<String>> = ALL.iter().map(|c| std::fs::read_to_string(c.config(&m)).ok()).collect();
        assert!(before[1].is_none(), "Claude Desktop has no config file yet");
        let rec = m.home.join("records");
        connect(&m, &ALL, &ours(), &rec, "20261121T000000Z", None, &mut ok);
        // Claude Code writes its own file in between: that write survives the undo.
        let cc = m.home.join(".claude.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&cc).unwrap()).unwrap();
        v["numStartups"] = json!(4);
        std::fs::write(&cc, serde_json::to_string(&v).unwrap()).unwrap();
        let restored = undo(&rec).unwrap();
        assert_eq!(restored.len(), 4);
        let after: Vec<Option<String>> = ALL.iter().map(|c| std::fs::read_to_string(c.config(&m)).ok()).collect();
        assert_eq!(after[1..], before[1..], "Claude Desktop, Cursor and Codex as they were");
        let cc: Value = serde_json::from_str(&std::fs::read_to_string(m.home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(cc["numStartups"], 4);
        assert!(cc["mcpServers"].get("unbrowse").is_none() && cc["mcpServers"]["github"].is_object());
        assert!(undo(&rec).is_err(), "nothing left to undo");
    }

    /// A Codex config replaced over an older Unbrowse's table gets that table back on undo, sub-table and all.
    #[test]
    fn codex_old_table_is_replaced_and_comes_back() {
        let (_h, m) = home("codex");
        let old = "model = \"o4\"\n\n[mcp_servers.unbrowse]\ncommand = \"npx\"\nargs = [\"-y\", \"unbrowse\", \"mcp\"]\n\n[mcp_servers.unbrowse.env]\nUNBROWSE_CONFIG_DIR = \"/x\"\n\n[tui]\ntheme = \"dark\"\n";
        put(&m.home.join(".codex/config.toml"), old);
        let rec = m.home.join("records");
        assert!(connect(&m, &[Client::Codex], &ours(), &rec, "20261121T000000Z", None, &mut ok)[0].ok);
        let now = std::fs::read_to_string(m.home.join(".codex/config.toml")).unwrap();
        assert!(!now.contains("npx") && !now.contains("UNBROWSE_CONFIG_DIR") && now.contains("theme = \"dark\""), "{now}");
        // Codex rewrote nothing: the file comes back whole.
        undo(&rec).unwrap();
        assert_eq!(std::fs::read_to_string(m.home.join(".codex/config.toml")).unwrap(), old);
    }

    /// Files that can't be read as their format, or an inline Codex table, are left alone with a reason.
    #[test]
    fn a_malformed_or_inline_config_is_left_alone() {
        let (_h, m) = home("bad");
        put(&m.home.join(".cursor/mcp.json"), "{ not json");
        put(&m.home.join(".codex/config.toml"), "mcp_servers = { github = { command = \"gh\" } }\n");
        let got = connect(&m, &[Client::Cursor, Client::Codex], &ours(), &m.home.join("records"), "20261121T000000Z", None, &mut ok);
        assert!(got.iter().all(|o| !o.ok), "{got:?}");
        assert_eq!(std::fs::read_to_string(m.home.join(".cursor/mcp.json")).unwrap(), "{ not json");
        assert!(got[1].error.as_deref().unwrap().contains("one line"));
    }

    /// The backup keeps the file as it was and is the owner's alone; the rewritten file keeps its own mode.
    #[cfg(unix)]
    #[test]
    fn backups_are_private_and_modes_kept() {
        use std::os::unix::fs::PermissionsExt;
        let (_h, m) = home("mode");
        let f = m.home.join(".cursor/mcp.json");
        put(&f, "{}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let change = write(Client::Cursor, &m, &ours(), "20261121T000000Z", None).unwrap().unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o644);
        let b = change.backup.unwrap();
        assert_eq!(std::fs::metadata(&b).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(b).unwrap(), "{}");
    }

    #[test]
    fn clients_are_found_by_their_folders() {
        let (_h, m) = home("found");
        assert!(clients(&m, &ours()).iter().all(|s| !s.found && !s.connected));
        std::fs::create_dir_all(m.home.join(".cursor")).unwrap();
        std::fs::create_dir_all(m.home.join(".codex")).unwrap();
        let found: Vec<&str> = clients(&m, &ours()).into_iter().filter(|s| s.found).map(|s| s.id).collect();
        assert_eq!(found, ["cursor", "codex"]);
        assert_eq!(Client::from_id("claude-desktop"), Some(Client::ClaudeDesktop));
        assert_eq!(stamp(1_763_702_302), "20251121T051822Z");
    }

    /// With a `claude` CLI, Claude Code's entry goes in through it, never a token on its command line; an older entry
    /// is removed through it first.
    #[cfg(unix)]
    #[test]
    fn claude_code_is_changed_through_its_cli() {
        use std::os::unix::fs::PermissionsExt;
        let (_h, m) = home("cli");
        put(&m.home.join(".claude.json"), r#"{"mcpServers": {"unbrowse": {"command": "npx", "args": ["-y", "unbrowse", "mcp"]}}}"#);
        let log = m.home.join("claude.log");
        let cli = m.home.join("bin/claude");
        put(&cli, &format!("#!/bin/sh\necho \"$@\" >> {}\n", log.display()));
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let got = connect(&m, &[Client::ClaudeCode], &ours(), &m.home.join("records"), "20261121T000000Z", Some(&cli), &mut ok);
        assert!(got[0].ok, "{got:?}");
        let said = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            said.lines().collect::<Vec<_>>(),
            ["mcp remove --scope user unbrowse", "mcp add --scope user unbrowse --env UNBROWSE_NODE=http://127.0.0.1:7788 -- /Applications/Unbrowse.app/Contents/MacOS/unb mcp --agent first"]
        );
        // A CLI that fails is the client's failure, with its last words.
        put(&cli, "#!/bin/sh\necho 'not signed in' >&2\nexit 1\n");
        let got = connect(&m, &[Client::ClaudeCode], &ours(), &m.home.join("records"), "20261121T000001Z", Some(&cli), &mut ok);
        assert_eq!(got[0].error.as_deref(), Some("claude: not signed in"));
    }

    /// The real check starts the program: one that isn't there fails with its reason.
    #[test]
    fn verify_reports_a_program_that_wont_start() {
        let e = verify(&entry(Path::new("/nonexistent/unb"), NODE)).unwrap_err();
        assert!(e.contains("couldn't start"), "{e}");
    }
}
