use super::*;

/// An agent's report is a public issue, so a node off the network files none, whatever its owner chose for reports.
#[test]
fn a_node_off_the_network_files_no_agents_report() {
    let (on, off) = (Config { on: true, ..Config::off() }, Config::off());
    assert!(std::ptr::eq(filed_under(Some(&on), &off, true), &on), "on the network, the owner's choice");
    assert!(std::ptr::eq(filed_under(Some(&on), &off, false), &off), "off it, nothing goes");
    assert!(std::ptr::eq(filed_under(None, &off, true), &off), "reports never started");
}
use std::io::{Read, Write};
use std::net::TcpListener;

const ID: &str = "0123456789abcdef0123456789abcdef";

fn shared() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../unbrowse-telemetry/schema.json");
    serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap()).unwrap()["reports"].clone()
}

#[test]
fn the_scrub_and_fingerprint_are_the_relays() {
    let s = shared();
    for e in s["scrub_examples"].as_array().unwrap() {
        let mut c = Counts::new();
        let got = scrub(e["in"].as_str().unwrap(), &mut c);
        assert_eq!(got, e["out"].as_str().unwrap());
        for hidden in e["private"].as_array().into_iter().flatten() {
            assert!(!got.contains(hidden.as_str().unwrap()), "{hidden} left in {got}");
        }
        // Scrubbing twice is scrubbing once: the relay's second pass changes nothing the node scrubbed.
        assert_eq!(scrub(e["out"].as_str().unwrap(), &mut Counts::new()), e["out"].as_str().unwrap());
    }
    for e in s["fingerprint_examples"].as_array().unwrap() {
        assert_eq!(fingerprint(&e["report"]), e["fingerprint"].as_str().unwrap(), "{}", e["report"]);
    }
}

#[test]
fn the_lists_are_the_relays_lists() {
    let s = shared();
    let list = |k: &str| s[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let ours = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(list("fields"), ours(FIELDS));
    assert_eq!(list("required"), ours(REQUIRED));
    assert_eq!(list("kinds"), ours(KINDS));
    assert_eq!(list("sources"), ours(SOURCES));
    assert_eq!(list("tools"), ours(TOOLS));
    assert_eq!(list("methods"), ours(METHODS));
    assert_eq!(list("route_fields"), ours(ROUTE_FIELDS));
    assert_eq!(list("last_error_fields"), ours(LAST_ERROR_FIELDS));
    for (k, n) in MAX_CHARS {
        assert_eq!(s["max_chars"][k].as_u64(), Some(*n as u64), "{k}");
    }
    assert_eq!(s["max_chars"].as_object().unwrap().len(), MAX_CHARS.len());
    assert_eq!((s["max_inputs"].as_u64(), s["max_steps"].as_u64()), (Some(MAX_INPUTS as u64), Some(MAX_STEPS as u64)));
    assert_eq!(s["per_install_per_day"].as_u64(), Some(AGENT_PER_DAY as u64));
}

/// A route learned with live values in it: an input whose default is a search, a secret input, a query.
fn route() -> store::Route {
    let mut r: store::Route = serde_json::from_value(json!({
        "id": "r1", "site": "api.github.com", "what": "repo stars", "method": "get",
        "path": "https://api.github.com/repos/firecrawl/firecrawl/issues/123456?per_page={limit}&q={q}&token=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "root": "https://github.com/firecrawl/firecrawl", "inputs": [], "steps": 1, "browser_assisted": false, "write": false,
        "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
    }))
    .unwrap();
    r.inputs = vec![
        store::RouteInput { name: "q".into(), secret: false, default: Some("lewis@unbrowse.ai".into()), file: false, optional: false, options: Vec::new() },
        store::RouteInput { name: "password".into(), secret: true, default: Some("vault:github.com:lewis".into()), file: false, optional: false, options: Vec::new() },
    ];
    r
}

#[test]
fn a_route_is_sent_as_its_shape_never_its_values() {
    let mut c = Counts::new();
    let shape = shape(&route(), &Known::none(), &mut c).unwrap();
    assert_eq!(shape, json!({ "method": "GET", "host": "*.github.com", "path": "/repos/firecrawl/firecrawl/issues/{number}", "inputs": ["q", "password"], "write": false, "steps": 0 }));
    let text = shape.to_string();
    for leak in ["lewis", "ghp_", "per_page", "vault:"] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
    assert_eq!((c.get("query"), c.get("path"), c.get("subdomain")), (Some(&1), Some(&1), Some(&1)));
}

fn route_at(path: &str) -> store::Route {
    let mut r = route();
    r.path = path.into();
    r.inputs.clear();
    r
}

#[test]
fn a_route_or_page_names_no_tenant_machine_address_or_handle() {
    let known = Known::of(&[("lewistham", "[user]")]);
    let host_path = |p: &str| {
        let s = shape(&route_at(p), &known, &mut Counts::new()).unwrap();
        format!("{}{}", s["host"].as_str().unwrap(), s["path"].as_str().unwrap())
    };
    assert_eq!(host_path("https://acme-corp.atlassian.net/in/john-smith-1a2b3c/{id}"), "*.atlassian.net/in/{id}/{id}", "a tenant under a company's suffix");
    assert_eq!(host_path("https://lewistham.github.io/blog"), "*.github.io/blog");
    assert_eq!(host_path("https://shop.acme-corp.co.uk/basket"), "*.acme-corp.co.uk/basket");
    assert_eq!(host_path("http://intranet.corp:8080/admin"), "[internal]/admin", "a name the public DNS doesn't answer");
    assert_eq!(host_path("http://localhost:3000/a"), "[internal]/a");
    assert_eq!(host_path("http://[2001:db8::1]:8080/a"), "[ip]/a");
    assert_eq!(host_path("http://192.168.1.20/a"), "[ip]/a");
    assert_eq!(host_path("https://github.com/lewistham/settings"), "github.com/[user]/settings", "the owner's own name");
    assert_eq!(host_path("https://LewisTham.com/a"), "[personal]/a");
    assert_eq!(host_path("https://github.com/repos/firecrawl/firecrawl"), "github.com/repos/firecrawl/firecrawl");
    assert_eq!(host_path("https://api.example.com/api/v2/users/u8f3/Report.pdf"), "*.example.com/api/v2/users/{id}/{id}");
    let mut c = Counts::new();
    assert_eq!(page("https://www.linkedin.com/in/john-smith-1a2b3c?trk=x", &known, &mut c).as_deref(), Some("https://*.linkedin.com/in/{id}"));
    assert_eq!(page("https://me:pw@intranet.corp:8080/x", &known, &mut c).as_deref(), Some("https://[internal]/x"));
    // What the node sends is what the relay keeps: its text rule changes none of it.
    for h in ["*.atlassian.net", "*.github.io", "*.acme-corp.co.uk", "[internal]", "[ip]", "[personal]", "github.com"] {
        assert_eq!(mask_host(h, &mut Counts::new(), true), h);
    }
}

fn cx<'a>(known: &'a Known, last: Option<Last>) -> Context<'a> {
    Context { source: "agent", version: "1.4.2", install_id: ID, known, last, now: 1_000_000 }
}

#[test]
fn an_agents_report_is_scrubbed_before_it_leaves() {
    let home = store::scratch_home("report-scrub");
    store::save_route(&route()).unwrap();
    let known = Known::of(&[("/Users/lewistham", "~"), ("lewistham", "[user]"), ("lewis-mbp", "[node]"), ("lewis_gh", "[account]")]);
    let asked = Asked {
        kind: "wrong_data".into(),
        summary: "unbrowse_do for superdesigndev/treg\nreturned firecrawl/firecrawl".into(),
        expected: "treg's stars for lewistham".into(),
        got: "firecrawl's, from https://api.github.com/repos/firecrawl/firecrawl?access_token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 on lewis-mbp, file /Users/lewistham/out.json, login lewis_gh, mail lewis@unbrowse.ai".into(),
        url: "https://github.com/superdesigndev/treg?tab=readme&utm=x#top".into(),
        route_id: "r1".into(),
        tool: "do".into(),
        goal: "x".repeat(300),
        ..Asked::default()
    };
    let (r, c) = build(&asked, &cx(&known, None));
    assert_eq!(check(&r), Ok(()));
    assert_eq!(r["summary"], "unbrowse_do for superdesigndev/treg returned firecrawl/firecrawl", "one line");
    assert_eq!(r["url"], "https://github.com/superdesigndev/treg");
    assert_eq!(r["tool"], "unbrowse_do");
    assert_eq!(r["route"]["path"], "/repos/firecrawl/firecrawl/issues/{number}");
    assert_eq!(r["got"], "firecrawl's, from https://*.github.com/repos/firecrawl/firecrawl on [node], file ~/out.json, login [account], mail [email]");
    assert_eq!(r["expected"], "treg's stars for [user]");
    assert_eq!(r["goal"].as_str().unwrap().chars().count(), 200, "capped");
    let all = r.to_string();
    for leak in ["lewistham", "lewis-mbp", "lewis_gh", "lewis@", "ghp_", "access_token", "utm", "#top"] {
        assert!(!all.contains(leak), "{leak} in {all}");
    }
    assert!(c["query"] >= 2 && c["personal"] >= 4 && c["email"] == 1, "{c:?}");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_report_names_the_agents_last_call_when_it_names_none() {
    let home = store::scratch_home("report-last");
    store::save_route(&route()).unwrap();
    let known = Known::none();
    let failure = Failure { at: 1_000_000 - 30, tool: "unbrowse_call", class: "site", error: "the site answered 403: blocked for 203.0.113.9".into() };
    let last = Last { at: 1_000_000 - 30, tool: "unbrowse_call", route_id: Some("r1".into()), failure: Some(failure.clone()) };
    let asked = Asked { kind: "failed".into(), summary: "blocked".into(), ..Asked::default() };
    let (r, _) = build(&asked, &cx(&known, Some(last.clone())));
    assert_eq!((r["tool"].clone(), r["route"]["host"].clone()), (json!("unbrowse_call"), json!("*.github.com")));
    assert_eq!(r["last_error"], json!({ "tool": "unbrowse_call", "class": "site", "error": "the site answered 403: blocked for [ip]" }));
    let mut shown = r.clone();
    shown.as_object_mut().unwrap().remove("install_id");
    crate::apischema::check(&crate::apischema::r("ReportContents"), &shown, &crate::apischema::types()).unwrap_or_else(|e| panic!("{shown}: {e}"));
    // An hour later, the last call is someone else's story.
    let stale = Last { at: 1_000_000 - 3600, failure: Some(Failure { at: 1_000_000 - 3600, ..failure }), ..last };
    let (r, _) = build(&asked, &cx(&known, Some(stale)));
    assert!(r.get("route").is_none() && r.get("last_error").is_none() && r.get("tool").is_none(), "{r}");
    let _ = std::fs::remove_dir_all(home);
}

/// What the node notes of an agent's failed call, for its next report, is the node's own description: the status
/// it answered, or the call's variant and status. Never the error the agent was told, which says the site's words.
#[test]
fn a_last_error_carries_the_status_and_variant_never_the_sites_words() {
    let site = "the site answered 403: Dear John Smith, your balance is 4,210";
    note_failure("r-last", "Failed: step 1 of 1 answered 403");
    observe("agent-a", "unbrowse_call", &json!({ "route_id": "r-last" }), &Ok(json!({ "ok": false, "error": site })));
    let f = last_of("agent-a").unwrap().failure.unwrap();
    assert_eq!((f.class, f.error.as_str()), ("site", "Failed: step 1 of 1 answered 403"));
    observe("agent-b", "unbrowse_do", &json!({}), &Err((StatusCode::BAD_GATEWAY, format!("upstream: {site}"))));
    let f = last_of("agent-b").unwrap().failure.unwrap();
    assert_eq!((f.class, f.error.as_str()), ("internal", "the node answered 502"));
    // A failure the node noted nothing of says its class alone.
    observe("agent-c", "unbrowse_call", &json!({ "route_id": "r-unknown" }), &Ok(json!({ "ok": false, "error": site })));
    assert_eq!(last_of("agent-c").unwrap().failure.unwrap().error, "");
    let last = last_of("agent-a").unwrap();
    let (r, _) = build(&Asked { kind: "failed".into(), summary: "blocked".into(), ..Asked::default() }, &Context { now: last.at, ..cx(&Known::none(), Some(last)) });
    assert_eq!(r["last_error"], json!({ "tool": "unbrowse_call", "class": "site", "error": "Failed: step 1 of 1 answered 403" }));
    assert!(!r.to_string().contains("John"));
}

#[test]
fn reports_off_stops_a_running_node_at_once() {
    let home = store::scratch_home("report-off-live");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (url, got) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/9", "new": true }));
    let on = cfg(&url);
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: false }).unwrap();
    let (r, c) = wrong_data();
    let reply = rt.block_on(file(&on, r.clone(), c.clone(), "agent", 1_000_000));
    assert_eq!(reply["report"], "off", "{reply}");
    enqueue(&r, 1_000_000);
    assert_eq!(rt.block_on(flush(&on, 1_000_060)), 0, "nothing queued goes either");
    assert!(got.locked().is_empty());
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    assert_eq!(rt.block_on(file(&on, r, c, "agent", 1_000_100))["report"], "sent");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn reports_follow_telemetry_and_the_owners_choice() {
    assert!(!decide(Some(true), true, false, false), "telemetry off turns reports off");
    assert!(!decide(Some(false), true, true, false), "the environment's off wins over the file");
    assert!(!decide(None, false, true, false), "the file's off");
    assert!(!decide(None, true, true, true), "a dev build sends only when asked");
    assert!(decide(Some(true), false, true, true), "the environment's on, in a dev build with telemetry on");
    assert!(decide(None, true, true, false), "on in a release with telemetry on, once the owner turned them on");
}

/// A report becomes a public issue, so a node sends none until its owner turns them on: with no saved choice the
/// choice is off, and a release with telemetry on still sends nothing.
#[test]
fn reports_are_off_until_the_owner_turns_them_on() {
    let home = store::scratch_home("reports-default");
    store::use_home(&home);
    assert!(!load_saved().on, "no choice saved: off");
    assert!(!decide(None, load_saved().on, true, false), "a release with telemetry on sends nothing by default");
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    assert!(load_saved().on, "the owner turned them on");
    let _ = std::fs::remove_dir_all(home);
}

/// A relay standing in for the worker: answers each report with `status` and `body`, and keeps what it was sent.
fn relay(status: u16, body: Value) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/reports", listener.local_addr().unwrap());
    let got = Arc::new(Mutex::new(Vec::new()));
    let kept = got.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                let Some(end) = text.find("\r\n\r\n") else { continue };
                let len: usize = text[..end].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    if let Ok(v) = serde_json::from_slice(&buf[end + 4..end + 4 + len]) {
                        kept.locked().push(v);
                    }
                    let b = body.to_string();
                    let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}", b.len()).as_bytes());
                    break;
                }
            }
        }
    });
    (url, got)
}

fn cfg(endpoint: &str) -> Config {
    Config { on: true, endpoint: endpoint.into(), timeout: Duration::from_millis(800), version: "1.4.2".into(), install_id: ID.into() }
}

/// A reply as `agent-api.json` describes it (`ReportResult`), so the SDKs' types hold for it.
fn typed(reply: &Value) {
    crate::apischema::check(&crate::apischema::r("ReportResult"), reply, &crate::apischema::types()).unwrap_or_else(|e| panic!("{reply}: {e}"));
}

fn wrong_data() -> (Value, Counts) {
    let asked = Asked { kind: "wrong_data".into(), summary: "returned another repo".into(), expected: "treg".into(), got: "firecrawl from https://x.com/a?q=secret".into(), ..Asked::default() };
    build(&asked, &cx(&Known::none(), None))
}

#[test]
fn a_report_is_sent_once_a_day_and_the_reply_names_its_issue() {
    let home = store::scratch_home("report-send");
    // Reports are off until the owner turns them on: this owner has.
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (url, got) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/7", "number": 7, "new": true, "reports": 1 }));
    let (r, c) = wrong_data();
    let reply = rt.block_on(file(&cfg(&url), r.clone(), c.clone(), "agent", 1_000_000));
    assert_eq!((reply["report"].clone(), reply["issue"].clone(), reply["new_issue"].clone()), (json!("sent"), json!("https://github.com/unbrowse-ai/unbrowse/issues/7"), json!(true)), "{reply}");
    assert_eq!(reply["scrubbed"]["query"], 1);
    assert!(reply["contents"].get("install_id").is_none(), "the agent is shown what goes public");
    typed(&reply);
    assert_eq!(got.locked()[0], r, "the relay is sent the report as built, install id and all");
    // The same problem again today: not sent, and the issue is named.
    let again = rt.block_on(file(&cfg(&url), r.clone(), c.clone(), "agent", 1_000_100));
    assert_eq!((again["report"].clone(), again["issue"].clone()), (json!("already_sent"), json!("https://github.com/unbrowse-ai/unbrowse/issues/7")));
    assert_eq!(got.locked().len(), 1);
    typed(&again);
    // Tomorrow it counts again.
    let tomorrow = rt.block_on(file(&cfg(&url), r, c, "agent", 1_000_000 + 86_400));
    assert_eq!(tomorrow["report"], "sent");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_report_waits_while_the_relay_is_away_and_goes_when_it_is_back() {
    let home = store::scratch_home("report-queue");
    // Reports are off until the owner turns them on: this owner has.
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1/reports", l.local_addr().unwrap())
    };
    let (r, c) = wrong_data();
    let reply = rt.block_on(file(&cfg(&closed), r.clone(), c, "agent", 1_000_000));
    assert_eq!(reply["report"], "queued", "{reply}");
    assert!(reply["why"].as_str().unwrap().contains("sends it later"));
    assert_eq!(reply["scrubbed"]["query"], 1, "the reply shows what was scrubbed");
    typed(&reply);
    let queued: Vec<Queued> = store::read_json(&queue_path(), &unbrowse_files::REPORTS_QUEUE);
    assert_eq!(queued.len(), 1);
    // A relay that is down (503) keeps it queued; one that's back takes it and empties the queue.
    let (down, _) = relay(503, json!({ "error": "reports aren't taken yet" }));
    assert_eq!(rt.block_on(flush(&cfg(&down), 1_000_060)), 0);
    assert_eq!(store::read_json::<Vec<Queued>>(&queue_path(), &unbrowse_files::REPORTS_QUEUE).len(), 1);
    let (up, got) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/8", "new": true }));
    assert_eq!(rt.block_on(flush(&cfg(&up), 1_000_120)), 1);
    assert_eq!(got.locked()[0], r);
    assert!(store::read_json::<Vec<Queued>>(&queue_path(), &unbrowse_files::REPORTS_QUEUE).is_empty());
    // Off sends nothing, queued or not.
    let mut off = cfg(&up);
    off.on = false;
    let (r2, c2) = build(&Asked { kind: "slow".into(), summary: "took a minute".into(), ..Asked::default() }, &cx(&Known::none(), None));
    let reply = rt.block_on(file(&off, r2, c2, "agent", 1_000_200));
    assert_eq!(reply["report"], "off");
    typed(&reply);
    assert_eq!(got.locked().len(), 1);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_report_the_relay_refuses_is_dropped_not_queued() {
    let home = store::scratch_home("report-refused");
    // Reports are off until the owner turns them on: this owner has.
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (url, _) = relay(400, json!({ "error": "tool is not an allowed value" }));
    let (r, c) = wrong_data();
    let reply = rt.block_on(file(&cfg(&url), r, c, "agent", 1_000_000));
    assert_eq!((reply["report"].clone(), reply["why"].clone()), (json!("refused"), json!("tool is not an allowed value")));
    typed(&reply);
    assert!(store::read_json::<Vec<Queued>>(&queue_path(), &unbrowse_files::REPORTS_QUEUE).is_empty());
    let _ = std::fs::remove_dir_all(home);
}

/// A relay that answers it has no such place, or won't take this, will say the same for a week: the report goes, as
/// a 400 does, and only what means "not now" waits.
#[test]
fn only_an_answer_that_means_not_now_keeps_a_report_waiting() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (r, _) = wrong_data();
    for status in [401, 403, 404, 405, 410, 422] {
        let (url, _) = relay(status, json!({}));
        assert!(matches!(rt.block_on(send(&cfg(&url), &r)), Outcome::Refused(_)), "{status}");
    }
    for status in [408, 425, 429, 500, 503] {
        let (url, _) = relay(status, json!({}));
        assert!(matches!(rt.block_on(send(&cfg(&url), &r)), Outcome::Later(_)), "{status}");
    }
}

/// A problem the relay refused was never reported, so nothing may say it was: the same problem later today is sent,
/// not answered "already sent".
#[test]
fn a_queued_report_the_relay_refuses_isnt_left_as_sent() {
    let home = store::scratch_home("report-refused-queued");
    store::write_json(&saved_path(), &unbrowse_files::REPORTS, &Saved { on: true }).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (r, c) = wrong_data();
    let fp = fingerprint(&r);
    let mut s = load_state(1_000_000);
    s.sent.insert(fp.clone(), Sent { day: day_of(1_000_000), issue: None });
    store::write_json(&state_path(), &unbrowse_files::REPORTS_STATE, &s).unwrap();
    enqueue(&r, 1_000_000);
    let (no, _) = relay(400, json!({ "error": "tool is not an allowed value" }));
    rt.block_on(flush(&cfg(&no), 1_000_060));
    assert!(!load_state(1_000_060).sent.contains_key(&fp));
    let (yes, _) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/8", "new": true }));
    assert_eq!(rt.block_on(file(&cfg(&yes), r, c, "agent", 1_000_120))["report"], "sent");
    let _ = std::fs::remove_dir_all(home);
}

/// A report the queue had no room for was never sent either.
#[test]
fn a_report_pushed_out_of_the_queue_isnt_left_as_sent() {
    let home = store::scratch_home("report-overflow");
    let report = |n: usize| json!({ "kind": "failed", "tool": format!("tool-{n}") });
    let mut s = load_state(1_000_000);
    for n in 0..=QUEUE_MAX {
        s.sent.insert(fingerprint(&report(n)), Sent { day: day_of(1_000_000), issue: None });
    }
    store::write_json(&state_path(), &unbrowse_files::REPORTS_STATE, &s).unwrap();
    for n in 0..=QUEUE_MAX {
        enqueue(&report(n), 1_000_000);
    }
    let s = load_state(1_000_000);
    assert!(!s.sent.contains_key(&fingerprint(&report(0))), "the first went unsent");
    assert!(s.sent.contains_key(&fingerprint(&report(QUEUE_MAX))));
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_report_with_a_field_off_the_list_never_leaves() {
    let (mut r, c) = wrong_data();
    r["cookie"] = json!("a=b");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let reply = rt.block_on(file(&cfg("http://127.0.0.1:9/v1/reports"), r, c, "agent", 1_000_000));
    assert_eq!((reply["report"].clone(), reply["why"].clone()), (json!("refused"), json!("field not allowed: cookie")));
}
