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
//!   unb challenge look [--url <page>] [--site <site>] [--session <name>]
//!              [click x y | drag x y to_x to_y | type --text <words> | press --key Enter | wait --ms 2000 | done]
//!                                           a page that asks for a person, shown as a picture: read it, take one
//!                                           step, and the reply is the page again (image is a path; asks is the
//!                                           page's answer)
//!   unb open <unbrowse://link>              what a link names, from the network and the chain: calls nothing, pays nothing
//!   unb logins                              the vault's logins, by reference (never a password)
//!   unb whoami
//!   unb report <kind> <summary...> --expected <what> --got <what> [--route <id>] [--goal <words>] [--url <page>]
//!              [--tool <tool>] [--error <text>]
//!                                           report a problem with Unbrowse: scrubbed by the node, filed as a
//!                                           public GitHub issue (kind: wrong_data, false_success, failed, slow,
//!                                           confusing, other)
//!   unb judge <route id> <right|wrong> [--url <page>] [--why <text>] [--what <words>] [--fields <path,path>] [--writes|--reads] [--intent <intent id> | --bounty <id> --report <id>]
//!                                           say what a route's answer was: wrong for a page (the next `unb do` for it
//!                                           learns it afresh), what it really is, or which fields are the answer
//!   unb connect [agent index]               register this node with Claude Code as agent `index` (default: the key the
//!                                           node made itself), starting the node first if it isn't running

use std::process::ExitCode;

use serde_json::{json, Value};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = std::env::var("UNBROWSE_NODE").unwrap_or_else(|_| "http://127.0.0.1:7788".into());
    if args.first().map(String::as_str) == Some("connect") {
        return connect(&base, args.get(1).and_then(|i| i.parse().ok()));
    }
    let Ok(token) = std::env::var("UNBROWSE_AGENT_TOKEN") else {
        eprintln!("set UNBROWSE_AGENT_TOKEN, or run `unbrowse connect`: add an agent in the Unbrowse app (Money, Agents) to get its setup");
        return ExitCode::from(2);
    };
    // What the command asks for, worked out before anything is sent: a command unb doesn't know says its usage and
    // reaches no one, so the token never leaves for it.
    let Some(req) = request(&args) else {
        eprintln!("usage: unb do <goal> [--url <page>] [name=value ...] [--fields <path,...>] | unb browse <command...> [--site <site>] [--goal <words>] | unb challenge <look|click|drag|type|press|wait|done> [--url <page>] [--site <site>] [--session <name>] | unb search [words] | unb open <unbrowse://link> | unb call <id> [name=value ...] [--fields <path,...>] | unb logins | unb whoami | unb verify-candidates | unb verify <route> <entry> <amount> | unb judge <route id> <right|wrong> [--url <page>] [--why <text>] [--what <words>] [--fields <path,...>] [--writes|--reads] [--intent <intent id> | --bounty <id> --report <id>] | unb report <kind> <summary> --expected <what> --got <what> [--route <id>] [--goal <words>] [--url <page>] [--tool <tool>] [--error <text>]");
        return ExitCode::from(2);
    };
    let http = client(WAIT);
    if let Err(e) = proven(&http, &base, &token) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    let res = match req {
        Req::Get(path, None) => http.get(format!("{base}{path}")).bearer_auth(&token).send(),
        Req::Get(path, Some(q)) => http.get(format!("{base}{path}")).query(&[("q", q)]).bearer_auth(&token).send(),
        Req::Post(path, body) => http.post(format!("{base}{path}")).bearer_auth(&token).json(&body).send(),
    };
    match answer(res, &base, WAIT) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            if v.get("error").is_some() { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Err(said) => {
            eprintln!("{said}");
            ExitCode::FAILURE
        }
    }
}

/// How long unb waits for the node's answer: the node's `CALL_WAIT_SECS` (`agent-api.json`'s `call_wait_secs`), as the
/// SDKs and the MCP configs do, since a `do` may walk a page and a call may heal by walking it again.
const WAIT: std::time::Duration = std::time::Duration::from_secs(330);

/// How long unb waits for the connection itself. The node is on this machine or a near one, so a connection not made in
/// this long is a node that isn't there, said as such, never a slow answer.
const CONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The client unb asks the node with, waiting `wait` for an answer.
fn client(wait: std::time::Duration) -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder().connect_timeout(CONNECT_WAIT).timeout(wait).build().expect("a client with only timeouts set builds")
}

/// The node's answer to a request sent, as JSON, or what went wrong, said so the caller knows what to do next: a node
/// that took the request and is still working on it (issue #544: a slow `do` was told as a dead node, and a healthy
/// node was restarted) is not a node that isn't running, and neither is a node that answered with something unb can't
/// read.
fn answer(sent: reqwest::Result<reqwest::blocking::Response>, base: &str, wait: std::time::Duration) -> Result<Value, String> {
    let res = sent.map_err(|e| unanswered(&e, base, wait))?;
    let status = res.status();
    let text = res.text().map_err(|e| unanswered(&e, base, wait))?;
    serde_json::from_str(&text).map_err(|_| {
        let shown: String = text.trim().chars().take(200).collect();
        format!("the node at {base} answered ({status}), but not with JSON, so unb can't read it: {shown:?}. Is UNBROWSE_NODE the node's address?")
    })
}

/// What a request that got no answer means. A failed connection is a node that isn't there; a timeout after it is a
/// node that took the request and was still working when unb stopped waiting; anything else broke the answer on the way.
fn unanswered(e: &reqwest::Error, base: &str, wait: std::time::Duration) -> String {
    if e.is_connect() {
        format!("couldn't reach the node at {base}: {e}. Is the Unbrowse app running?")
    } else if e.is_timeout() {
        format!(
            "the node at {base} took the request but hadn't answered after {} s, when unb stops waiting. The node is up, and the work may still be running on it",
            wait.as_secs()
        )
    } else {
        format!("the node at {base} took the request, but its answer broke off: {e}")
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
        Some("challenge") if args.len() >= 2 => {
            let (mut url, mut site, mut session) = (String::new(), String::new(), env_session());
            let (mut x, mut y, mut to_x, mut to_y, mut text, mut key, mut ms): (Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<String>, Option<String>, Option<u64>) =
                (None, None, None, None, None, None, None);
            let mut action = args[1].clone();
            let mut rest = args[2..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--url" => url = rest.next().cloned().unwrap_or_default(),
                    "--site" => site = rest.next().cloned().unwrap_or_default(),
                    "--session" => session = rest.next().cloned().unwrap_or_default(),
                    "--text" => text = rest.next().cloned(),
                    "--key" => key = rest.next().cloned(),
                    "--ms" => ms = rest.next().and_then(|v| v.parse().ok()),
                    other if other.starts_with("--") => return None,
                    other if action == "look" => action = other.to_string(),
                    other => {
                        // The four numbers a click or a drag takes, in order: x y [to_x to_y].
                        let v: Option<f64> = other.parse().ok();
                        match (x, y, to_x) {
                            (None, _, _) => x = v,
                            (Some(_), None, _) => y = v,
                            (_, Some(_), None) => to_x = v,
                            _ => to_y = v,
                        }
                    }
                }
            }
            let body = json!({ "action": action, "url": url, "site": site, "session": session, "x": x, "y": y, "to_x": to_x, "to_y": to_y, "text": text, "key": key, "ms": ms });
            Req::Post("/v1/challenge".into(), body)
        }
        Some("search") => Req::Get("/v1/routes".into(), Some(args[1..].join(" "))),
        Some("inspect") if args.len() >= 2 => Req::Get(format!("/v1/routes/{}/inspect", args[1]), None),
        Some("observe") => {
            let mut site = String::new();
            let mut session = String::new();
            let mut goal = String::new();
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--site" => site = rest.next().cloned().unwrap_or_default(),
                    "--session" => session = rest.next().cloned().unwrap_or_default(),
                    "--goal" => goal = rest.next().cloned().unwrap_or_default(),
                    _ => {}
                }
            }
            Req::Post("/v1/observe".into(), json!({ "site": site, "session": session, "goal": goal }))
        }
        Some("walk") if args.len() >= 2 => {
            let mut goal = String::new();
            let mut pick = None;
            let mut what = String::new();
            let mut session = String::new();
            let mut rest = args[2..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--goal" => goal = rest.next().cloned().unwrap_or_default(),
                    "--pick" => pick = rest.next().and_then(|v| v.parse::<u64>().ok()),
                    "--what" => what = rest.next().cloned().unwrap_or_default(),
                    "--session" => session = rest.next().cloned().unwrap_or_default(),
                    other => goal = format!("{goal} {other}").trim().to_string(),
                }
            }
            Req::Post("/v1/walk".into(), json!({ "url": args[1], "goal": goal, "pick": pick, "what": what, "session": session }))
        }
        Some("open") if args.len() >= 2 => Req::Get("/v1/open".into(), Some(args[1].clone())),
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
        Some("judge") if args.len() >= 3 => {
            let mut body = serde_json::Map::new();
            let mut rest = args[3..].iter();
            while let Some(a) = rest.next() {
                let field = match a.as_str() {
                    "--url" => "url",
                    "--why" => "why",
                    "--what" => "what",
                    "--intent" => "intent",
                    "--writes" | "--reads" => {
                        body.insert("writes".into(), json!(a == "--writes"));
                        continue;
                    }
                    // A bounty the node asked about (spec §88), with the report on it.
                    "--bounty" | "--report" => {
                        body.insert(a[2..].into(), json!(rest.next()?.parse::<u64>().ok()?));
                        continue;
                    }
                    "--fields" => {
                        let paths: Vec<String> = rest.next().map(|f| f.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default();
                        body.insert("fields".into(), json!(paths));
                        continue;
                    }
                    _ => return None,
                };
                body.insert(field.into(), json!(rest.next().cloned().unwrap_or_default()));
            }
            body.insert("verdict".into(), json!(args[2]));
            Req::Post(format!("/v1/routes/{}/judge", args[1]), Value::Object(body))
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
    let answer = answer(http.get(format!("{base}/v1/node/proof")).query(&[("challenge", hex::encode(challenge))]).send(), base, WAIT)?;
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

/// Register agent `index` (else the key the node made itself) with Claude Code, its token handed straight to `claude
/// mcp add` so it never passes through a terminal, a clipboard or a chat. The token comes from `unbrowse-node agent
/// token`, which reads the root key wherever the node keeps it (the Keychain, or the 0600 file a dev build or a Linux
/// machine with no keystore uses). A machine where the node has never run gets it started here, and connect waits for
/// it to make its first key, so `npm i -g unbrowse && unbrowse connect` works on a fresh machine.
fn connect(base: &str, index: Option<u32>) -> ExitCode {
    let program = node_program();
    let probe = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(2)).build().expect("client");
    let started = !answers(&probe, base);
    if started {
        eprintln!("starting the Unbrowse node ({})...", program.display());
        if let Err(e) = start_node(&program, base) {
            eprintln!("couldn't start the node: {e}");
            return ExitCode::FAILURE;
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while !answers(&probe, base) {
        if std::time::Instant::now() > deadline {
            eprintln!("the node didn't come up at {base}; its log is {}", node_log().display());
            return ExitCode::FAILURE;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let token = match agent_token(&program, index, started.then_some(deadline)) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let http = client(WAIT);
    if let Err(e) = proven(&http, base, &token) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    let which = index.map(|i| format!("agent {i}")).unwrap_or_else(|| "your first agent".into());
    match answer(http.get(format!("{base}/v1/whoami")).bearer_auth(&token).send(), base, WAIT) {
        Ok(v) if v.get("error").is_none() => eprintln!("{which} is live on the node: {}", v.get("agent").and_then(Value::as_str).unwrap_or("unnamed")),
        Ok(_) => {
            eprintln!("{which} isn't live on the node. The node makes your first agent itself; for another one, or one you removed, add an agent in the Unbrowse app (Money, Agents), then run this again.");
            return ExitCode::FAILURE;
        }
        Err(said) => {
            eprintln!("{said}");
            return ExitCode::FAILURE;
        }
    }
    if let Some(said) = http.get(format!("{base}/v1/health")).send().and_then(|r| r.json::<Value>()).ok().as_ref().and_then(waiting_on_owner) {
        eprintln!("{said}");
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

/// What a node's health says it waits on its owner for, if it does: a machine set up with `unbrowse connect` alone may
/// never open the window that would ask them.
fn waiting_on_owner(health: &Value) -> Option<&str> {
    health["checks"]["network"]["detail"].as_str()?.strip_prefix("waiting: ")
}

/// `unbrowse-node`: beside this program (the app bundle and the npm platform package keep them together), else on PATH.
fn node_program() -> std::path::PathBuf {
    let name = if cfg!(windows) { "unbrowse-node.exe" } else { "unbrowse-node" };
    std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|d| d.join(name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from(name))
}

/// Where a node started from here writes its output: the same file the window's node writes.
fn node_log() -> std::path::PathBuf {
    unbrowse_files::private::home().join("node.log")
}

/// Whether anything answers the node's proof route at `base`.
fn answers(http: &reqwest::blocking::Client, base: &str) -> bool {
    http.get(format!("{base}/v1/node/proof")).query(&[("challenge", "00".repeat(32))]).send().is_ok()
}

/// Starts the node with no window, the way the window starts it: detached, so it outlives this command and the
/// terminal it ran in, its output appended to `node.log`. A `UNBROWSE_NODE` naming another port is the port it takes.
fn start_node(program: &std::path::Path, base: &str) -> Result<(), String> {
    let home = unbrowse_files::private::home();
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let log = node_log();
    let mut cmd;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "nohup \"$0\" >>\"$1\" 2>&1 </dev/null &"]).arg(program).arg(&log).process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let f = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        cmd = std::process::Command::new(program);
        cmd.stdout(f.try_clone().map_err(|e| e.to_string())?).stderr(f).creation_flags(0x0800_0000);
    }
    cmd.stdin(std::process::Stdio::null());
    if std::env::var_os("UNBROWSE_PORT").is_none() {
        if let Some(port) = url::Url::parse(base).ok().and_then(|u| u.port_or_known_default()) {
            cmd.env("UNBROWSE_PORT", port.to_string());
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", program.display()))?;
    if cfg!(unix) {
        // The shell exits once the node is running in the background.
        child.wait().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A live agent key's token, from `unbrowse-node agent token`. A node that has only just started makes its first key
/// once its root key is open: until `deadline`, a "no key yet" answer (exit 3) is asked again.
fn agent_token(program: &std::path::Path, index: Option<u32>, deadline: Option<std::time::Instant>) -> Result<String, String> {
    loop {
        let mut cmd = std::process::Command::new(program);
        cmd.args(["agent", "token"]);
        if let Some(i) = index {
            cmd.arg(i.to_string());
        }
        let out = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| format!("couldn't run {}: {e}", program.display()))?;
        let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !token.is_empty() {
            return Ok(token);
        }
        let waiting = out.status.code() == Some(3) && deadline.is_some_and(|d| std::time::Instant::now() < d);
        if !waiting {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if said.is_empty() { format!("{} agent token exited {}", program.display(), out.status) } else { said });
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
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
    fn a_judgment_names_its_route_verdict_page_and_fields() {
        let args: Vec<String> = ["judge", "r1", "wrong", "--url", "https://shop.example/search/x", "--why", "no listings", "--fields", "items[].title, items[].price"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let Some(Req::Post(path, body)) = request(&args) else { panic!("a judgment is a POST") };
        assert_eq!(path, "/v1/routes/r1/judge");
        assert_eq!(body, json!({ "verdict": "wrong", "url": "https://shop.example/search/x", "why": "no listings", "fields": ["items[].title", "items[].price"] }));
        // A flag unb doesn't know sends nothing, so a typo never becomes a verdict.
        assert!(request(&["judge", "r1", "wrong", "--wat", "x"].map(String::from)).is_none());
        // An answer to a bounty the node asked about (spec §88).
        let Some(Req::Post(_, body)) = request(&["judge", "0xe", "right", "--bounty", "4", "--report", "2"].map(String::from)) else { panic!("a judgment is a POST") };
        assert_eq!(body, json!({ "verdict": "right", "bounty": 4, "report": 2 }));
        let Some(Req::Post(_, body)) = request(&["judge", "r1", "wrong", "--intent", "0xab"].map(String::from)) else { panic!("a judgment is a POST") };
        assert_eq!(body, json!({ "verdict": "wrong", "intent": "0xab" }));
        assert!(request(&["judge", "r1", "right", "--bounty", "four"].map(String::from)).is_none());
    }

    #[test]
    fn connect_says_what_the_node_waits_on_its_owner_for() {
        let health = |detail: &str| json!({ "checks": { "network": { "ok": true, "detail": detail } } });
        assert_eq!(waiting_on_owner(&health("waiting: this node stays off the peer network")), Some("this node stays off the peer network"));
        assert_eq!(waiting_on_owner(&health("joined")), None);
        assert_eq!(waiting_on_owner(&json!({})), None);
    }

    /// What unb says when a GET to a listener at `base` goes unanswered or answers badly, waiting `wait`.
    fn said_for(base: &str, wait: std::time::Duration) -> String {
        answer(client(wait).get(format!("{base}/v1/whoami")).send(), base, wait).expect_err("nothing here answers with JSON")
    }

    /// A node that took the request and is still working on it is a slow answer, never a dead node (issue #544): unb
    /// says it waited, how long, and that the work may still be running, and doesn't ask whether the app is running.
    #[test]
    fn a_slow_answer_is_never_told_as_a_node_that_isnt_running() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // Takes the connection and never answers, as a node busy with a long `do` does.
        let held = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(5));
            drop(conn);
        });
        let said = said_for(&base, std::time::Duration::from_secs(1));
        assert!(said.contains("hadn't answered after 1 s"), "{said}");
        assert!(said.contains("may still be running"), "{said}");
        assert!(!said.contains("Is the Unbrowse app running?"), "{said}");
        held.join().unwrap();
    }

    /// Nothing listening is the one case that asks whether the app is running.
    #[test]
    fn a_failed_connection_asks_whether_the_app_is_running() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let said = said_for(&base, std::time::Duration::from_secs(5));
        assert!(said.starts_with(&format!("couldn't reach the node at {base}")), "{said}");
        assert!(said.ends_with("Is the Unbrowse app running?"), "{said}");
    }

    /// Something that answered, but not with JSON, is said as that, with what it sent.
    #[test]
    fn an_answer_that_isnt_json_is_said_as_such() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let other = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut asked = [0u8; 1024];
            let _ = conn.read(&mut asked);
            conn.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 15\r\nconnection: close\r\n\r\n<html>hi</html>").unwrap();
        });
        let said = said_for(&base, std::time::Duration::from_secs(5));
        assert!(said.contains("answered (200 OK), but not with JSON"), "{said}");
        assert!(said.contains("<html>hi</html>"), "{said}");
        assert!(!said.contains("Is the Unbrowse app running?"), "{said}");
        other.join().unwrap();
    }

    /// unb waits as long as the node says a client should (`call_wait_secs`), like the SDKs.
    #[test]
    fn unb_waits_as_long_as_the_node_says_a_call_may_take() {
        let manifest: Value = serde_json::from_str(include_str!("../../../agent-api.json")).unwrap();
        assert_eq!(Some(WAIT.as_secs()), manifest["local"]["call_wait_secs"].as_u64());
    }

    #[test]
    fn a_command_unb_doesnt_know_makes_no_request() {
        assert!(request(&["fetch".to_string()]).is_none());
        assert!(request(&[]).is_none());
    }
}
