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
    let tab = crate::browse::tab_of(session);
    let cdp = crate::browse::cdp_of(&site).ok_or_else(|| format!("{site}'s browser isn't open: it opens when an agent browses the site"))?;
    let target = crate::browse::target_of(&site, &tab).ok_or("the session's tab isn't open in that browser")?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let opened = rt.block_on(open(&cdp, &target))?;
    let mut page = CdpPage { rt, client: opened.client, session: opened.session, viewport: opened.viewport, url: opened.url, title: opened.title };
    let done = matches!(act, Some(Act::Done));
    // A page holding a secret is pictured only while the secret is painted nowhere on it, read before the step and
    // again before the picture (a step may show it: the page's own "show password"). The steps themselves are hands,
    // never the agent's code, so they leave the tab fillable and may touch a held page (`browse::picture_hides_secrets`).
    crate::browse::may_picture(&site, &tab, || page.shown(&site))?;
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
    crate::browse::may_picture(&site, &tab, || page.shown(&site))?;
    let shot = page.shot()?;
    let state = page.state()?;
    let image = save_shot(session, &shot.png)?;
    let reply = json!({
        "site": site,
        "url": state.url,
        "title": state.title,
        "text": crate::browse::unsaid(&site, state.text.chars().take(4000).collect::<String>()),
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
    // Whoever looked, a page that asks nobody is a door passed: a walk of the site need not wait out its rest.
    if !state.asks_a_person {
        crate::learn::the_door_was_met(&site);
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

/// Where a picture of the page is kept for the agent to read, under the node's home.
fn save_shot(session: &str, png: &[u8]) -> Result<String, String> {
    let dir = crate::store::home().join("shots");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    forget_old_shots(&dir, SystemTime::now());
    let safe: String = session.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("challenge-{safe}-{stamp}.png"));
    std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.to_string_lossy().into_owned())
}

/// How long a picture of a page is kept: long enough for the agent that asked for it to read it.
const SHOT_KEPT: std::time::Duration = std::time::Duration::from_secs(600);

/// Clears the pictures in `dir` older than `SHOT_KEPT`: each shows a signed-in page, and none has a use after the
/// agent has looked. MCP removes its own as it hands it over (`api::mcp`); this is for one read by its path.
// shortcut: runs when the next picture is taken, so the last ones stay until then; clear on a timer if that matters.
fn forget_old_shots(dir: &std::path::Path, now: SystemTime) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|at| now.duration_since(at).ok()).is_some_and(|age| age > SHOT_KEPT);
        if old && entry.file_name().to_string_lossy().starts_with("challenge-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What the page is before the first step: the tab's line, its size, and where it is.
struct Opened {
    client: Arc<CdpClient>,
    session: String,
    viewport: View,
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

/// The part of the document the tab shows: where it sits in the document and its size, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// The tab's view read from the browser's layout: the visual viewport's place in the document (`pageX`, `pageY`) and its
/// size. A page scrolled to its form shows the form, not the document's top, so a picture clipped at the document's
/// origin is of a part nobody can see, blank, while the page still asks.
fn view_of(metrics: &Value) -> Option<View> {
    let v = metrics.get("cssVisualViewport")?;
    let w = v.get("clientWidth")?.as_f64()?;
    let h = v.get("clientHeight")?.as_f64()?;
    let x = v.get("pageX").and_then(|n| n.as_f64()).unwrap_or(0.0).max(0.0);
    let y = v.get("pageY").and_then(|n| n.as_f64()).unwrap_or(0.0).max(0.0);
    (w > 0.0 && h > 0.0).then_some(View { x, y, w, h })
}

/// The clip of a picture of what the tab shows: the view's own place in the document, at one image pixel per CSS
/// pixel, so a point in the picture is the point a click at the same place lands on (clicks are viewport pixels).
fn clip_of(view: View) -> Value {
    json!({ "x": view.x, "y": view.y, "width": view.w, "height": view.h, "scale": 1.0 })
}

async fn layout(client: &CdpClient, session: &str) -> View {
    client
        .send_command("Page.getLayoutMetrics", None, Some(session))
        .await
        .ok()
        .and_then(|m| view_of(&m))
        .unwrap_or(View { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 })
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
    viewport: View,
    url: String,
    title: String,
}

impl CdpPage {
    fn send(&self, method: &str, params: Value) -> Result<Value, String> {
        self.rt.block_on(async { self.client.send_command(method, Some(params), Some(&self.session)).await })
    }

    /// The node's own read of what the page paints (`browse::shown_js`): `None` when the page wouldn't say.
    fn shown(&self, site: &str) -> Option<crate::browse::Shown> {
        let said = self.send("Runtime.evaluate", json!({ "expression": crate::browse::shown_js(site), "returnByValue": true })).ok()?;
        crate::browse::Shown::of(&said.pointer("/result/value")?.to_string())
    }
}

impl Page for CdpPage {
    fn shot(&mut self) -> Result<Shot, String> {
        // Read where the tab is at the moment of the picture: a step may have scrolled it (a focus, a click on a box
        // below the fold), and the picture is of what the tab shows now.
        if let Some(view) = self.send("Page.getLayoutMetrics", json!({})).ok().and_then(|m| view_of(&m)) {
            self.viewport = view;
        }
        let View { w, h, .. } = self.viewport;
        let said = self.send("Page.captureScreenshot", json!({ "format": "png", "clip": clip_of(self.viewport), "captureBeyondViewport": false }))?;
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
                "expression": "JSON.stringify((()=>{const f=(document.documentElement&&document.documentElement.outerHTML)||'';const cut=f.length>300000;return {url:location.href,title:document.title,text:(document.body&&document.body.innerText||'').slice(0,4000),html:f.slice(0,300000),body:cut?((document.body&&document.body.outerHTML)||'').slice(0,300000):'',cut:cut,answered:[...document.querySelectorAll('input,textarea')].some(e=>/-response$/i.test(e.name||'')&&String(e.value||'').length>0)}})())",
                "returnByValue": true
            }),
        )?;
        let raw = said.pointer("/result/value").and_then(|v| v.as_str()).ok_or("the page said nothing")?;
        let v: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        self.url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
        self.title = v.get("title").and_then(|t| t.as_str()).unwrap_or_default().to_string();
        let html = {
            let whole = v.get("html").and_then(|h| h.as_str()).unwrap_or_default().to_string();
            let body = v.get("body").and_then(|h| h.as_str()).unwrap_or_default().to_string();
            let cut = v.get("cut").and_then(|c| c.as_bool()).unwrap_or(false);
            page_act::page_or_body(&whole, &body, cut).to_string()
        };
        let text = v.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_string();
        let at = url::Url::parse(&self.url).ok();
        // A widget that has answered (its `<widget>-response` field holds a token) is the site's own word that the check
        // passed, wherever its frame still sits: the page is no longer asking, even before it navigates.
        let answered = v.get("answered").and_then(|a| a.as_bool()).unwrap_or(false);
        // A page that says, in its own words, that it wants a person: a code to type, a slide, a robot check. The same
        // generic words the test bank labels a challenge by, never a vendor's name; the agent's look settles it.
        let lower = text.to_lowercase();
        let says = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        let cue = wants_a_person(&lower);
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

/// Whether a page says, in its own words, that it wants a person: a code to type, a box to tick, a slide. The words a
/// page uses for the ask, never a vendor's name. One reading, for the page an agent is shown and for the page a
/// route read back: a check handed over as a route's answer is a wrong success.
pub(crate) fn wants_a_person(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["captcha", "验证码", "完成验证", "您是真人", "verify you are human", "verify you're a human", "verify you’re a human", "confirm you’re human", "confirm you're human", "confirm you are human", "prove your humanity", "please slide to verify", "slide to verify", "i'm not a robot", "i am not a robot", "human verification", "security check", "unusual browser activity", "unusual traffic"]
        .iter()
        .any(|w| lower.contains(w))
}

#[cfg(test)]
mod view_tests {
    use super::*;

    /// The run that exposed it: a sign-up form at document y 718 in a 632 px tab, scrolled to the form. The picture is
    /// of the part the tab shows, where the form is, not of the document's top.
    #[test]
    fn a_picture_is_of_what_the_tab_shows_not_the_document_top() {
        let metrics = json!({ "cssVisualViewport": { "pageX": 0.0, "pageY": 520.0, "clientWidth": 1280.0, "clientHeight": 632.0 } });
        let view = view_of(&metrics).unwrap();
        assert_eq!(view, View { x: 0.0, y: 520.0, w: 1280.0, h: 632.0 });
        let clip = clip_of(view);
        assert_eq!(clip["y"], 520.0);
        assert_eq!(clip["height"], 632.0);
        assert_eq!(clip["scale"], 1.0, "one image pixel per CSS pixel, so a point in the picture is where a click lands");
        // A page never scrolled is pictured from its top, as before.
        let top = view_of(&json!({ "cssVisualViewport": { "clientWidth": 800.0, "clientHeight": 600.0 } })).unwrap();
        assert_eq!((top.x, top.y), (0.0, 0.0));
        // A layout with no size is no view: the node falls back to its default size rather than a zero picture.
        assert!(view_of(&json!({ "cssVisualViewport": { "clientWidth": 0.0, "clientHeight": 600.0 } })).is_none());
    }
}

#[cfg(test)]
mod wants_tests {
    /// The walk that exposed it: a shop's check ("check the box to confirm you’re human") read back as a route's
    /// answer and handed over as ok. A results page that mentions none of it does not ask.
    #[test]
    fn a_page_that_says_it_wants_a_person_is_one_that_asks() {
        assert!(super::wants_a_person("We’re noticing unusual browser activity\nCheck the box to confirm you’re human."));
        assert!(!super::wants_a_person("1-48 of over 30,000 results for flask\nSort by: Featured"));
    }

    /// A picture of a page is of a signed-in session. It is kept long enough for the agent that asked to read it, and
    /// the next one taken clears those older than that; nothing else in the folder is touched.
    #[test]
    fn a_picture_of_a_page_is_not_kept_past_its_use() {
        let home = crate::store::scratch_home("shots");
        let shot = std::path::PathBuf::from(super::save_shot("s", b"png").unwrap());
        let shots = shot.parent().unwrap();
        let other = shots.join("notes.txt");
        std::fs::write(&other, "kept").unwrap();
        let now = std::time::SystemTime::now();
        super::forget_old_shots(shots, now + super::SHOT_KEPT / 2);
        assert!(shot.exists(), "a picture still in use was cleared");
        super::forget_old_shots(shots, now + super::SHOT_KEPT * 2);
        assert!(!shot.exists(), "a picture past its use is still there");
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
