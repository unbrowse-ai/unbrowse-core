//! `unb`: the node from a shell, for agents and scripts. It talks to the node app's local API with an agent's token
//! (`UNBROWSE_NODE`, `UNBROWSE_AGENT_TOKEN`, both from the setup the app shows when it makes the key).
//!
//!   unb do <goal words...> [--url <page>] [name=value ...] [--fields <path,path> | --fields '*']
//!                                           what you want: the route that does it, or one learned from the page
//!   unb search [words]                      routes this node knows
//!   unb call <route id> [name=value ...]
//!
//! Nothing waits for the owner: the node pays a route's fee itself, up to the owner's per-fetch maximum.
//!   unb browse <command...> [--site <site>] [--goal <words>] [--session <name>]
//!                                           the node's browser by hand, for a page that needs it; a vault login
//!                                           goes in with `unb browse fill @e3 vault:<site>:<account>`, and
//!                                           its one-time code with `vault:code:<site>:<account>`. Each session
//!                                           (`--session`, else `UNB_SESSION`) has its own tab of a site's browser;
//!                                           commands naming none share the key's own
//!   unb logins                              the vault's logins, by reference (never a password)
//!   unb whoami
//!   unb report <kind> <summary...> --expected <what> --got <what> [--route <id>] [--goal <words>] [--url <page>]
//!              [--tool <tool>] [--error <text>]
//!                                           report a problem with Unbrowse: scrubbed by the node, filed as a
//!                                           public GitHub issue (kind: wrong_data, false_success, failed, slow,
//!                                           confusing, other)
//!   unb connect [agent index]               register this node with Claude Code as agent `index` (default 0)

use std::process::ExitCode;

use serde_json::{json, Value};
use unbrowse_core::{FileStore, KeyStore, KeychainStore, RootKey};

const KEYCHAIN_SERVICE: &str = if cfg!(debug_assertions) { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = std::env::var("UNBROWSE_NODE").unwrap_or_else(|_| "http://127.0.0.1:7788".into());
    if args.first().map(String::as_str) == Some("connect") {
        return connect(&base, args.get(1).and_then(|i| i.parse().ok()).unwrap_or(0));
    }
    let Ok(token) = std::env::var("UNBROWSE_AGENT_TOKEN") else {
        eprintln!("set UNBROWSE_AGENT_TOKEN: make an agent key in the Unbrowse app (Wallet, New agent key)");
        return ExitCode::from(2);
    };
    // What the command asks for, worked out before anything is sent: a command unb doesn't know says its usage and
    // reaches no one, so the token never leaves for it.
    let Some(req) = request(&args) else {
        eprintln!("usage: unb do <goal> [--url <page>] [name=value ...] [--fields <path,...>] | unb browse <command...> [--site <site>] [--goal <words>] | unb search [words] | unb call <id> [name=value ...] [--fields <path,...>] | unb logins | unb whoami | unb verify-candidates | unb verify <route> <entry> <amount> | unb report <kind> <summary> --expected <what> --got <what> [--route <id>] [--goal <words>] [--url <page>] [--tool <tool>] [--error <text>]");
        return ExitCode::from(2);
    };
    let http = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(330)).build().expect("client");
    if let Err(e) = proven(&http, &base, &token) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    let res = match req {
        Req::Get(path, None) => http.get(format!("{base}{path}")).bearer_auth(&token).send(),
        Req::Get(path, Some(q)) => http.get(format!("{base}{path}")).query(&[("q", q)]).bearer_auth(&token).send(),
        Req::Post(path, body) => http.post(format!("{base}{path}")).bearer_auth(&token).json(&body).send(),
    };
    match res.and_then(|r| r.json::<Value>()) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            if v.get("error").is_some() { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Err(e) => {
            eprintln!("couldn't reach the node at {base}: {e}. Is the Unbrowse app running?");
            ExitCode::FAILURE
        }
    }
}

/// One request to the node: a GET (with a search query, for `search`) or a POST with its body.
enum Req {
    Get(String, Option<String>),
    Post(String, Value),
}

/// The request a command makes, or none for a command unb doesn't know. Each of the node's primitives
/// (`agent-api.json`) has its command here: `every_primitive_has_its_command`.
fn request(args: &[String]) -> Option<Req> {
    Some(match args.first().map(String::as_str) {
        Some("whoami") => Req::Get("/v1/whoami".into(), None),
        Some("verify-candidates") => Req::Get("/v1/verify".into(), None),
        Some("verify") if args.len() >= 3 => {
            let amount: f64 = args.get(3).and_then(|a| a.parse().ok()).unwrap_or(0.0);
            Req::Post("/v1/verify".into(), json!({ "route": args[1], "entry": args[2], "amount": amount }))
        }
        Some("logins") => Req::Get("/v1/logins".into(), None),
        Some("browse") if args.len() >= 2 => {
            let (mut steps, mut site, mut goal, mut session) = (Vec::new(), String::new(), String::new(), env_session());
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--site" => site = rest.next().cloned().unwrap_or_default(),
                    "--goal" => goal = rest.next().cloned().unwrap_or_default(),
                    "--session" => session = rest.next().cloned().unwrap_or_default(),
                    _ => steps.push(a.clone()),
                }
            }
            Req::Post("/v1/browse".into(), json!({ "do": steps, "site": site, "goal": goal, "session": session }))
        }
        Some("search") => Req::Get("/v1/routes".into(), Some(args[1..].join(" "))),
        Some("do") if args.len() >= 2 => {
            let (goal, url, inputs, fields) = parts(&args[1..]);
            Req::Post("/v1/do".into(), json!({ "goal": goal.join(" "), "url": url.unwrap_or_default(), "inputs": inputs, "session": env_session(), "fields": fields }))
        }
        Some("report") if args.len() >= 2 => {
            let mut body = serde_json::Map::new();
            let mut summary = Vec::new();
            let mut rest = args[2..].iter();
            while let Some(a) = rest.next() {
                let field = match a.as_str() {
                    "--expected" => "expected",
                    "--got" => "got",
                    "--route" => "route_id",
                    "--goal" => "goal",
                    "--url" => "url",
                    "--tool" => "tool",
                    "--error" => "error",
                    _ => {
                        summary.push(a.clone());
                        continue;
                    }
                };
                body.insert(field.into(), json!(rest.next().cloned().unwrap_or_default()));
            }
            body.insert("kind".into(), json!(args[1]));
            body.insert("summary".into(), json!(summary.join(" ")));
            Req::Post("/v1/report".into(), Value::Object(body))
        }
        Some("call") if args.len() >= 2 => {
            let (_, _, inputs, fields) = parts(&args[2..]);
            Req::Post(format!("/v1/routes/{}/call", args[1]), json!({ "inputs": inputs, "fields": fields }))
        }
        _ => return None,
    })
}

/// Asks what listens at `base` to answer a fresh challenge with `token` (`unbrowse_core::node_proof`) before the token
/// is sent there: only the node the token is for can, so a process that took the node's port while it was away never
/// sees the token.
fn proven(http: &reqwest::blocking::Client, base: &str, token: &str) -> Result<(), String> {
    let port = url::Url::parse(base).ok().and_then(|u| u.port_or_known_default()).ok_or_else(|| format!("UNBROWSE_NODE ({base}) isn't an address"))?;
    let mut challenge = [0u8; 32];
    getrandom::fill(&mut challenge).map_err(|e| e.to_string())?;
    let answer: Value = http
        .get(format!("{base}/v1/node/proof"))
        .query(&[("challenge", hex::encode(challenge))])
        .send()
        .and_then(|r| r.json())
        .map_err(|e| format!("couldn't reach the node at {base}: {e}. Is the Unbrowse app running?"))?;
    if let Some(e) = answer.get("error").and_then(Value::as_str) {
        return Err(format!("the node at {base} couldn't prove who it is: {e}"));
    }
    let want = hex::encode(unbrowse_core::node_proof(token, port, &challenge));
    match answer.get("agents").and_then(Value::as_array) {
        Some(proofs) if proofs.iter().any(|p| p.as_str() == Some(want.as_str())) => Ok(()),
        _ => Err(format!("what answers at {base} isn't the node this agent's token is for (or the key is revoked); the token wasn't sent")),
    }
}

/// A command's words: the plain ones (a goal), `--url <page>`, `name=value` inputs and `--fields <path,path>` (the
/// answer's fields to get besides the defaults, or `*` for all of it). An older script's
/// `--pays-usd <dollars>` is read past, never taken for goal words: the node no longer asks what a call pays.
/// The browsing session `UNB_SESSION` names: each has its own tab of a site's browser on the node, so scripts browsing
/// the same site at once each keep their own page. None names the key's own.
fn env_session() -> String {
    std::env::var("UNB_SESSION").unwrap_or_default()
}

fn parts(args: &[String]) -> (Vec<String>, Option<String>, serde_json::Map<String, Value>, Vec<String>) {
    let (mut words, mut url, mut inputs, mut fields) = (Vec::new(), None, serde_json::Map::new(), Vec::new());
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        if a == "--pays-usd" {
            rest.next();
            eprintln!("--pays-usd is no longer used: the node pays a route's fee itself, up to its owner's per-fetch maximum");
        } else if a == "--url" {
            url = rest.next().cloned();
        } else if a == "--fields" {
            fields.extend(rest.next().map(|f| f.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect::<Vec<_>>()).unwrap_or_default());
        } else if let Some((k, v)) = a.split_once('=') {
            inputs.insert(k.to_string(), json!(v));
        } else {
            words.push(a.clone());
        }
    }
    (words, url, inputs, fields)
}

/// Derive agent `index`'s token from the root key in the Keychain and hand it straight to `claude mcp add`, so the
/// token never passes through a terminal, a clipboard or a chat. The agent must be live on the node: agent 0, the
/// default, the node makes itself on its first run (`agents::ensure_first`), so connecting needs no key made by hand.
fn connect(base: &str, index: u32) -> ExitCode {
    // The node's root key, where the node keeps it: the Keychain, or a dev build's 0600 file (see the node's root_store).
    let store = |k: KeychainStore| -> Box<dyn KeyStore> {
        if cfg!(debug_assertions) {
            let home = std::env::var("HOME").unwrap_or_default();
            Box::new(FileStore::new(std::path::Path::new(&home).join(".unbrowse/devnet/root.key"), Some(k)))
        } else {
            Box::new(k)
        }
    };
    let root = match KeychainStore::new(KEYCHAIN_SERVICE, "root-key").map_err(|e| e.to_string()).and_then(|k| RootKey::load(store(k).as_ref()).map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("couldn't read this node's root key from the Keychain ({e}). Open the Unbrowse app once first.");
            return ExitCode::FAILURE;
        }
    };
    // A key's token takes the salt the node drew for it, kept beside the key in the node's agents.json: the live key
    // under this index, if there is one.
    let home = std::env::var_os("UNBROWSE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::Path::new(&std::env::var("HOME").unwrap_or_default()).join(".unbrowse"));
    let agents: Vec<Value> = match unbrowse_files::AGENTS.read_at(&home.join("agents.json")) {
        Ok(a) => a.unwrap_or_default(),
        Err(r) if r.is_newer() => {
            eprintln!("{}", r.message(&home.join("agents.json")));
            return ExitCode::FAILURE;
        }
        Err(_) => Vec::new(),
    };
    let salt = agents
        .iter()
        .rev()
        .find(|a| a["index"].as_u64() == Some(index as u64) && a["revoked"] != true)
        .and_then(|a| a["salt"].as_str().map(String::from));
    let token = root.agent(index).api_token_with(salt.as_deref());
    let http = reqwest::blocking::Client::new();
    if let Err(e) = proven(&http, base, &token) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    match http.get(format!("{base}/v1/whoami")).bearer_auth(&token).send().and_then(|r| r.json::<Value>()) {
        Ok(v) if v.get("error").is_none() => eprintln!("agent {index} is live on the node: {}", v.get("agent").and_then(Value::as_str).unwrap_or("unnamed")),
        Ok(_) => {
            eprintln!("agent {index} isn't live on the node. The node makes agent 0 itself the first time it runs; for another agent, or one you revoked, make a key in the Unbrowse app (Wallet, Advanced, New agent key), then run this again.");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("couldn't reach the node at {base}: {e}. Is the Unbrowse app running?");
            return ExitCode::FAILURE;
        }
    }
    let status = std::process::Command::new("claude")
        .args(["mcp", "add", "--scope", "user", "--transport", "http", "unbrowse", &format!("{base}/mcp"), "--header"])
        .arg(format!("Authorization: Bearer {token}"))
        .status();
    match status {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("couldn't run claude: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every primitive the node has (`agent-api.json`, written from its PRIMITIVES) has a command here that sends the
    /// primitive's method to its route: a primitive added to the node fails this until unb has it.
    #[test]
    fn every_primitive_has_its_command() {
        let manifest: Value = serde_json::from_str(include_str!("../../../agent-api.json")).unwrap();
        for p in manifest["primitives"].as_array().unwrap() {
            let (cli, method, path) = (p["cli"].as_str().unwrap(), p["method"].as_str().unwrap(), p["path"].as_str().unwrap());
            let args: Vec<String> = [cli, "x", "y=1"].iter().map(|s| s.to_string()).collect();
            let want = path.replace("{id}", "x");
            match request(&args) {
                Some(Req::Get(got, _)) => assert_eq!(("GET", got.as_str()), (method, want.as_str()), "unb {cli}"),
                Some(Req::Post(got, _)) => assert_eq!(("POST", got.as_str()), (method, want.as_str()), "unb {cli}"),
                None => panic!("unb has no command {cli} for {}", p["tool"]),
            }
        }
    }

    /// A browse names the session it runs in, so two scripts on one key each keep their own page.
    #[test]
    fn a_browse_names_its_session() {
        let args: Vec<String> = ["browse", "get", "url", "--session", "checkout", "--site", "shop.example"].iter().map(|s| s.to_string()).collect();
        let Some(Req::Post(_, body)) = request(&args) else { panic!("browse posts") };
        assert_eq!(body, json!({ "do": ["get", "url"], "site": "shop.example", "goal": "", "session": "checkout" }));
    }

    #[test]
    fn a_report_says_its_kind_summary_and_what_was_expected_and_got() {
        let args: Vec<String> = ["report", "wrong_data", "returned", "another", "repo", "--expected", "treg", "--got", "firecrawl", "--route", "r1"].iter().map(|s| s.to_string()).collect();
        let Some(Req::Post(path, body)) = request(&args) else { panic!("a report is a POST") };
        assert_eq!(path, "/v1/report");
        assert_eq!(body, json!({ "kind": "wrong_data", "summary": "returned another repo", "expected": "treg", "got": "firecrawl", "route_id": "r1" }));
    }

    #[test]
    fn a_command_unb_doesnt_know_makes_no_request() {
        assert!(request(&["fetch".to_string()]).is_none());
        assert!(request(&[]).is_none());
    }
}
