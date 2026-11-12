//! A page that asks for a person, as the agent's own eyes and hands: the node shows the page — a picture and what it
//! says — and the agent says what to do, one step at a time. The model is the agent's; nothing here calls one. The
//! page's own answer decides whether it passed, so a step never claims more than the page gave.

/// What the node may do to a page, as the agent asks it to.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// A click at a point, in CSS pixels of the picture.
    Click(f64, f64),
    /// A drag from one point to another: a slider, a puzzle piece.
    Drag((f64, f64), (f64, f64)),
    /// Type into whatever has the focus.
    Type(String),
    /// Press a key by name: `Enter`, `Tab`, `Escape`, `Backspace`.
    Press(String),
    /// Let the page work for a while.
    Wait(u64),
    /// The agent believes it is done: the page is read once more and says so, or doesn't.
    Done,
}

impl Act {
    /// The act an `action` name and its arguments describe, as the agent API takes them: `click` {x,y}, `drag`
    /// {x,y,to_x,to_y}, `type` {text}, `press` {key}, `wait` {ms} or `done`.
    #[allow(clippy::too_many_arguments)]
    pub fn of(action: &str, x: Option<f64>, y: Option<f64>, to_x: Option<f64>, to_y: Option<f64>, text: Option<&str>, key: Option<&str>, ms: Option<u64>) -> Result<Self, String> {
        Ok(match action {
            "click" => Self::Click(x.ok_or("a click names x and y, in CSS pixels of the picture")?, y.ok_or("a click names x and y")?),
            "drag" => Self::Drag(
                (x.ok_or("a drag names x and y")?, y.ok_or("a drag names x and y")?),
                (to_x.ok_or("a drag names to_x and to_y")?, to_y.ok_or("a drag names to_x and to_y")?),
            ),
            "type" => Self::Type(text.ok_or("a type names text")?.to_string()),
            "press" => Self::Press(key.ok_or("a press names key")?.to_string()),
            "wait" => Self::Wait(ms.unwrap_or(1000).min(20_000)),
            "done" => Self::Done,
            other => return Err(format!("the challenge takes look, click, drag, type, press, wait or done, not {other:?}")),
        })
    }

    /// What the step is, for the reply's `said`.
    /// The step as the browse command it amounts to (`click`, `type`…): what the rules an agent's commands cross read
    /// it as. `done` and `wait` only read the page, as a picture does.
    pub fn command(&self) -> &'static str {
        match self {
            Act::Click(..) => "click",
            Act::Drag(..) => "drag",
            Act::Type(_) => "type",
            Act::Press(_) => "press",
            Act::Wait(_) | Act::Done => "screenshot",
        }
    }

    pub fn said(&self) -> String {
        match self {
            Self::Click(x, y) => format!("clicked ({x:.0},{y:.0})"),
            Self::Drag((x, y), (tx, ty)) => format!("dragged ({x:.0},{y:.0}) to ({tx:.0},{ty:.0})"),
            Self::Type(t) => format!("typed {:?}", t.chars().take(60).collect::<String>()),
            Self::Press(k) => format!("pressed {k}"),
            Self::Wait(ms) => format!("waited {ms}ms"),
            Self::Done => "done".into(),
        }
    }
}

/// What the node needs from a browser to show a page and take a step on it.
pub trait Page {
    /// The page as it is now, and the size it is laid out in, in CSS pixels.
    fn shot(&mut self) -> Result<Shot, String>;
    fn click(&mut self, x: f64, y: f64) -> Result<(), String>;
    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Result<(), String>;
    fn type_text(&mut self, text: &str) -> Result<(), String>;
    fn press(&mut self, key: &str) -> Result<(), String>;
    /// What the page is, and whether it still asks for a person.
    fn state(&mut self) -> Result<State, String>;
    fn settle(&mut self, ms: u64);
}

/// A picture of the page, and the viewport it was taken at.
#[derive(Clone, Debug)]
pub struct Shot {
    pub png: Vec<u8>,
    pub w: f64,
    pub h: f64,
}

/// What the page is, as every step reads it.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub url: String,
    pub title: String,
    /// The readable text of the page, cut by the driver to a few thousand characters.
    pub text: String,
    /// Whether the page still asks for an act a script cannot make.
    pub asks_a_person: bool,
}

/// Whether a page asks for a person: a document that is only a script and a check (`page::a_door`), or one that shows
/// a challenge widget — another site's frame, the site's own frame at an address whose path says what it is
/// (`verify::challenge_response`), or a container carrying the widget's public key (`data-sitekey`, the attribute every
/// widget mounts on, whatever its frame does). A property of the page, not a vendor's name.
pub fn asks_a_person(html: &str, at: &url::Url) -> bool {
    if crate::page::a_door(200, html, at) {
        return true;
    }
    let doc = scraper::Html::parse_document(html);
    if scraper::Selector::parse("[data-sitekey]").is_ok_and(|s| doc.select(&s).next().is_some()) {
        return true;
    }
    // Another site's frame is a check's widget on a page that is nothing else. A page that links around its own
    // site is a page of the site, and the frames other sites fill on it are its adverts: read as widgets, every
    // page that carries an advert asked for a person, and a walk that had got through was given up.
    let links_around = scraper::Selector::parse("a[href]").is_ok_and(|a| {
        doc.select(&a)
            .filter_map(|l| l.value().attr("href"))
            .filter(|h| !h.starts_with('#'))
            .filter_map(|h| at.join(h).ok())
            .filter(|to| to.host_str().zip(at.host_str()).is_some_and(|(to, here)| crate::identity::same_site(to, here)) && to.path() != at.path())
            .map(|to| to.path().to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            >= 5
    });
    let Ok(sel) = scraper::Selector::parse("iframe[src], frame[src]") else { return false };
    doc.select(&sel)
        .filter_map(|f| f.value().attr("src"))
        .filter_map(|src| at.join(src).ok())
        .any(|u| {
            let elsewhere = match (u.host_str(), at.host_str()) {
                (Some(to), Some(here)) => !crate::identity::same_site(to, here),
                _ => false,
            };
            (elsewhere && !links_around) || crate::verify::challenge_response(&u, &serde_json::json!({}))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The agent's action names and their arguments, and the ones that name none.
    #[test]
    fn an_action_is_read_from_its_name_and_arguments() {
        assert_eq!(Act::of("click", Some(3.0), Some(4.0), None, None, None, None, None).unwrap(), Act::Click(3.0, 4.0));
        assert_eq!(
            Act::of("drag", Some(1.0), Some(2.0), Some(30.0), Some(40.0), None, None, None).unwrap(),
            Act::Drag((1.0, 2.0), (30.0, 40.0))
        );
        assert_eq!(Act::of("type", None, None, None, None, Some("hello"), None, None).unwrap(), Act::Type("hello".into()));
        assert_eq!(Act::of("press", None, None, None, None, None, Some("Enter"), None).unwrap(), Act::Press("Enter".into()));
        assert_eq!(Act::of("wait", None, None, None, None, None, None, Some(999_999)).unwrap(), Act::Wait(20_000));
        assert_eq!(Act::of("done", None, None, None, None, None, None, None).unwrap(), Act::Done);
        assert!(Act::of("click", Some(1.0), None, None, None, None, None, None).is_err());
        assert!(Act::of("teleport", None, None, None, None, None, None, None).is_err());
    }

    /// A page that is only a script and a check asks for a person; so does one that frames another site; a page with a
    /// form and links does not.
    #[test]
    fn a_page_that_asks_for_a_person_is_read_from_the_page() {
        let at = url::Url::parse("https://site.example/").unwrap();
        assert!(asks_a_person("<html><head><title>One moment</title><script src=/c.js></script></head><body>Checking</body></html>", &at));
        assert!(asks_a_person("<html><body><iframe src=\"https://widget.example/frame\"></iframe></body></html>", &at));
        // A widget the site serves itself still asks when its own address says what it is, and so does one whose frame
        // lives out of reach (a closed shadow root): its container carries the widget's public key.
        assert!(asks_a_person("<html><body><iframe src=\"/recaptcha/api2/anchor\"></iframe></body></html>", &at));
        assert!(asks_a_person("<html><body><div class=\"cf-turnstile\" data-sitekey=\"1x000\"></div></body></html>", &at));
        assert!(!asks_a_person("<html><body><iframe src=\"/embed/player\"></iframe><p>Welcome</p></body></html>", &at));
        // A page of the site with an advert in another site's frame asks nobody: it links around its own site.
        let links: String = (0..8).map(|n| format!("<a href=\"/topic/{n}\">Topic {n}</a>")).collect();
        assert!(!asks_a_person(&format!("<html><body><nav>{links}</nav><h1>Results</h1><iframe src=\"https://ads.example/slot\"></iframe></body></html>"), &at));
        assert!(!asks_a_person(
            "<html><body><form><input name=q></form><a href=/about>About</a><p>Welcome to the site</p></body></html>",
            &at
        ));
    }
}
