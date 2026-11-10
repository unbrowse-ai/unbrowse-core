//! A page that asks for a person, as the agent's own eyes and hands: the node shows the page — a picture and what it
//! says — and the agent says what to do, one step at a time. The model is the agent's; the node calls none. The page's
//! own answer decides whether it passed: `asks` is read from the page after every step, never assumed.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use unbrowse_learn::cdp::client::CdpClient;
use unbrowse_learn::challenge::{self as page_act, Act, Page, Shot, State};

use crate::sync::Locked;

/// What was tried on each page, so the agent sees its own steps and can stop repeating one.
static SAID: LazyLock<Mutex<HashMap<String, Vec<String>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The most steps kept per page.
const SAID_MOST: usize = 40;

fn key_of(site: &str, session: &str) -> String {
    format!("{site}|{session}")
}

fn said(site: &str, session: &str) -> Vec<String> {
    SAID.locked().get(&key_of(site, session)).cloned().unwrap_or_default()
}

fn note(site: &str, session: &str, step: String) {
    let mut all = SAID.locked();
    let list = all.entry(key_of(site, session)).or_default();
    list.push(step);
    let n = list.len();
    if n > SAID_MOST {
        list.drain(..n - SAID_MOST);
    }
}

fn forget(site: &str, session: &str) {
    SAID.locked().remove(&key_of(site, session));
}

/// Shows the page: a picture of it, its address, its title, its readable text, and whether it still asks for a person.
pub fn look(who: &str, site: &str, session: &str, url: &str) -> Result<Value, String> {
    show(who, site, session, url, None)
}

/// Takes one step on the page and shows it again, so the agent sees what its step did.
pub fn act(who: &str, site: &str, session: &str, act: Act) -> Result<Value, String> {
    show(who, site, session, "", Some(act))
}

fn show(who: &str, site: &str, session: &str, url: &str, act: Option<Act>) -> Result<Value, String> {
    let site = if !url.trim().is_empty() {
        // The page to meet is opened in the session's own tab, as the agent would have opened it.
        crate::browse::act(&["open".to_string(), url.trim().to_string()], None, who, session)?;
        crate::browse::last_site(session).ok_or("the page didn't open")?
    } else if !site.trim().is_empty() {
        unbrowse_learn::identity::site_of(site.trim())
    } else {
        crate::browse::last_site(session).ok_or("no page is open: give url, or open one with unbrowse_browse")?
    };
    // The step, and the picture after it, are one turn of the site's browser: no card fill or agent command comes
    // between them, and the gates are read inside it, so a hold begun while it waited is seen.
    crate::browse::in_the_sites_turn(&site.clone(), || shown(who, &site, session, act))
}

fn shown(_who: &str, site: &str, session: &str, act: Option<Act>) -> Result<Value, String> {
    let site = site.to_string();
    // The step, and the picture after it, go to the page only as any agent command would: the card gate, the owner's
    // hold on the page, the pause and the exclusions decide here as they do for `unbrowse_browse`. While a checkout
    // waits anywhere, a step is refused on every site, and a picture only on a site the hold covers.
    let command = act.as_ref().map_or("screenshot", Act::command);
    crate::browse::may_drive_the_page(&site, session, &[command.to_string()])?;
    if act.is_some() {
        crate::browse::may_drive_the_page(&site, session, &["screenshot".to_string()])?;
    }
    let tab = crate::browse::tab_of(session);
    let cdp = crate::browse::cdp_of(&site).ok_or_else(|| format!("{site}'s browser isn't open: it opens when an agent browses the site"))?;
    let target = crate::browse::target_of(&site, &tab).ok_or("the session's tab isn't open in that browser")?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let opened = rt.block_on(open(&cdp, &target))?;
    let mut page = CdpPage { rt, client: opened.client, session: opened.session, viewport: opened.viewport, url: opened.url, title: opened.title };
    let done = matches!(act, Some(Act::Done));
    if let Some(act) = &act {
        match take(&mut page, act) {
            Ok(()) => note(&site, session, act.said()),
            Err(e) => note(&site, session, format!("{} failed: {e}", act.said())),
        }
    }
    if done {
        page.settle(600);
    } else if act.is_none() {
        // A widget that inserts itself after load (a Turnstile, a late challenge frame) is in the picture taken a moment
        // later, so the page is given that moment before it is read: a state read first would miss what the shot shows.
        page.settle(500);
    }
    let shot = page.shot()?;
    let state = page.state()?;
    let image = save_shot(session, &shot.png)?;
    let reply = json!({
        "site": site,
        "url": state.url,
        "title": state.title,
        "text": state.text.chars().take(4000).collect::<String>(),
        "asks": state.asks_a_person,
        "w": shot.w,
        "h": shot.h,
        "image": image,
        "mime": "image/png",
        "said": said(&site, session),
    });
    if done && !state.asks_a_person {
        forget(&site, session);
    }
    Ok(reply)
}

/// Takes the step on the page.
fn take(page: &mut CdpPage, act: &Act) -> Result<(), String> {
    match act {
        Act::Click(x, y) => page.click(*x, *y)?,
        Act::Drag(from, to) => page.drag(*from, *to)?,
        Act::Type(text) => page.type_text(text)?,
        Act::Press(key) => page.press(key)?,
        Act::Wait(ms) => page.settle(*ms),
        // `done` says what the agent thinks; the page is read after it, and says whether it asked still.
        Act::Done => {}
    }
    Ok(())
}

/// Where the challenge tool keeps the pictures it takes: the node's own, under its home.
fn shots_dir() -> std::path::PathBuf {
    crate::store::home().join("shots")
}

/// The bytes of a picture this tool took, for a reply to carry: only a file in [`shots_dir`], by its real path. Any
/// other path a reply might name (a value a site put in an answer, a file of the owner's) is never read into one.
pub(crate) fn picture(path: &str) -> Option<Vec<u8>> {
    let dir = shots_dir().canonicalize().ok()?;
    let file = std::path::Path::new(path).canonicalize().ok()?;
    let ours = file.parent() == Some(dir.as_path())
        && file.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("challenge-") && n.ends_with(".png"))
        && std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
    ours.then(|| std::fs::read(&file).ok()).flatten()
}

/// Where a picture of the page is kept for the agent to read, under the node's home.
fn save_shot(session: &str, png: &[u8]) -> Result<String, String> {
    let dir = shots_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let safe: String = session.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("challenge-{safe}-{stamp}.png"));
    std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.to_string_lossy().into_owned())
}

/// What the page is before the first step: the tab's line, its size, and where it is.
struct Opened {
    client: Arc<CdpClient>,
    session: String,
    viewport: (f64, f64),
    url: String,
    title: String,
}

async fn open(ws: &str, target: &str) -> Result<Opened, String> {
    let client = Arc::new(CdpClient::connect(ws).await?);
    let attached = client.send_command("Target.attachToTarget", Some(json!({ "targetId": target, "flatten": true })), None).await?;
    let session = attached["sessionId"].as_str().ok_or("the browser didn't let the node attach")?.to_string();
    let _ = client.send_command("Page.enable", None, Some(&session)).await;
    let _ = client.send_command("Runtime.enable", None, Some(&session)).await;
    let viewport = layout(&client, &session).await;
    let (url, title) = where_it_is(&client, &session).await;
    Ok(Opened { client, session, viewport, url, title })
}

async fn layout(client: &CdpClient, session: &str) -> (f64, f64) {
    client
        .send_command("Page.getLayoutMetrics", None, Some(session))
        .await
        .ok()
        .and_then(|m| {
            let v = m.get("cssVisualViewport")?;
            Some((v.get("clientWidth")?.as_f64()?, v.get("clientHeight")?.as_f64()?))
        })
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .unwrap_or((1280.0, 800.0))
}

async fn where_it_is(client: &CdpClient, session: &str) -> (String, String) {
    let said = client
        .send_command(
            "Runtime.evaluate",
            Some(json!({ "expression": "JSON.stringify({url:location.href,title:document.title})", "returnByValue": true })),
            Some(session),
        )
        .await
        .ok()
        .and_then(|v| v.pointer("/result/value").and_then(|x| x.as_str()).map(String::from));
    let v: Value = said.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    (
        v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string(),
        v.get("title").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
    )
}

/// The page over the DevTools line: pictures, mouse and keys at CSS pixels, and the page's own markup to decide whether
/// it still asks for a person.
struct CdpPage {
    rt: tokio::runtime::Runtime,
    client: Arc<CdpClient>,
    session: String,
    viewport: (f64, f64),
    url: String,
    title: String,
}

impl CdpPage {
    fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        self.rt.block_on(async { self.client.send_command(method, Some(params), Some(&self.session)).await })
    }
}

impl Page for CdpPage {
    fn shot(&mut self) -> Result<Shot, String> {
        let (w, h) = self.viewport;
        let said = self.send(
            "Page.captureScreenshot",
            json!({ "format": "png", "clip": { "x": 0.0, "y": 0.0, "width": w, "height": h, "scale": 1.0 }, "captureBeyondViewport": false }),
        )?;
        let b64 = said.get("data").and_then(|d| d.as_str()).ok_or("the browser took no picture")?;
        let png = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).map_err(|e| e.to_string())?;
        Ok(Shot { png, w, h })
    }

    fn click(&mut self, x: f64, y: f64) -> Result<(), String> {
        self.send("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }))?;
        self.send("Input.dispatchMouseEvent", json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1 }))?;
        // A press held for a moment, as a hand's is: widgets that time a gesture read an instant press as a script.
        std::thread::sleep(std::time::Duration::from_millis(40));
        self.send("Input.dispatchMouseEvent", json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1 }))?;
        self.settle(300);
        Ok(())
    }

    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Result<(), String> {
        let (x0, y0) = from;
        let (x1, y1) = to;
        self.send("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x0, "y": y0 }))?;
        self.send("Input.dispatchMouseEvent", json!({ "type": "mousePressed", "x": x0, "y": y0, "button": "left", "buttons": 1, "clickCount": 1 }))?;
        // The move is stepped like a hand's: a slider reads the path, not only where it ended.
        for step in 1..=8u32 {
            let f = step as f64 / 8.0;
            let (x, y) = (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
            self.send("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y, "button": "left", "buttons": 1 }))?;
            std::thread::sleep(std::time::Duration::from_millis(24));
        }
        // Held at the end before letting go, as a hand does: a slider that reads the gesture is given one.
        std::thread::sleep(std::time::Duration::from_millis(150));
        self.send("Input.dispatchMouseEvent", json!({ "type": "mouseReleased", "x": x1, "y": y1, "button": "left", "buttons": 0, "clickCount": 1 }))?;
        self.settle(300);
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), String> {
        self.send("Input.insertText", json!({ "text": text }))?;
        self.settle(200);
        Ok(())
    }

    fn press(&mut self, key: &str) -> Result<(), String> {
        let (code, vk, text) = match key {
            "Enter" => ("Enter", 13u32, Some("\r")),
            "Tab" => ("Tab", 9, None),
            "Escape" => ("Escape", 27, None),
            "Backspace" => ("Backspace", 8, None),
            other => return Err(format!("the node presses Enter, Tab, Escape or Backspace, not {other:?}")),
        };
        let mut down = json!({ "type": "rawKeyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk });
        if let Some(t) = text {
            down["type"] = json!("keyDown");
            down["text"] = json!(t);
            down["unmodifiedText"] = json!(t);
        }
        self.send("Input.dispatchKeyEvent", down)?;
        self.send("Input.dispatchKeyEvent", json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk }))?;
        self.settle(300);
        Ok(())
    }

    fn state(&mut self) -> Result<State, String> {
        let said = self.send(
            "Runtime.evaluate",
            json!({
                "expression": "JSON.stringify({url:location.href,title:document.title,text:(document.body&&document.body.innerText||'').slice(0,4000),html:(document.documentElement&&document.documentElement.outerHTML||'').slice(0,300000),answered:[...document.querySelectorAll('input,textarea')].some(e=>/-response$/i.test(e.name||'')&&String(e.value||'').length>0)})",
                "returnByValue": true
            }),
        )?;
        let raw = said.pointer("/result/value").and_then(|v| v.as_str()).ok_or("the page said nothing")?;
        let v: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        self.url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
        self.title = v.get("title").and_then(|t| t.as_str()).unwrap_or_default().to_string();
        let html = v.get("html").and_then(|h| h.as_str()).unwrap_or_default().to_string();
        let text = v.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_string();
        let at = url::Url::parse(&self.url).ok();
        // A widget that has answered (its `<widget>-response` field holds a token) is the site's own word that the check
        // passed, wherever its frame still sits: the page is no longer asking, even before it navigates.
        let answered = v.get("answered").and_then(|a| a.as_bool()).unwrap_or(false);
        // A page that says, in its own words, that it wants a person: a code to type, a slide, a robot check. The same
        // generic words the test bank labels a challenge by, never a vendor's name; the agent's look settles it.
        let lower = text.to_lowercase();
        let says = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        let cue = says(&["captcha", "验证码", "verify you are human", "verify you're a human", "verify you’re a human", "please slide to verify", "slide to verify", "i'm not a robot", "i am not a robot", "human verification", "security check"]);
        // The site's own word that the check was passed, on the page itself: a code challenge whose page stays put.
        let passed = says(&["验证成功", "verification successful", "captcha is passed", "challenge success"]);
        let asks = !answered && !passed && (at.as_ref().is_some_and(|at| page_act::asks_a_person(&html, at)) || cue);
        Ok(State {
            url: self.url.clone(),
            title: self.title.clone(),
            text,
            asks_a_person: asks,
        })
    }

    fn settle(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms.min(20_000)));
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    /// The challenge tool's steps and pictures cross the rules every agent command does: where the owner's card sits,
    /// no click, key or picture reaches the page (a picture of a checkout is a read of the card), and nothing is asked of
    /// a browser first.
    /// While a checkout waits for the owner anywhere, the challenge tool takes no step on any other site (a click, a
    /// drag, a key, typed text): a page it doesn't own may still commit an order. Its look, a picture and a read,
    /// passes the gate on an unrelated site (and then needs that site's browser, which this test has none of).
    #[test]
    fn while_a_checkout_waits_a_challenge_takes_no_step_on_any_site() {
        let _home = crate::store::scratch_home("challenge-any-hold");
        crate::payhold::seal_for_tests();
        crate::payhold::begin("checkout-waiting.example", &[]).unwrap();
        for a in [Act::Click(10.0, 10.0), Act::Drag((1.0, 1.0), (50.0, 1.0)), Act::Type("hello".into()), Act::Press("Enter".into())] {
            let why = act("agent", "unrelated.example", "s1", a).unwrap_err();
            assert!(why.contains("waiting for the owner"), "{why}");
        }
        let looked = look("agent", "unrelated.example", "s1", "").unwrap_err();
        assert!(!looked.contains("waiting for the owner"), "a look reads another site: {looked}");
        crate::payhold::release("checkout-waiting.example").unwrap();
    }

    #[test]
    fn a_challenge_step_never_reaches_a_page_where_the_owners_card_sits() {
        let _home = crate::store::scratch_home("challenge-card-gate");
        crate::payhold::seal_for_tests();
        crate::payhold::begin("held.example", &[]).unwrap();
        for step in [None, Some(Act::Click(10.0, 10.0)), Some(Act::Type("4111".into())), Some(Act::Press("Enter".into())), Some(Act::Done)] {
            let said = match step {
                None => look("agent", "held.example", "s1", ""),
                Some(a) => act("agent", "held.example", "s1", a),
            };
            assert_eq!(said.unwrap_err(), crate::browse::CARD_IS_THE_OWNERS, "a step reached a page where the card sits");
        }
        crate::payhold::release("held.example").unwrap();
    }

    /// A reply's picture is read only when it is one this tool took: any other path a reply names, a file of the
    /// owner's or a site's, is never read into it.
    #[test]
    fn only_a_picture_the_node_took_is_read_into_a_reply() {
        let _home = crate::store::scratch_home("challenge-picture");
        let mine = save_shot("s1", b"\x89PNG").unwrap();
        assert_eq!(picture(&mine).as_deref(), Some(&b"\x89PNG"[..]));
        let elsewhere = crate::store::home().join("secret.png");
        std::fs::write(&elsewhere, b"owner's").unwrap();
        assert_eq!(picture(&elsewhere.to_string_lossy()), None, "a file outside the tool's own pictures");
        let named_like_one = crate::store::home().join("shots").join("challenge-x-1.png.link");
        std::fs::write(&named_like_one, b"x").unwrap();
        assert_eq!(picture(&named_like_one.to_string_lossy()), None);
        let link = crate::store::home().join("shots").join("challenge-link-1.png");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
            assert_eq!(picture(&link.to_string_lossy()), None, "a link in the folder to a file outside it");
        }
        assert_eq!(picture("/etc/hosts"), None);
    }
}
