use super::*;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("unbrowse-passkey-{name}-{}-{}", std::process::id(), now_ms()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn root() -> unbrowse_core::MemoryStore {
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    keys
}

/// Every way the credential's secrets could be written out: as given, decoded, or re-encoded.
fn spellings(b64: &str) -> Vec<Vec<u8>> {
    let raw = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
    vec![
        b64.as_bytes().to_vec(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&raw).into_bytes(),
        hex::encode(&raw).into_bytes(),
        raw,
    ]
}

fn credential() -> Value {
    json!({
        "credentialId": base64::engine::general_purpose::STANDARD.encode(b"credential-id-0123456789abcdef"),
        "isResidentCredential": true,
        "rpId": "example.com",
        "privateKey": base64::engine::general_purpose::STANDARD.encode(b"-----not-a-real-pkcs8-private-key-but-long-enough-----"),
        "userHandle": base64::engine::general_purpose::STANDARD.encode(b"user-handle-42"),
        "signCount": 3,
        "userName": "me@example.com"
    })
}

/// External security review round 2, 2026-11-04, item 5. On a site the vault holds a passkey for, an agent's eval
/// could call `navigator.credentials.get` with a challenge of its own (through the prototype, past any wrapper) and
/// hand the assertion out: no agent script runs there, nor while the owner enrols one. A sign-in's automatic
/// enrolment window is closed by the script instead, so nothing the script makes is kept.
/// Past what a site stays armed, a wait has nothing left to wait for.
#[test]
fn a_wait_past_what_a_site_stays_armed_is_cut_to_it() {
    assert_eq!(enrol_wait_secs(600), 600);
    assert_eq!(enrol_wait_secs(MOST_ARMED_MINUTES * 60), MOST_ARMED_MINUTES * 60);
    assert_eq!(enrol_wait_secs(7_200), MOST_ARMED_MINUTES * 60);
}

#[test]
fn no_agent_script_runs_where_a_passkey_is_in_reach() {
    let (dir, keys) = (temp("scripts"), root());
    let sealer = sealer(&keys).unwrap();
    keep(&dir, &sealer, &Secret::from_cdp(&credential()).unwrap(), How::Manual).unwrap();
    assert!(holds_scripts_in(&dir, "example.com"), "the vault holds its passkey");
    assert!(holds_scripts_in(&dir, "accounts.example.com"), "the same registrable site");
    assert!(!holds_scripts_in(&dir, "example.org"));
    // What an agent's browse command meets: its eval, and every other command that runs its script, is refused;
    // a click, which the site's own sign-in answers, is not.
    let home = crate::store::scratch_home("passkey-agent-script");
    keep(&home, &sealer, &Secret::from_cdp(&credential()).unwrap(), How::Manual).unwrap();
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let challenge = "navigator.credentials.get({publicKey:{challenge:Uint8Array.from([1,2,3]),rpId:'example.com'}})";
    let refused = crate::browse::no_script_near_a_passkey("example.com", &args(&["eval", challenge])).unwrap_err();
    assert!(refused.contains("passkey"), "{refused}");
    assert!(crate::browse::no_script_near_a_passkey("example.com", &args(&["wait", "--fn", challenge])).is_err());
    assert!(crate::browse::no_script_near_a_passkey("example.com", &args(&["click", "@e3"])).is_ok());
    // The owner said never to the site: no authenticator comes there, so nothing holds its scripts.
    set_never_in(&dir, "example.com", true).unwrap();
    assert!(!holds_scripts_in(&dir, "example.com"));
    // Enrolment windows, with no passkey kept yet.
    let empty = temp("scripts-empty");
    let guard = |site: &str, how: How| {
        let g = Arc::new(Guard { site: site.into(), at: Browser::Node.name(), armed: Mutex::new(Some((now_ms() + 60_000, how))), alive: AtomicBool::new(true), up: AtomicBool::new(true), bare: false });
        GUARDS.locked().push(g.clone());
        g
    };
    let manual = guard("enrol.example", How::Manual);
    assert!(holds_scripts_in(&empty, "enrol.example"), "the owner is enrolling one");
    let auto = guard("signin.example", How::Auto);
    assert!(!holds_scripts_in(&empty, "signin.example"), "a sign-in's window is closed instead");
    assert!(auto.armed.locked().is_none(), "closed: a passkey made now is refused");
    for g in [manual, auto] {
        g.alive.store(false, Ordering::SeqCst);
    }
    assert!(!holds_scripts_in(&empty, "enrol.example"), "no guard, no passkey: scripts run");
}

/// The authenticator never comes to a site's browser while a tab an agent's script ran in is open there: a timer
/// or listener the script left could ask it for a passkey once one is loaded.
#[test]
fn no_passkey_comes_to_a_browser_an_agent_script_ran_in() {
    let (dir, keys) = (temp("scripted"), root());
    crate::browse::mark_scripted("scripted-pk.example", "t1");
    let Err(refused) = start("scripted-pk.example", &Browser::Node, sealer(&keys).unwrap(), dir.clone()) else { panic!("an authenticator came to a scripted browser") };
    assert!(refused.contains("script ran"), "{refused}");
    assert!(no_script_left_behind("scripted-pk.example", &Browser::At("9222".into())).is_ok(), "a browser the owner named is theirs");
    assert!(no_script_left_behind("clean-pk.example", &Browser::Node).is_ok());
}

/// A site's credential exists only here, so a write that takes back another's loses it for good, and a removal put
/// back by a counter brings a passkey the owner deleted back to life (TRUST-08.1).
#[test]
fn two_writers_of_the_passkeys_lose_nothing() {
    let (dir, keys) = (temp("two-writers"), root());
    let sealer = sealer(&keys).unwrap();
    std::thread::scope(|t| {
        for w in 0..4 {
            let (dir, sealer) = (&dir, &sealer);
            t.spawn(move || {
                for i in 0..10 {
                    let mut c = credential();
                    c["credentialId"] = json!(format!("{}{w}{i}", c["credentialId"].as_str().unwrap()));
                    keep(dir, sealer, &Secret::from_cdp(&c).unwrap(), How::Manual).unwrap();
                }
            });
        }
    });
    assert_eq!(list_in(&dir).len(), 40, "every passkey kept is there");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_passkey_round_trips_sealed_and_nothing_secret_is_on_disk() {
    let (dir, keys) = (temp("vault"), root());
    let sealer = sealer(&keys).unwrap();
    let c = credential();
    let s = Secret::from_cdp(&c).unwrap();
    let p = keep(&dir, &sealer, &s, How::Manual).unwrap();
    assert_eq!((p.site.as_str(), p.account.as_str()), ("example.com", "me@example.com"));

    let disk = std::fs::read(file(&dir)).unwrap();
    for field in ["credentialId", "privateKey", "userHandle"] {
        for spelled in spellings(c[field].as_str().unwrap()) {
            assert!(!disk.windows(spelled.len()).any(|w| w == spelled.as_slice()), "{field} is on disk");
        }
    }
    assert!(!String::from_utf8_lossy(&disk).contains("sign_count"), "the counter is sealed too");

    let (back, opened) = secrets_for(&dir, &sealer, "www.example.com").pop().unwrap();
    assert_eq!(back.id, p.id);
    assert_eq!(opened.to_cdp(), c, "what goes back to the browser is what it gave");
    assert!(secrets_for(&dir, &sealer, "example.org").is_empty(), "another site gets nothing");
    assert!(secrets_for(&dir, &super::sealer(&root()).unwrap(), "example.com").is_empty(), "another node's key opens nothing");

    // A sign-in's counter is written back, sealed, with when.
    set_count(&dir, &sealer, &p.id, 9, Some(1234)).unwrap();
    let (back, opened) = secrets_for(&dir, &sealer, "example.com").pop().unwrap();
    assert_eq!((opened.sign_count, back.used), (9, Some(1234)));

    // The list shows no secret.
    let shown = serde_json::to_string(&list_in(&dir).iter().map(View::from).collect::<Vec<_>>()).unwrap();
    assert!(!shown.contains(&back.sealed) && !shown.contains("sealed"));

    // A sealed credential moved onto another entry doesn't open.
    let mut all = list_in(&dir);
    all[0].id = "000000000000".into();
    store::write_json(&file(&dir), &unbrowse_files::PASSKEYS, &all).unwrap();
    assert!(secrets_for(&dir, &sealer, "example.com").is_empty());

    assert!(remove_in(&dir, "000000000000").is_ok() && list_in(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn passkeys_are_on_unless_turned_off() {
    assert!(store::Settings::default().passkeys);
    assert!(flag(None, true) && !flag(None, false));
    assert!(!flag(Some("0"), true) && !flag(Some("off"), true), "the environment turns them off");
    assert!(flag(Some("1"), false), "and on");
    assert!(flag(Some(""), true), "an empty variable leaves the setting");
    let old: store::Settings = serde_json::from_str(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"auto_buy":true,"auto_buy_level":1.0}"#).unwrap();
    assert!(old.passkeys && old.passkeys_never.is_empty(), "settings written before passkeys read as on, with no site left out");
    // A passkey kept before automatic enrolment reads as one the owner enrolled.
    let p: Passkey = serde_json::from_str(r#"{"id":"abc","site":"example.com","account":"","created":1,"sealed":""}"#).unwrap();
    assert_eq!(p.how, How::Manual);
}

/// The owner's "never" for a site holds for the site and its subdomains, and for no other site; "allow" undoes it.
#[test]
fn a_site_said_never_to_gets_no_passkey() {
    let dir = temp("never");
    assert!(allowed_in(&dir, "example.com").is_ok(), "on by default");
    assert_eq!(set_never_in(&dir, "https://accounts.example.com/signin", true).unwrap(), "example.com");
    assert!(allowed_in(&dir, "example.com").unwrap_err().contains("never"));
    assert!(allowed_in(&dir, "login.example.com").is_err());
    assert!(allowed_in(&dir, "example.org").is_ok(), "another site is untouched");
    set_never_in(&dir, "example.com", true).unwrap();
    assert_eq!(settings_in(&dir).passkeys_never, vec!["example.com".to_string()], "said once, kept once");
    set_never_in(&dir, "example.com", false).unwrap();
    assert!(allowed_in(&dir, "example.com").is_ok());
    store::write_json(&dir.join("settings.json"), &unbrowse_files::SETTINGS, &store::Settings { passkeys: false, ..Default::default() }).unwrap();
    assert_eq!(allowed_in(&dir, "example.org").unwrap_err(), OFF, "off is off everywhere");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A WebAuthn demo site, served on 127.0.0.1 for one test: a page that registers a passkey (sending its public key
/// to the server) and signs in with one (checking the signature against that key, the challenge and the counter).
const DEMO: &str = r#"<!doctype html><title>Passkey demo</title><script>
const b64 = (b) => btoa(String.fromCharCode(...new Uint8Array(b)));
const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
const b64url = (b) => b64(b).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
// An ECDSA signature arrives DER-encoded; WebCrypto verifies the raw r || s.
function raw(der) {
  let i = 3;
  const part = () => { const n = der[i]; let v = der.slice(i + 1, i + 1 + n); i += n + 2; while (v.length > 32) v = v.slice(1); const out = new Uint8Array(32); out.set(v, 32 - v.length); return out; };
  const r = part(); const s = part(); const out = new Uint8Array(64); out.set(r); out.set(s, 32); return out;
}
// The node's authenticator attaches to a new tab within a moment; until then a request has nothing to answer it, so
// each try gives up after a few seconds and the next one finds it.
async function tries(n, f) {
  for (let i = 1; ; i++) {
    try { return await f(AbortSignal.timeout(3000)); } catch (e) { if (i >= n) throw e; }
    await new Promise((r) => setTimeout(r, 500));
  }
}
const register = (n = 5) => tries(n, async (signal) => {
  const cred = await navigator.credentials.create({ signal, publicKey: {
    challenge: crypto.getRandomValues(new Uint8Array(32)),
    rp: { id: 'localhost', name: 'Demo' },
    user: { id: new TextEncoder().encode('user-1'), name: 'me@demo.example', displayName: 'Me' },
    pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
    authenticatorSelection: { residentKey: 'required', userVerification: 'required' } } });
  await fetch('/register', { method: 'POST', body: JSON.stringify({ id: cred.id, key: b64(cred.response.getPublicKey()) }) });
  return cred.id;
});
// A sign-in with a password, then the offer a site makes after one ("add a passkey?"), taken.
const login = async (n = 5) => { await fetch('/login', { method: 'POST', body: 'me@demo.example' }); return register(n); };
const signin = (n = 5) => tries(n, async (signal) => {
  const challenge = crypto.getRandomValues(new Uint8Array(32));
  const a = await navigator.credentials.get({ signal, publicKey: { challenge, rpId: 'localhost', userVerification: 'required' } });
  const { key } = await (await fetch('/key?id=' + a.id)).json();
  const pub = await crypto.subtle.importKey('spki', unb64(key), { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
  const authData = new Uint8Array(a.response.authenticatorData);
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', a.response.clientDataJSON));
  const signed = new Uint8Array(authData.length + hash.length); signed.set(authData); signed.set(hash, authData.length);
  const verified = await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, pub, raw(new Uint8Array(a.response.signature)), signed);
  const client = JSON.parse(new TextDecoder().decode(a.response.clientDataJSON));
  const count = new DataView(a.response.authenticatorData).getUint32(33);
  return JSON.stringify({ id: a.id, ok: verified && client.type === 'webauthn.get' && client.challenge === b64url(challenge), count });
});
</script>"#;

fn serve_demo() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let keys: Arc<Mutex<HashMap<String, String>>> = Arc::default();
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let Ok(n) = conn.read(&mut chunk) else { break None };
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                let Some(end) = text.find("\r\n\r\n") else { continue };
                let len = text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    break Some((text[..end].to_string(), String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).to_string()));
                }
            };
            let Some((head, body)) = body else { continue };
            let line = head.lines().next().unwrap_or_default().to_string();
            let (kind, answer) = if line.starts_with("POST /login") {
                ("application/json", "{}".to_string())
            } else if line.starts_with("POST /register") {
                let v: Value = serde_json::from_str(&body).unwrap_or_default();
                keys.locked().insert(v["id"].as_str().unwrap_or_default().into(), v["key"].as_str().unwrap_or_default().into());
                ("application/json", "{}".to_string())
            } else if let Some(q) = line.strip_prefix("GET /key?id=") {
                let id = q.split(' ').next().unwrap_or_default();
                ("application/json", json!({ "key": keys.locked().get(id) }).to_string())
            } else {
                ("text/html", DEMO.to_string())
            };
            let _ = write!(conn, "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    port
}

/// Headless Chrome in a profile of its own, and its DevTools address.
struct Chrome {
    child: std::process::Child,
    profile: PathBuf,
    ws: String,
    /// One test's Chrome at a time: several at once load the machine enough to fail other tests' timing.
    _turn: std::sync::MutexGuard<'static, ()>,
}

static CHROME_TURN: Mutex<()> = Mutex::new(());

impl Chrome {
    /// A test holds one at a time: drop the last before launching the next.
    fn launch(name: &str) -> Chrome {
        let turn = CHROME_TURN.locked();
        let path = agent_browser_core::cdp::chrome::find_chrome().expect("the passkey test drives Chrome: install it, or Chrome for Testing with `agent-browser install`");
        let profile = temp(name);
        let child = std::process::Command::new(path)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "--disable-gpu"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..150 {
            if let Some((port, path)) = agent_browser_core::cdp::chrome::read_devtools_active_port(&profile) {
                return Chrome { child, profile, ws: format!("ws://127.0.0.1:{port}{path}"), _turn: turn };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Not left running behind the failed test.
        let mut child = child;
        let _ = child.kill();
        let _ = child.wait();
        panic!("Chrome didn't open its DevTools");
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// Opens `url` in a new tab of the browser at `ws` and runs `expression` there, as the page's own script.
fn run_on_page(rt: &tokio::runtime::Runtime, ws: &str, url: &str, expression: &str) -> Result<String, String> {
    rt.block_on(async {
        let cdp = CdpClient::connect(ws).await?;
        let t = cdp.send_command("Target.createTarget", Some(json!({ "url": url })), None).await?;
        let s = cdp.send_command("Target.attachToTarget", Some(json!({ "targetId": t["targetId"], "flatten": true })), None).await?;
        let session = s["sessionId"].as_str().unwrap_or_default().to_string();
        // WebAuthn answers only a focused page, and a headless tab opened behind another may not be.
        cdp.send_command("Page.bringToFront", None, Some(&session)).await?;
        cdp.send_command("Emulation.setFocusEmulationEnabled", Some(json!({ "enabled": true })), Some(&session)).await?;
        let ready = json!({ "expression": "document.readyState === 'complete' && typeof signin === 'function'", "returnByValue": true });
        for _ in 0..100 {
            let r = cdp.send_command("Runtime.evaluate", Some(ready.clone()), Some(&session)).await?;
            if r["result"]["value"] == json!(true) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let r = cdp
            .send_command("Runtime.evaluate", Some(json!({ "expression": expression, "awaitPromise": true, "returnByValue": true, "userGesture": true })), Some(&session))
            .await?;
        cdp.close().await;
        match r.get("exceptionDetails") {
            Some(e) => Err(e["exception"]["description"].as_str().unwrap_or("the page's script failed").to_string()),
            None => Ok(r["result"]["value"].as_str().unwrap_or_default().to_string()),
        }
    })
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..300 {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what} didn't happen");
}

/// End to end in headless Chrome: a site's page registers a passkey on the node's authenticator while an
/// enrolment waits, and the vault keeps it sealed. A second browser, with an empty profile, then signs in with it
/// from the vault alone: the site checks the signature against the key it registered. The counter goes back into
/// the vault, the sign-in is one line in the activity log, and a passkey the site makes with no enrolment asked
/// for is refused.
#[test]
fn a_passkey_enrolled_once_signs_in_from_the_vault() {
    let (dir, keys) = (temp("e2e-vault"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

    let first = Chrome::launch("e2e-first");
    let armed = enrol_in("localhost", &Browser::At(first.ws.clone()), 5, &keys, dir.clone()).unwrap();
    assert_eq!(armed.site, "localhost");
    let registered = run_on_page(&rt, &first.ws, &page, "register()").expect("the site registers a passkey");
    wait_for("the vault keeping the passkey", || list_in(&dir).len() == 1);
    let kept = list_in(&dir).remove(0);
    assert_eq!((kept.site.as_str(), kept.account.as_str()), ("localhost", "me@demo.example"));
    let disk = std::fs::read_to_string(file(&dir)).unwrap();
    assert!(!disk.contains(&registered), "the credential id is sealed");
    drop(first);

    // A browser that has never seen the passkey: before the node holds it, the site's sign-in fails.
    let second = Chrome::launch("e2e-second");
    assert!(run_on_page(&rt, &second.ws, &page, "signin(1)").is_err(), "no authenticator, no sign-in");
    assert_eq!(hold("localhost", &Browser::At(second.ws.clone()), &keys, dir.clone()).unwrap(), 1);
    let answer: Value = serde_json::from_str(&run_on_page(&rt, &second.ws, &page, "signin()").expect("the site signs in")).unwrap();
    assert_eq!(answer["id"], json!(registered), "the passkey enrolled in the first browser");
    assert_eq!(answer["ok"], json!(true), "the site verified the signature: {answer}");
    let count = answer["count"].as_u64().unwrap();
    assert!(count >= 1, "{answer}");
    let sealer = sealer(&keys).unwrap();
    wait_for("the counter going back into the vault", || secrets_for(&dir, &sealer, "localhost").first().is_some_and(|(p, s)| s.sign_count >= count && p.used.is_some()));
    let log = std::fs::read_to_string(dir.join("activity.jsonl")).unwrap();
    assert!(log.contains("Signed in with a stored passkey") && log.contains("\"site\":\"localhost\""), "{log}");
    assert!(!log.contains(&registered), "the log holds no credential");

    // No enrolment asked for: a passkey the site makes now is refused, and the vault keeps only the first.
    run_on_page(&rt, &second.ws, &page, "register()").expect("the site makes a passkey on the authenticator");
    wait_for("the refusal", || std::fs::read_to_string(dir.join("activity.jsonl")).unwrap_or_default().contains("Refused a passkey"));
    assert_eq!(list_in(&dir).len(), 1);
    drop(second);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A page left open, as the node finds it when it arrives, and a way to read its state.
fn open_page(rt: &tokio::runtime::Runtime, ws: &str, url: &str) -> (CdpClient, String) {
    rt.block_on(async {
        let cdp = CdpClient::connect(ws).await.unwrap();
        let t = cdp.send_command("Target.createTarget", Some(json!({ "url": url })), None).await.unwrap();
        let s = cdp.send_command("Target.attachToTarget", Some(json!({ "targetId": t["targetId"], "flatten": true })), None).await.unwrap();
        (cdp, s["sessionId"].as_str().unwrap_or_default().to_string())
    })
}

fn page_says(rt: &tokio::runtime::Runtime, cdp: &CdpClient, session: &str, expression: &str) -> Value {
    rt.block_on(cdp.send_command("Runtime.evaluate", Some(json!({ "expression": expression, "returnByValue": true })), Some(session))).unwrap()["result"]["value"].clone()
}

/// The site has the credential's public key and the authenticator holds its only private key, so a vault that can't
/// write this moment must not cost the owner the credential: the node holds on to it and tries again. The page can't
/// be relied on for that: here the DevTools session that ran the site's script leaves, which turns its authenticator off.
#[test]
fn a_passkey_the_vault_cant_keep_yet_is_kept_once_it_can() {
    let (dir, keys) = (temp("e2e-unkept"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-unkept");
    // A folder where the vault's file goes: every write of it fails.
    std::fs::create_dir(file(&dir)).unwrap();
    enrol_in("localhost", &Browser::At(chrome.ws.clone()), 1, &keys, dir.clone()).unwrap();
    run_on_page(&rt, &chrome.ws, &page, "register()").expect("the site registers a passkey");
    // Passes of the watch go by with the vault still shut.
    std::thread::sleep(Duration::from_secs(3));
    assert!(list_in(&dir).is_empty());
    std::fs::remove_dir(file(&dir)).unwrap();
    wait_for("the vault keeping the passkey once it can", || list_in(&dir).len() == 1);
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A page is told what the authenticator can really answer with. A passkey that won't open never reaches it, and a
/// page told there is one sends the site's sign-in to an authenticator that holds nothing, which never answers.
#[test]
fn a_passkey_that_wont_open_isnt_counted_as_held() {
    let (dir, keys) = (temp("e2e-damaged"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-damaged");
    let mut c = credential();
    c["rpId"] = json!("localhost");
    keep(&dir, &sealer(&keys).unwrap(), &Secret::from_cdp(&c).unwrap(), How::Manual).unwrap();
    let mut all = list_in(&dir);
    all[0].sealed = "AAAA".into();
    store::write_json(&file(&dir), &unbrowse_files::PASSKEYS, &all).unwrap();
    let (cdp, session) = open_page(&rt, &chrome.ws, &page);
    enrol_in("localhost", &Browser::At(chrome.ws.clone()), 5, &keys, dir.clone()).unwrap();
    wait_for("the page's guard", || page_says(&rt, &cdp, &session, "navigator.credentials.__unbrowse === true") == json!(true));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(page_says(&rt, &cdp, &session, "window.__unbrowseHeld"), json!(0));
    rt.block_on(cdp.close());
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The owner says never while a page is open: the authenticator leaves it, so the page must stop saying one holds a
/// passkey, or the site's next sign-in waits on nothing for good.
#[test]
fn a_page_hears_it_holds_nothing_once_the_owner_says_never() {
    let (dir, keys) = (temp("e2e-never"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-never");
    let mut c = credential();
    c["rpId"] = json!("localhost");
    keep(&dir, &sealer(&keys).unwrap(), &Secret::from_cdp(&c).unwrap(), How::Manual).unwrap();
    let (cdp, session) = open_page(&rt, &chrome.ws, &page);
    hold("localhost", &Browser::At(chrome.ws.clone()), &keys, dir.clone()).unwrap();
    wait_for("the page hearing of the passkey", || page_says(&rt, &cdp, &session, "window.__unbrowseHeld") == json!(1));
    set_never_in(&dir, "localhost", true).unwrap();
    wait_for("the page hearing it holds nothing", || page_says(&rt, &cdp, &session, "window.__unbrowseHeld") == json!(0));
    rt.block_on(cdp.close());
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A passkey that reaches the vault after a guard started, with an agent's script on the site meanwhile, stays off the
/// page: the authenticator signs with no one present, so what the script left there could use it.
#[test]
fn a_passkey_imported_after_a_script_ran_stays_off_the_authenticator() {
    let (dir, keys) = (temp("e2e-late-passkey"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let first = Chrome::launch("e2e-late-first");
    enrol_in("localhost", &Browser::At(first.ws.clone()), 5, &keys, dir.clone()).unwrap();
    run_on_page(&rt, &first.ws, &page, "register()").expect("the site registers a passkey");
    wait_for("the vault keeping the passkey", || list_in(&dir).len() == 1);
    drop(first);
    let vault = std::fs::read(file(&dir)).unwrap();
    std::fs::remove_file(file(&dir)).unwrap();

    // The guard starts with no script on the site and nothing to hold.
    let second = Chrome::launch("e2e-late-second");
    let g = watch("localhost", &Browser::Node, Some(second.ws.clone()), sealer(&keys).unwrap(), dir.clone()).unwrap();
    crate::browse::mark_scripted("localhost", "tab-of-a-script");
    std::fs::write(file(&dir), &vault).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(run_on_page(&rt, &second.ws, &page, "signin()").is_err(), "no passkey reached the page");
    g.alive.store(false, Ordering::SeqCst);
    drop(second);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A second caller finds a guard still on its way up: it waits for it, as the caller who started it does. A guard
/// that doesn't come up is an error, never a guard that holds nothing.
#[test]
fn a_guard_on_its_way_up_is_waited_for() {
    let guard = || Arc::new(Guard { site: "up.example".into(), at: "node".into(), armed: Mutex::new(None), alive: AtomicBool::new(true), up: AtomicBool::new(false), bare: false });
    let (g, started) = (guard(), Instant::now());
    let later = g.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        later.up.store(true, Ordering::SeqCst);
    });
    assert!(once_up(g).is_ok());
    assert!(started.elapsed() >= Duration::from_millis(300), "it waited");
    let gone = guard();
    gone.alive.store(false, Ordering::SeqCst);
    assert!(once_up(gone).is_err());
}

/// The browser going away ends an enrolment the owner asked for, and they hear it.
#[test]
fn an_enrolment_whose_browser_goes_away_is_said() {
    let (dir, keys) = (temp("e2e-enrol-gone"), root());
    let chrome = Chrome::launch("e2e-enrol-gone");
    enrol_in("localhost", &Browser::At(chrome.ws.clone()), 5, &keys, dir.clone()).unwrap();
    drop(chrome);
    wait_for("the owner being told", || std::fs::read_to_string(dir.join("activity.jsonl")).unwrap_or_default().contains("Stopped waiting to enrol"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A guard lost on its way into a page comes back, and so does the binding it reports through: nothing answers for the
/// first sends, so a page mid-navigation could otherwise stay without either for good. The script is added for the next document, not this one, so this page has only
/// the send that was lost.
#[test]
fn a_page_that_lost_its_guard_gets_it_back() {
    let (dir, keys) = (temp("e2e-lost-guard"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-lost-guard");
    // A page already open when the node arrives has no document to come, so only a send can reach it.
    let opened = rt.block_on(async {
        let cdp = CdpClient::connect(&chrome.ws).await.unwrap();
        let t = cdp.send_command("Target.createTarget", Some(json!({ "url": page.clone() })), None).await.unwrap();
        let s = cdp.send_command("Target.attachToTarget", Some(json!({ "targetId": t["targetId"], "flatten": true })), None).await.unwrap();
        let session = s["sessionId"].as_str().unwrap_or_default().to_string();
        for _ in 0..100 {
            let r = cdp.send_command("Runtime.evaluate", Some(json!({ "expression": "document.readyState === 'complete'", "returnByValue": true })), Some(&session)).await.unwrap();
            if r["result"]["value"] == json!(true) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (cdp, session)
    });
    LOSE_NEXT_GUARD.store(true, std::sync::atomic::Ordering::SeqCst);
    LOSE_NEXT_BINDING.store(true, std::sync::atomic::Ordering::SeqCst);
    enrol_in("localhost", &Browser::At(chrome.ws.clone()), 5, &keys, dir.clone()).unwrap();
    let (cdp, session) = opened;
    let guarded = rt.block_on(async {
        for _ in 0..80 {
            let r = cdp.send_command("Runtime.evaluate", Some(json!({ "expression": "navigator.credentials.__unbrowse === true && typeof window.__unbrowsePasskey === 'function'", "returnByValue": true })), Some(&session)).await.unwrap();
            if r["result"]["value"] == json!(true) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    });
    assert!(!LOSE_NEXT_GUARD.load(std::sync::atomic::Ordering::SeqCst) && !LOSE_NEXT_BINDING.load(std::sync::atomic::Ordering::SeqCst), "the first sends were lost");
    assert!(guarded, "the node puts the guard and its way of reporting back");
    rt.block_on(cdp.close());
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A site that asks for a passkey before any password, on a page with no authenticator at all: the bare guard refuses
/// at once, so the site can offer its other ways in, and nothing can be made. Enrolling later takes the guard over.
#[test]
fn a_bare_guard_refuses_a_sign_in_at_once_and_gives_way_to_an_enrolment() {
    let (dir, keys) = (temp("e2e-bare"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-bare");
    let browser = Browser::At(chrome.ws.clone());
    let bare = watch_as("localhost", &browser, None, sealer(&keys).unwrap(), dir.clone(), true).unwrap();
    let ask = "(async () => { for (let i = 0; i < 150 && !navigator.credentials.__unbrowse; i++) await new Promise(r => setTimeout(r, 100)); \
            return Promise.race([navigator.credentials.get({ publicKey: { challenge: new Uint8Array(32), userVerification: 'required' } }).then(() => 'signed', e => e.name), new Promise(r => setTimeout(() => r('waiting'), 5000))]); })()";
    assert_eq!(run_on_page(&rt, &chrome.ws, &page, ask).unwrap(), "NotAllowedError", "refused at once, not left waiting");

    enrol_in("localhost", &browser, 5, &keys, dir.clone()).unwrap();
    assert!(!bare.alive.load(Ordering::SeqCst), "the bare guard gave way");
    run_on_page(&rt, &chrome.ws, &page, "register()").expect("the site registers a passkey on the authenticator");
    wait_for("the vault keeping the passkey", || list_in(&dir).len() == 1);
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An authenticator holding none of the site's passkeys answers a passkey sign-in at once with "not allowed", as a
/// person's cancel would, so the site moves on to its other ways in (Google's "Verifying it's you" otherwise waits
/// for good). A passkey the site then offers to make still reaches the authenticator and is kept, and both
/// requests are reported in the activity log by their shape, with no credential in it.
#[test]
fn an_empty_authenticator_refuses_a_sign_in_at_once_and_still_enrols() {
    let (dir, keys) = (temp("e2e-empty"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("e2e-empty");
    enrol_in("localhost", &Browser::At(chrome.ws.clone()), 5, &keys, dir.clone()).unwrap();

    // The node's page guard arrives over CDP after the tab opens; on a loaded runner that can take seconds, and a
    // request made before it isn't the node's to report, so each probe waits for it and says so if it never came.
    let probe = "(async () => { for (let i = 0; i < 150 && !navigator.credentials.__unbrowse; i++) await new Promise(r => setTimeout(r, 100)); \
            if (!navigator.credentials.__unbrowse) throw new Error('the node never put its passkey guard in the page'); \
            const t0 = performance.now(); try { await navigator.credentials.get({ publicKey: { challenge: new Uint8Array(32), rpId: 'localhost', userVerification: 'required' } }); return 'answered'; } \
            catch (e) { return e.name + ' ' + Math.round(performance.now() - t0); } })()";
    let answer = run_on_page(&rt, &chrome.ws, &page, probe).expect("the page runs");
    let (name, ms) = answer.split_once(' ').unwrap_or((&answer, "0"));
    assert_eq!(name, "NotAllowedError", "{answer}");
    assert!(ms.parse::<u64>().unwrap_or(u64::MAX) < 2000, "refused at once, not after a wait: {answer}");

    let after_guard = "(async () => { for (let i = 0; i < 150 && !navigator.credentials.__unbrowse; i++) await new Promise(r => setTimeout(r, 100)); \
            if (!navigator.credentials.__unbrowse) throw new Error('the node never put its passkey guard in the page'); return register(); })()";
    let registered = run_on_page(&rt, &chrome.ws, &page, after_guard).expect("the site still registers a passkey");
    wait_for("the vault keeping the passkey", || list_in(&dir).len() == 1);
    wait_for("both requests reported", || {
        let log = std::fs::read_to_string(dir.join("activity.jsonl")).unwrap_or_default();
        log.contains("Passkey get request: refused at once") && log.contains("Passkey create request: ok")
    });
    let log = std::fs::read_to_string(dir.join("activity.jsonl")).unwrap();
    assert!(!log.contains(&registered), "the log holds no credential");
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A P-256 key made for these tests (PKCS#8 and its public key, base64url), and a P-384 one the authenticator
/// can't sign with. Fixtures only: no site knows them.
const P256_PKCS8: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgQImqJmqdSbqyOcnAN-Ifwmczrin9qbfTxx-8Mo7AuGahRANCAAQG3gg1HpE2n-V5c6rNd6N1BgO0JVotAdG62MzBn2jNDyw5pXpVQ-_0NtIUtFS60OEkQ-LM6LNLrsk4UxnYMd3o";
const P256_SPKI: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEBt4INR6RNp_leXOqzXejdQYDtCVaLQHRutjMwZ9ozQ8sOaV6VUPv9DbSFLRUutDhJEPizOizS67JOFMZ2DHd6A";
const P384_PKCS8: &str = "MIG2AgEAMBAGByqGSM49AgEGBSuBBAAiBIGeMIGbAgEBBDB4v35HV7wxW6ZEEp1ahHGe7Xtwo7UfmBP13l2WQqdSaPCBLhkZUiT7JPgP-wlQsOChZANiAASGejDzEZotO-aWDFAZSzKPhqnLhDOsOe2Se_iWOHRv1Di0ZlqxEiJRIdlPGyguLyDnbVPOFx6T91GNCFeu2t8lIKCGApAhmzRqD6rE-hUC4l-xUdUJfgnrcbRH_kJUt7E";
const P256_SEC1_PEM: &str = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIECJqiZqnUm6sjnJwDfiH8JnM64p/am308cfvDKOwLhmoAoGCCqGSM49\nAwEHoUQDQgAEBt4INR6RNp/leXOqzXejdQYDtCVaLQHRutjMwZ9ozQ8sOaV6VUPv\n9DbSFLRUutDhJEPizOizS67JOFMZ2DHd6A==\n-----END EC PRIVATE KEY-----\n";

/// A Bitwarden export with one passkey on `rp`, its credential id `b64.<id>`.
fn bitwarden(rp: &str, id_b64url: &str, key: &str) -> String {
    json!({ "encrypted": false, "items": [{ "type": 1, "name": "Demo", "login": {
        "uris": [{ "uri": format!("https://{rp}/") }], "username": "me@demo.example", "password": null, "totp": null,
        "fido2Credentials": [{ "credentialId": format!("b64.{id_b64url}"), "keyType": "public-key", "keyAlgorithm": "ECDSA",
            "keyCurve": "P-256", "keyValue": key, "rpId": rp, "userHandle": "dXNlci0x", "userName": "me@demo.example",
            "counter": "7", "rpName": "Demo", "userDisplayName": "Me", "discoverable": "true", "creationDate": "2026-01-01T00:00:00Z" }] } }] })
    .to_string()
}

/// Each manager that exports passkeys writes them its own way; each reads into the credential the browser's
/// authenticator takes: the id and user handle as bytes, the PKCS#8 key, the counter, the site. A key on a curve
/// the authenticator can't sign with is counted, never kept, and a file with no passkey reads as none.
#[test]
fn a_passkey_export_is_read_whoever_wrote_it() {
    let std_of = |b64url: &str| STD.encode(&*b64(b64url).unwrap());
    let (found, skipped) = read_export(&bitwarden("shop.example", "AQIDBA", P256_PKCS8));
    assert!(skipped.is_empty());
    let s = &found[0];
    assert_eq!((s.credential_id.as_str(), s.rp_id.as_str(), s.user_handle.as_str(), s.user_name.as_str()), ("AQIDBA==", "shop.example", "dXNlci0x", "me@demo.example"));
    assert_eq!((s.private_key.clone(), s.sign_count, s.resident), (std_of(P256_PKCS8), 7, true));

    // Bitwarden's own passkeys have a UUID for an id: its 16 bytes.
    let uuid = bitwarden("shop.example", "x", P256_PKCS8).replace("b64.x", "0f8fad5b-d9cb-469f-a165-70867728950e");
    assert_eq!(read_export(&uuid).0[0].credential_id, STD.encode(hex::decode("0f8fad5bd9cb469fa16570867728950e").unwrap()));

    let cxf = json!({ "version": { "major": 1, "minor": 0 }, "exporterRpId": "manager.example", "accounts": [{ "id": "a", "items": [{ "id": "i", "title": "Shop",
        "credentials": [{ "type": "passkey", "credentialId": "AQIDBA", "rpId": "shop.example", "username": "me", "userDisplayName": "Me", "userHandle": "dXNlci0x", "key": P256_PKCS8 }] }] }] });
    let (found, _) = read_export(&cxf.to_string());
    assert_eq!((found[0].credential_id.as_str(), found[0].private_key.clone(), found[0].user_name.as_str()), ("AQIDBA==", std_of(P256_PKCS8), "me"));

    let pkcs8_pem = format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", STD.encode(&*b64(P256_PKCS8).unwrap()));
    for key in [pkcs8_pem.as_str(), P256_SEC1_PEM] {
        let keepassxc = json!({ "credentialId": "AQIDBA", "privateKey": key, "relyingParty": "shop.example", "url": "https://shop.example", "userHandle": "dXNlci0x", "username": "me" });
        let (found, skipped) = read_export(&keepassxc.to_string());
        assert!(skipped.is_empty(), "{skipped:?}");
        let der = STD.decode(&found[0].private_key).unwrap();
        assert!(p256(&der), "a P-256 PKCS#8 key");
    }

    let (found, skipped) = read_export(&bitwarden("shop.example", "AQIDBA", P384_PKCS8).replace("P-256", "P-384"));
    assert!(found.is_empty());
    assert_eq!(skipped, [(UNSUPPORTED.to_string(), 1)]);
    let (found, skipped) = read_export(&bitwarden("shop.example", "AQIDBA", P384_PKCS8));
    assert!(found.is_empty() && skipped.len() == 1, "a P-384 key labelled P-256 is still refused");
    assert_eq!(read_export(r#"{"items":[{"login":{"username":"me","password":"pw"}}]}"#).0.len(), 0);
    assert_eq!(count_in("url,username,password\nhttps://a.example,me,pw\n"), 0);
}

/// An imported passkey is sealed like an enrolled one, with nothing secret on disk, and importing it again keeps
/// the vault's copy (and its counter).
#[test]
fn an_imported_passkey_is_sealed_and_kept_once() {
    let (dir, keys) = (temp("import"), root());
    let sealer = sealer(&keys).unwrap();
    let text = bitwarden("shop.example", "AQIDBAUG", P256_PKCS8);
    let done = import_in(&dir, &sealer, &text, "You").unwrap();
    assert_eq!(done.added.len(), 1);
    assert_eq!((done.added[0].site.as_str(), done.added[0].account.as_str()), ("shop.example", "me@demo.example"));
    let disk = std::fs::read_to_string(file(&dir)).unwrap();
    let key = STD.encode(&*b64(P256_PKCS8).unwrap());
    assert!(!disk.contains(&key[..40]) && !disk.contains("AQIDBAUG") && !disk.contains(P256_PKCS8), "{disk}");
    let opened = secrets_for(&dir, &sealer, "shop.example");
    assert_eq!(opened[0].1.private_key, key);
    set_count(&dir, &sealer, &done.added[0].id, 12, None).unwrap();
    let again = import_in(&dir, &sealer, &text, "You").unwrap();
    assert_eq!((again.added.len(), again.known), (0, 1));
    assert_eq!(secrets_for(&dir, &sealer, "shop.example")[0].1.sign_count, 12, "the vault's counter is kept");
    let log = std::fs::read_to_string(dir.join("activity.jsonl")).unwrap();
    assert!(log.contains("Imported a passkey") && !log.contains("AQIDBAUG") && !log.contains("me@demo.example"), "{log}");
    assert_eq!(done.added[0].how, How::Manual, "an import is the owner's own");
    assert!(import_in(&dir, &sealer, "{\"items\":[]}", "You").unwrap_err().contains("never let one out"));
    let locked = text.replacen("\"encrypted\":false", "\"encrypted\":true", 1);
    assert!(import_in(&dir, &sealer, &locked, "You").unwrap_err().contains("encrypted"), "an encrypted export is refused, not misread");
    // A site the owner said never to takes no passkey, imported or not.
    set_never_in(&dir, "shop.example", true).unwrap();
    let other = import_in(&dir, &sealer, &bitwarden("shop.example", "CQgHBgUE", P256_PKCS8), "You").unwrap();
    assert!(other.added.is_empty() && other.skipped[0].0.contains("said never"), "{other:?}");
    assert_eq!(list_in(&dir).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// End to end: a site registered a passkey somewhere else (its public key is on the site's server); the owner
/// imports the password manager's export of it, and a browser with an empty profile signs in with it from the
/// vault alone. The site checks the signature against the key it registered.
#[test]
fn an_imported_passkey_signs_in_from_the_vault() {
    let (dir, keys) = (temp("import-e2e"), root());
    let port = serve_demo();
    let page = format!("http://localhost:{port}/");
    let id = "q83vASNFZ4mrze8BI0VniQ";
    {
        use std::io::{Read, Write};
        let body = json!({ "id": id, "key": STD.encode(&*b64(P256_SPKI).unwrap()) }).to_string();
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(c, "POST /register HTTP/1.1\r\nhost: localhost\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        let _ = c.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }
    let done = import_in(&dir, &sealer(&keys).unwrap(), &bitwarden("localhost", id, P256_PKCS8), "You").unwrap();
    assert_eq!(done.added.len(), 1);

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let browser = Chrome::launch("import-e2e");
    assert!(run_on_page(&rt, &browser.ws, &page, "signin(1)").is_err(), "no authenticator, no sign-in");
    assert_eq!(hold("localhost", &Browser::At(browser.ws.clone()), &keys, dir.clone()).unwrap(), 1);
    let answer: Value = serde_json::from_str(&run_on_page(&rt, &browser.ws, &page, "signin()").expect("the site signs in")).unwrap();
    assert_eq!(answer["id"], json!(id), "the imported passkey");
    assert_eq!(answer["ok"], json!(true), "the site verified the signature: {answer}");
    assert!(answer["count"].as_u64().unwrap() > 7, "the counter carries on from the export's: {answer}");
    drop(browser);
    let _ = std::fs::remove_dir_all(&dir);
}

/// On by default: the node signs in to a site, the site offers a passkey after the sign-in, and the vault keeps it,
/// marked as enrolled automatically, with one audit line that holds no secret. The same passkey then signs in.
#[test]
fn a_sign_in_keeps_the_passkey_the_site_offers() {
    let (dir, keys) = (temp("auto-vault"), root());
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("auto");
    let browser = Browser::At(chrome.ws.clone());

    // A site the node never signed in to: what it makes is nobody's, and nothing is kept.
    assert!(run_on_page(&rt, &chrome.ws, &page, "login(1)").is_err(), "no sign-in, no authenticator");

    let armed = after_sign_in("localhost", &browser, &keys, dir.clone()).expect("on by default, no setting written");
    assert!(armed.until > now_ms());
    let registered = run_on_page(&rt, &chrome.ws, &page, "login()").expect("the site's offer is taken");
    wait_for("the vault keeping the passkey", || list_in(&dir).len() == 1);
    let kept = View::from(&list_in(&dir)[0]);
    assert_eq!((kept.site.as_str(), kept.account.as_str(), kept.how), ("localhost", "me@demo.example", How::Auto));
    let disk = std::fs::read_to_string(file(&dir)).unwrap();
    assert!(!disk.contains(&registered), "the credential id is sealed");
    // The audit line goes down after the vault holds the passkey: a loaded runner reads between the two.
    wait_for("the audit line", || std::fs::read_to_string(dir.join("activity.jsonl")).unwrap_or_default().contains("Enrolled a passkey the site offered after signing in"));
    let log = std::fs::read_to_string(dir.join("activity.jsonl")).unwrap();
    let line = log.lines().find(|l| l.contains("Enrolled a passkey the site offered after signing in")).expect("an audit line");
    let line: Value = serde_json::from_str(line).unwrap();
    assert_eq!(line["site"], json!("localhost"));
    assert!(line["at"].as_u64().is_some());
    assert!(!log.contains(&registered) && !log.contains("me@demo.example"), "the log holds no credential and no account: {log}");

    // And the kept passkey signs in.
    let answer: Value = serde_json::from_str(&run_on_page(&rt, &chrome.ws, &page, "signin()").expect("the site signs in")).unwrap();
    assert_eq!((answer["id"].clone(), answer["ok"].clone()), (json!(registered), json!(true)), "{answer}");

    // Enrolled once: a second offer, with no new sign-in, is refused.
    run_on_page(&rt, &chrome.ws, &page, "register()").expect("the site makes a passkey on the authenticator");
    wait_for("the refusal", || std::fs::read_to_string(dir.join("activity.jsonl")).unwrap_or_default().contains("Refused a passkey"));
    assert_eq!(list_in(&dir).len(), 1);
    drop(chrome);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent's sign-in — a vault login it filled — arms nothing: a passkey signs in as the owner with no password
/// and no second factor, so one an agent could make would be a credential stronger than its own key, and every
/// key on the node as strong as the weakest of them. Only the owner's own act arms an enrolment.
#[test]
fn an_agents_sign_in_arms_no_enrolment() {
    let keys = root();
    let dir = temp("agent-vault");
    store::write_json(&dir.join("settings.json"), &unbrowse_files::SETTINGS, &store::Settings::default()).unwrap();
    assert!(allowed_in(&dir, "localhost").is_ok(), "passkeys are on, and nothing says never to the site");
    // Nothing armed, and nothing written: an agent's fill arms no enrolment at all.
    assert!(signed_in(SignIn::Agent, "localhost", &keys).is_none(), "an agent's fill arms nothing");
    assert!(list_in(&dir).is_empty());
    // The owner's own act is what arms one (`after_sign_in`, and `passkey enrol` for a site already signed in to).
    let _ = std::fs::remove_dir_all(&dir);
}

/// Off, globally or for the site, a sign-in enrols nothing: no authenticator is armed, and one already armed is
/// taken off the pages the moment the owner says off, before the site can make anything on it.
#[test]
fn a_sign_in_enrols_nothing_when_the_owner_said_off_or_never() {
    let keys = root();
    let page = format!("http://localhost:{}/", serve_demo());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let chrome = Chrome::launch("opt-out");
    let browser = Browser::At(chrome.ws.clone());
    let off = || store::Settings { passkeys: false, ..Default::default() };

    // Off for every site.
    let dir = temp("off-vault");
    store::write_json(&dir.join("settings.json"), &unbrowse_files::SETTINGS, &off()).unwrap();
    assert_eq!(after_sign_in("localhost", &browser, &keys, dir.clone()).unwrap_err(), OFF);
    assert!(enrol_in("localhost", &browser, 5, &keys, dir.clone()).is_err(), "nor by hand");
    assert!(run_on_page(&rt, &chrome.ws, &page, "login(1)").is_err(), "nothing answered the site's offer");
    assert!(list_in(&dir).is_empty());

    // Never for this site.
    let dir = temp("never-vault");
    set_never_in(&dir, "localhost", true).unwrap();
    assert!(after_sign_in("localhost", &browser, &keys, dir.clone()).unwrap_err().contains("never"));
    assert!(enrol_in("localhost", &browser, 5, &keys, dir.clone()).unwrap_err().contains("never"), "nor by hand");
    assert!(run_on_page(&rt, &chrome.ws, &page, "login(1)").is_err());
    assert!(list_in(&dir).is_empty());

    // Armed by a sign-in, then the owner says never: the authenticator leaves before the site makes one.
    let dir = temp("late-vault");
    let g = {
        after_sign_in("localhost", &browser, &keys, dir.clone()).unwrap();
        guard_of("localhost", &chrome.ws).unwrap()
    };
    set_never_in(&dir, "localhost", true).unwrap();
    wait_for("the watch ending", || !g.alive.load(Ordering::SeqCst));
    assert!(run_on_page(&rt, &chrome.ws, &page, "login(1)").is_err());
    assert!(list_in(&dir).is_empty());
    drop(chrome);
}

/// The credential crosses DevTools in the clear, so only a browser on this machine is ever given one.
#[test]
fn a_passkey_goes_only_to_a_browser_on_this_machine() {
    assert!(local("127.0.0.1") && local("localhost") && local("[::1]") && local("127.0.0.9"));
    assert!(!local("10.0.0.5") && !local("browser.example") && !local(""));
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for far in ["ws://10.0.0.5:9222/devtools/browser/x", "http://browser.example:9222", "192.168.1.2:9333"] {
        assert!(rt.block_on(devtools(far)).unwrap_err().contains("another machine"), "{far}");
    }
    assert_eq!(rt.block_on(devtools("ws://127.0.0.1:9333/devtools/browser/x")).unwrap(), "ws://127.0.0.1:9333/devtools/browser/x");
}

/// A passkey goes to its own site and its subdomains, never a lookalike.
#[test]
fn a_passkey_fits_only_its_own_site() {
    assert!(fits("google.com", "accounts.google.com") && fits("accounts.google.com", "google.com"));
    assert!(!fits("google.com", "google.com.evil.example") && !fits("example.com", "example.org"));
    assert_eq!(site_arg("https://accounts.google.com/signin").unwrap(), "google.com");
    assert_eq!(site_arg("www.github.com").unwrap(), "github.com");
    assert_eq!(site_arg("localhost:8080").unwrap(), "localhost");
    assert!(site_arg("intranet").is_err());
}
