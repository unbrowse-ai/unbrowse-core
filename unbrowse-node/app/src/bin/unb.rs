//! `unb`: the node from a shell, for agents and scripts. It talks to the node app's local API with an agent's token
//! (`UNBROWSE_NODE`, `UNBROWSE_AGENT_TOKEN`, both from the setup the app shows when it makes the key).
//!
//!   unb search [words]                      routes this node knows
//!   unb learn <url> <goal words...>         have the node's browser learn the call that answers the goal
//!   unb call <route id> [name=value ...] [--pays-usd 12.50]
//!   unb whoami

use std::process::ExitCode;

use serde_json::{json, Value};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let base = std::env::var("UNBROWSE_NODE").unwrap_or_else(|_| "http://127.0.0.1:7788".into());
    let Ok(token) = std::env::var("UNBROWSE_AGENT_TOKEN") else {
        eprintln!("set UNBROWSE_AGENT_TOKEN: make an agent key in the Unbrowse app (Wallet, New agent key)");
        return ExitCode::from(2);
    };
    let http = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(330)).build().expect("client");
    let get = |path: &str| http.get(format!("{base}{path}")).bearer_auth(&token).send();
    let post = |path: &str, body: Value| http.post(format!("{base}{path}")).bearer_auth(&token).json(&body).send();

    let res = match args.first().map(String::as_str) {
        Some("whoami") => get("/v1/whoami"),
        Some("search") => {
            let q = args[1..].join(" ");
            http.get(format!("{base}/v1/routes")).query(&[("q", q)]).bearer_auth(&token).send()
        }
        Some("learn") if args.len() >= 3 => post("/v1/learn", json!({ "url": args[1], "goal": args[2..].join(" ") })),
        Some("call") if args.len() >= 2 => {
            let mut inputs = serde_json::Map::new();
            let mut pays_usd = None;
            let mut rest = args[2..].iter();
            while let Some(a) = rest.next() {
                if a == "--pays-usd" {
                    pays_usd = rest.next().and_then(|v| v.parse::<f64>().ok());
                } else if let Some((k, v)) = a.split_once('=') {
                    inputs.insert(k.to_string(), json!(v));
                }
            }
            post(&format!("/v1/routes/{}/call", args[1]), json!({ "inputs": inputs, "pays_usd": pays_usd }))
        }
        _ => {
            eprintln!("usage: unb search [words] | unb learn <url> <goal> | unb call <id> [name=value ...] [--pays-usd N] | unb whoami");
            return ExitCode::from(2);
        }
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
