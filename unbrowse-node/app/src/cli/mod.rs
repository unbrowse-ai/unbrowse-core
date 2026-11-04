//! `unbrowse-node <command> …`: the commands a shell runs, one table of the words each answers to and the handler
//! that runs it. Most act on the running node through its owner API (`owner_call`); a few read this machine's files.

mod agents;
mod money;
mod settings;
mod share;
mod vault;
pub(crate) mod wallet;

use crate::owner::bounty;
use crate::{report, store, telemetry, witness};

/// A command: the words that name it, and its handler, given the words after them, answering the exit code.
struct Command {
    words: &'static [&'static str],
    run: fn(&[String]) -> i32,
}

impl Command {
    /// Whether the words a shell gave start with this command's.
    fn named_by(&self, given: &[String]) -> bool {
        given.len() >= self.words.len() && given.iter().zip(self.words).all(|(g, w)| g == w)
    }
}

/// Every command, in the order the usage lists them.
const COMMANDS: &[Command] = &[
    Command { words: &["agent", "new"], run: agents::agent_new },
    Command { words: &["agent", "token"], run: agents::agent_token_cli },
    Command { words: &["agent", "cap"], run: agents::agent_cap_cli },
    Command { words: &["money"], run: |_| money::money_cli() },
    Command { words: &["earnings"], run: |_| money::earnings_cli() },
    Command { words: &["nodes"], run: money::nodes_cli },
    Command { words: &["browser"], run: settings::browser_cli },
    Command { words: &["vault"], run: vault::vault_cli },
    Command { words: &["terms"], run: settings::terms_cli },
    Command { words: &["network"], run: settings::network_cli },
    Command { words: &["auto-stake"], run: settings::auto_stake_cli },
    Command { words: &["max-fetch"], run: settings::max_fetch_cli },
    Command { words: &["chain"], run: money::chain_cli },
    Command { words: &["bounty"], run: bounty::cli },
    Command { words: &["domain"], run: witness::cli },
    Command { words: &["passkey"], run: vault::passkey_cli },
    Command { words: &["session"], run: vault::session_cli },
    Command { words: &["wallet"], run: wallet::wallet_cli },
    Command { words: &["share"], run: share::share_cli },
    Command { words: &["sign-in"], run: share::sign_in_cli },
    Command { words: &["telemetry"], run: telemetry::cli },
    Command { words: &["update"], run: settings::update_cli },
    Command { words: &["restart"], run: settings::restart_cli },
    Command { words: &["reports"], run: report::cli },
];

/// Runs the command `args` (the program's name, then its words) names, answering its exit code. `None` when there are
/// no words: the node itself runs then. A request for help prints the usage; any other word is refused with it, and
/// neither starts a node (a second one, behind the one already serving, fights it for the port).
pub(crate) fn run(args: &[String]) -> Option<i32> {
    let words = args.get(1..).unwrap_or_default();
    if let Some(c) = COMMANDS.iter().find(|c| c.named_by(words)) {
        return Some((c.run)(&words[c.words.len()..]));
    }
    let word = words.first()?;
    let out = usage();
    if matches!(word.as_str(), "--help" | "-h" | "help") {
        print!("{out}");
        return Some(0);
    }
    eprint!("unbrowse-node: no command {word:?}\n{out}");
    Some(2)
}

/// The usage: running the node, and every command's words.
fn usage() -> String {
    let words: Vec<String> = COMMANDS.iter().map(|c| c.words.join(" ")).chain(["--help".to_string()]).collect();
    format!("usage: unbrowse-node            run the node (the app starts it)\n       unbrowse-node <command> …  one of: {}\n", words.join(", "))
}


/// One owner command on the running node, as the window sends it.
pub(crate) fn owner_call(cmd: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    owner_call_within(cmd, body, std::time::Duration::from_secs(60))
}

/// The same, waiting up to `wait` for the answer.
pub(crate) fn owner_call_within(cmd: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, String> {
    let token = std::fs::read_to_string(store::home().join("owner.token")).map_err(|_| "start the node first (`unbrowse-node` or the app)".to_string())?;
    let url = format!("http://127.0.0.1:{}/owner/{cmd}", store::api_port());
    let r = reqwest::blocking::Client::new()
        .post(url)
        .bearer_auth(token.trim())
        .json(&body)
        .timeout(wait)
        .send()
        .map_err(|_| "the node isn't answering: start it first (`unbrowse-node` or the app)".to_string())?;
    let ok = r.status().is_success();
    let v: serde_json::Value = r.json().map_err(|e| e.to_string())?;
    if ok {
        Ok(v)
    } else {
        Err(v["error"].as_str().unwrap_or("the node refused it").to_string())
    }
}
