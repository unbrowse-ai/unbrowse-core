//! Calls the learned SISTIC order route directly: one browser mint (the
//! booking page walk refreshes the session), then the chain replays —
//! productid -> catsection -> availability (a seat is minted) -> confirmation
//! -> rating verify -> guest login -> cart -> confirmorder. An unpaid order
//! queued for payment expires harmlessly, so this is safe to run.

use std::collections::HashMap;

use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::Trace;
use unbrowse_learn::{build, RouteClient};

fn main() {
    let raw = std::fs::read_to_string("/tmp/sistic-buy/buy1.jsonl").expect("capture");
    let mut entries = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(e) = v.get("entry") {
                entries.push(e.clone());
            }
        }
    }
    let har = serde_json::json!({ "log": { "entries": entries } });
    let trace = Trace::from_har(&serde_json::to_string(&har).unwrap(), vec![]).expect("trace");
    let g = build(
        std::slice::from_ref(&trace),
        |e| e.url.path().contains("action/confirmorder"),
    )
    .expect("graph");
    println!("== graph: {} steps, target {}", g.steps.len(), g.steps.last().unwrap().url);
    // Debug: what hangs off each step (the session-step rule needs this).
    for (n, step) in g.steps.iter().enumerate() {
        let body_kind = match &step.body {
            Some(b) => match b {
                unbrowse_learn::Body::Json { .. } => "json",
                unbrowse_learn::Body::Form { .. } => "form",
                unbrowse_learn::Body::Multipart { .. } => "multipart",
                unbrowse_learn::Body::Other => "OTHER",
                unbrowse_learn::Body::Upload { .. } => "upload",
            },
            None => "none",
        };
        if body_kind == "OTHER" || n < 5 {
            println!("  step {} {} body={} downstream:", n, step.url.chars().take(70).collect::<String>(), body_kind);
            for later in g.steps.iter().skip(n + 1) {
                for f in &later.fields {
                    if let unbrowse_learn::Class::Derived { origin } = &f.class {
                        if origin.exchange == step.exchange {
                            println!("    -> {:?} from {:?}", f.loc, origin.at);
                        }
                    }
                }
            }
        }
    }

    // Fresh session: the browser walks the booking page (queue passes on the
    // warm profile), and everything it mints lands in the jar the route draws
    // from. The old SESSION is long expired; without this the chain 401s.
    let mut mint = BrowserMint {
        frames: None,
        browser: concat!(env!("CARGO_MANIFEST_DIR"), "/../../../unbrowse-browser/cli/target/debug/agent-browser").into(),
        cdp_endpoint: None,
        user_agent: Some("unbrowse-node/0.1.0".to_string()),
        session: "sistic-call".into(),
        capture_dir: std::env::temp_dir().join("sistic-call-capture"),
        profile: dirs::home_dir().map(|h| h.join(".unbrowse/profiles/ticketing.sistic.com.sg").to_string_lossy().into_owned()),
        _host: "ticketing.sistic.com.sg".into(),
    };
    let minted = mint.mint(&"https://ticketing.sistic.com.sg/sistic/booking/ke0327".parse().unwrap());
    match minted {
        Ok(m) => {
            println!("== minted {} session values: {:?}", m.cookies.len(), m.cookies.keys().collect::<Vec<_>>());
            // The jar the route draws from: merge the fresh mint into the store
            // before the client loads it.
            let store = std::path::Path::new("/tmp/unbrowse-jar");
            let _ = std::fs::create_dir_all(store);
            let jar_path = store.join("ticketing.sistic.com.sg.json");
            let mut jar: std::collections::HashMap<String, String> = std::fs::read_to_string(&jar_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            for (k, v) in m.cookies.iter().chain(m.tokens.iter()) {
                jar.insert(k.clone(), v.clone());
            }
            let _ = std::fs::write(&jar_path, serde_json::to_string(&jar).unwrap());
            println!("== jar seeded ({} values)", jar.len());
        }
        Err(e) => {
            eprintln!("mint failed: {e} — the chain will run on the stale jar");
        }
    }

    for (n, step) in g.steps.iter().enumerate().take(10) {
        println!("  step {} [{}] {} {} (recorded {})", n, step.exchange, step.method, step.url.chars().take(60).collect::<String>(), step.status);
    }
    for f in &g.steps[3].fields {
        if let unbrowse_learn::Loc::Cookie(_) = f.loc {
            println!("  step3 {:?}: {:?}", f.loc, f.class);
        }
    }
    // every step that sets a cookie in the capture, with its exchange
    for (n, step) in g.steps.iter().enumerate() {
        let sets: Vec<String> = step.fields.iter().filter_map(|f| match (&f.loc, &f.class) {
            (unbrowse_learn::Loc::Cookie(name), unbrowse_learn::Class::Derived { origin })
                if matches!(origin.at, unbrowse_learn::provenance::At::SetCookie { .. }) => Some(name.clone()),
            _ => None,
        }).collect();
        if !sets.is_empty() {
            println!("  issuer step {} [{}] {} sets {:?}", n, step.exchange, step.url.chars().take(45).collect::<String>(), sets);
        }
    }
    let login = g.steps.iter().position(|s| s.url.contains("/login"));
    if let Some(l) = login {
        // Is the checkcart that recorded 200 a value ancestor of the login?
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![l];
        let mut hits_423 = false;
        while let Some(p) = stack.pop() {
            for f in &g.steps[p].fields {
                if let unbrowse_learn::Class::Derived { origin } = &f.class {
                    if origin.exchange == 423 { hits_423 = true; }
                    if let Some(q) = g.steps.iter().position(|s| s.exchange == origin.exchange) {
                        if seen.insert(q) { stack.push(q); }
                    }
                }
            }
        }
        println!("  login ancestor-of-423: {} (ancestors: {})", hits_423, seen.len());
        println!("  login step {}: url={:?}", l, g.steps[l].url);
        for f in &g.steps[l].fields {
            match &f.class {
                unbrowse_learn::Class::Derived { origin } => println!("    login {:?} <- ex {} {:?}", f.loc, origin.exchange, origin.at),
                c => println!("    login {:?} class {:?}", f.loc, c),
            }
        }
    }
    println!("  guest-login step in chain: {:?}", login);
    // Dangling origins: a Derived field whose source exchange is not itself a
    // step means the chain can never satisfy it.
    {
        let step_ex: std::collections::HashSet<usize> = g.steps.iter().map(|s| s.exchange).collect();
        println!("  step exchanges: {:?}", g.steps.iter().take(12).map(|s| s.exchange).collect::<Vec<_>>());
        println!("  has 7: {}", step_ex.contains(&7));
        for n in 3..6 {
            if let Some(step) = g.steps.get(n) {
                println!("  step {} ex {} {}:", n, step.exchange, step.url.chars().take(55).collect::<String>());
                for f in &step.fields {
                    match &f.class {
                        unbrowse_learn::Class::Derived { origin } => println!("     {:?} <- ex {} {:?}", f.loc, origin.exchange, origin.at),
                        c => println!("     {:?} class {:?}", f.loc, c),
                    }
                }
            }
        }
        for (n, step) in g.steps.iter().enumerate() {
            for f in &step.fields {
                if let unbrowse_learn::Class::Derived { origin } = &f.class {
                    let later = origin.exchange > step.exchange;
                    if !step_ex.contains(&origin.exchange) || later || n < 6 {
                        println!("  ORIGIN step {} (ex {}) {} {:?} -> exchange {}{}",
                            n, step.exchange, step.url.chars().take(40).collect::<String>(), f.loc,
                            origin.exchange, if later { " LATER-THAN-STEP" } else { "" });
                    }
                }
            }
        }
    }

    let mut client = RouteClient::new(g)
        .with_chrome_transport()
        .with_session_store("/tmp/unbrowse-jar")
        .with_browser(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../unbrowse-browser/cli/target/debug/agent-browser"))
        .with_root("https://ticketing.sistic.com.sg/sistic/booking/ke0327", "POST", "confirmorder");

    match client.call(&HashMap::new()) {
        Ok(v) => {
            println!("== order route answered:");
            let pretty = serde_json::to_string_pretty(&v).unwrap_or_default();
            println!("{}", &pretty[..pretty.len().min(600)]);
        }
        Err(e) => println!("== failed: {e:?}"),
    }
}
