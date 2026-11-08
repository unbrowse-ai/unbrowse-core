//! `unbrowse-node <command>`: the shell's commands, each run with no window. Those that change what a running node
//! holds ask it, through its owner API, rather than write behind it.

use unbrowse_core::KeyStore;

use crate::{owner_dialog, store};

mod agent_user;
mod agents;
mod network;
mod node;
mod vault;
mod wallet;

/// A shell command: the words that name it, and what runs it on the words that follow them, answering its exit code.
pub(crate) struct Command {
    pub(crate) words: &'static [&'static str],
    pub(crate) run: fn(&[String]) -> i32,
}

/// The shell's commands, in the order they are matched. The help lists them from here, so it names every one.
pub(crate) const COMMANDS: &[Command] = &[
    Command { words: &["agent", "new"], run: agents::agent_new },
    Command { words: &["agent", "token"], run: agents::agent_token_cli },
    Command { words: &["agent", "cap"], run: agents::agent_cap_cli },
    Command { words: &["money"], run: |_| node::money_cli() },
    Command { words: &["earnings"], run: |_| node::earnings_cli() },
    Command { words: &["nodes"], run: node::nodes_cli },
    Command { words: &["browser"], run: node::browser_cli },
    Command { words: &["vault"], run: vault::vault_cli },
    Command { words: &["terms"], run: crate::terms::cli },
    Command { words: &["network"], run: network::network_cli },
    Command { words: &["auto-stake"], run: network::auto_stake_cli },
    Command { words: &["max-fetch"], run: network::max_fetch_cli },
    Command { words: &["chain"], run: network::chain_cli },
    Command { words: &["bounty"], run: crate::bounty::cli },
    Command { words: &["domain"], run: crate::witness::cli },
    Command { words: &["passkey"], run: vault::passkey_cli },
    Command { words: &["session"], run: vault::session_cli },
    Command { words: &["wallet"], run: wallet::wallet_cli },
    Command { words: &["share"], run: network::share_cli },
    Command { words: &["sign-in"], run: network::sign_in_cli },
    Command { words: &["telemetry"], run: crate::telemetry::cli },
    Command { words: &["update"], run: node::update_cli },
    Command { words: &["restart"], run: node::restart_cli },
    Command { words: &["reports"], run: crate::report::cli },
    Command { words: &["passphrase"], run: node::passphrase_cli },
    Command { words: &["confirm"], run: node::confirm_cli },
    Command { words: &["agent-user"], run: agent_user::agent_user_cli },
];

/// Runs the shell command `args` (the words after the program's name) names, answering its exit code. No words is no
/// command: `None`, and the node runs. Anything else is a command, a request for help, or a command the node doesn't
/// have; none of them starts a node (a second one, behind the one already serving, fights it for the port).
pub fn run(args: &[String]) -> Option<i32> {
    let word = args.first()?;
    if let Some(c) = COMMANDS.iter().find(|c| c.words.len() <= args.len() && c.words.iter().zip(args).all(|(w, a)| w == a)) {
        return Some((c.run)(&args[c.words.len()..]));
    }
    let names: Vec<String> = COMMANDS.iter().map(|c| c.words.join(" ")).chain(["--help".to_string()]).collect();
    let usage = format!(
        "usage: unbrowse-node            run the node (the app starts it)\n       unbrowse-node <command> …  one of: {}\n",
        names.join(", ")
    );
    if matches!(word.as_str(), "--help" | "-h" | "help") {
        print!("{usage}");
        return Some(0);
    }
    eprint!("unbrowse-node: no command {word:?}\n{usage}");
    Some(2)
}

/// The owner's yes for something a shell's command does with the node's key from its store, with no node and no token
/// (a backup written, the key replaced, a new agent key made): asked when the OS keystore keeps the key from other
/// programs, as the node asks for the same commands sent with its token. A key kept in a file (`key_in_file`) is open
/// to this user's programs already, and asking would guard nothing.
pub(crate) fn shell_owner_yes(keys: &dyn KeyStore, key_in_file: bool, question: &str) -> Result<(), String> {
    if key_in_file {
        return Ok(());
    }
    owner_dialog::ask_blocking(keys, question)
}

/// Puts `text` on the clipboard with the system's own tool: pbcopy on macOS, wl-copy or xclip on Linux, clip on
/// Windows. Which tool did it, or why none could.
pub(crate) fn copy_to_clipboard(text: &str) -> Result<&'static str, String> {
    let tools: &[(&'static str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };
    copy_with(tools, text)
}

fn copy_with(tools: &[(&'static str, &[&str])], text: &str) -> Result<&'static str, String> {
    use std::io::Write;
    for (tool, args) in tools {
        let Ok(mut child) = std::process::Command::new(tool).args(*args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else {
            continue;
        };
        let wrote = child.stdin.take().map(|mut i| i.write_all(text.as_bytes()));
        if matches!(wrote, Some(Ok(()))) && child.wait().is_ok_and(|s| s.success()) {
            return Ok(tool);
        }
    }
    Err(format!("no clipboard tool found (tried {})", tools.iter().map(|(t, _)| *t).collect::<Vec<_>>().join(", ")))
}

// ---- the chain ----

/// Whether something takes connections on this machine's `port`: the node, when it is the node's API port.
pub(crate) fn listening_here(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(1)).is_ok()
}

/// Where a stored password went, as the owner is told.
pub(crate) fn kept_where(sealed: bool) -> &'static str {
    if sealed { "sealed in the vault under this node's key" } else { "stored in the system's keystore" }
}

/// A file's text, or stdin's for `-`. Held in memory that is wiped when it is dropped: an export is every password.
pub(crate) fn read_input(path: &str) -> Result<zeroize::Zeroizing<String>, String> {
    let mut t = zeroize::Zeroizing::new(String::new());
    if path == "-" {
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut t).map_err(|e| format!("couldn't read stdin: {e}"))?;
    } else {
        let mut f = std::fs::File::open(path).map_err(|e| format!("couldn't read {path}: {e}"))?;
        std::io::Read::read_to_string(&mut f, &mut t).map_err(|e| format!("couldn't read {path}: {e}"))?;
    }
    Ok(t)
}

/// One owner command on the running node, as the window sends it.
pub(crate) fn owner_call(cmd: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    owner_call_within(cmd, body, std::time::Duration::from_secs(60))
}

/// The same, waiting up to `wait` for the answer.
pub(crate) fn owner_call_within(cmd: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, String> {
    owner_ask(cmd, body, wait).map_err(String::from)
}

/// Why an owner command came back with no answer to use. Only `NoNode` says the node isn't running: a command that
/// does the work itself when there is no node (`update`) must never do it beside one that refused, or that is still on
/// it past the wait. Told apart by what the connection did, never by the words of the error.
#[derive(Debug)]
pub(crate) enum Unanswered {
    /// No node to ask: none has started here (no owner token), or nothing takes a connection on its port.
    NoNode(String),
    /// The node took the command: it refused it, its answer didn't read, or it is still on it past the wait.
    Node(String),
}

impl From<Unanswered> for String {
    fn from(a: Unanswered) -> String {
        match a {
            Unanswered::NoNode(e) | Unanswered::Node(e) => e,
        }
    }
}

/// One owner command on the running node, waiting up to `wait`, with why it failed told apart (`Unanswered`).
pub(crate) fn owner_ask(cmd: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, Unanswered> {
    let token = std::fs::read_to_string(store::home().join("owner.token")).map_err(|_| Unanswered::NoNode("start the node first (`unbrowse-node` or the app)".into()))?;
    ask_at(&format!("http://127.0.0.1:{}/owner/{cmd}", store::api_port()), token.trim(), body, wait)
}

/// `body` posted to `url` with the owner's `token`. A connection refused is no node; one that times out reached a node
/// that is still busy (a timed-out connect included: something listens there), and any other failure happened after
/// the node took the command.
fn ask_at(url: &str, token: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, Unanswered> {
    let r = reqwest::blocking::Client::new().post(url).bearer_auth(token).json(&body).timeout(wait).send().map_err(|e| {
        if e.is_timeout() {
            Unanswered::Node(format!("the node hasn't answered in {}s: it is running, and may still be doing it", wait.as_secs()))
        } else if e.is_connect() {
            Unanswered::NoNode("the node isn't answering: start it first (`unbrowse-node` or the app)".into())
        } else {
            Unanswered::Node(format!("the node took the command but its answer never came: {e}"))
        }
    })?;
    let ok = r.status().is_success();
    let v: serde_json::Value = r.json().map_err(|e| Unanswered::Node(e.to_string()))?;
    if ok {
        Ok(v)
    } else {
        Err(Unanswered::Node(v["error"].as_str().unwrap_or("the node refused it").to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node on this machine's port that answers `status` with `body` once it has read the command.
    fn node_answering(status: &'static str, body: &'static str) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/owner/restart", l.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = l.accept().unwrap();
            // The whole command, read until the client has nothing more to send.
            s.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
            let mut buf = [0u8; 4096];
            while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
            let _ = write!(s, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        });
        url
    }

    /// `update` checks for itself only when no node is running, and `restart` says the node isn't running only then. A
    /// node still on the command past the wait, or one refusing it in words that read like "start the node first", is
    /// running: the old test of the error's first words took both for no node, so `update` fetched a release beside a
    /// node fetching it, and `restart` told the owner to start a node that was up.
    #[test]
    fn only_a_refused_connection_reads_as_no_node() {
        let wait = std::time::Duration::from_millis(500);
        // Something listens and never answers: a node busy past the wait.
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/owner/update_now", busy.local_addr().unwrap());
        let held = std::thread::spawn(move || {
            let s = busy.accept().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(2));
            drop(s);
        });
        assert!(matches!(ask_at(&url, "t", serde_json::json!({}), wait), Err(Unanswered::Node(_))), "a node busy past the wait is running");
        held.join().unwrap();

        // The node refused it, whatever its words.
        let url = node_answering("409 Conflict", r#"{"error":"the node isn't answering: start it first"}"#);
        match ask_at(&url, "t", serde_json::json!({}), std::time::Duration::from_secs(5)) {
            Err(Unanswered::Node(e)) => assert_eq!(e, "the node isn't answering: start it first", "the node's own words come back"),
            other => panic!("a refusal is the node's answer: {other:?}"),
        }
        let url = node_answering("200 OK", r#"{"into":"v1"}"#);
        assert_eq!(ask_at(&url, "t", serde_json::json!({}), std::time::Duration::from_secs(5)).unwrap()["into"], "v1");

        // Nothing on the port: no node.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/owner/restart", gone.local_addr().unwrap());
        drop(gone);
        assert!(matches!(ask_at(&url, "t", serde_json::json!({}), wait), Err(Unanswered::NoNode(_))), "nothing listening is no node");
    }
}
