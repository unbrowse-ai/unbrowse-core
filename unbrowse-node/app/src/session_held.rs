//! What the node holds as a site's session is never said to an agent (SECURITY.md, "The site's session never reaches
//! an agent"). An agent key lets an agent act on a site the owner is signed in to; it never lets it carry the session
//! away. Every answer an agent gets, over HTTP or MCP, crosses [`Held::value`] in `api::run_primitive`, so a page the
//! agent reads, a script it runs, a walk's list of calls, a route's answer and an error all say `{session}` where a
//! value the node holds as a session stood.
//!
//! What counts, read when the answer is made:
//! - every value in every jar the node keeps (`jars/`): the cookies, the header tokens, the storage values the
//!   learner marked as the session's (`graph::session_headers`, `graph::session_storage`), the cookies an import left in
//!   the jar alone, and every value of the page storage kept beside a jar (`.json.storage`), marked or not;
//! - every cookie the cookie store of each running site browser holds, HttpOnly or not, for any domain
//!   (`browse::session_cookies`): a superset of the site's own registrable domain;
//! - a cookie, or a value in HTTP's own credential fields, a route carries as a fixed value;
//! - what each walk's capture held in a session's own places ([`note_trace`]): its cookies, its credential fields, and
//!   a token-shaped value in any other header; kept in memory, since a walk's browser may have closed before its
//!   answer goes out;
//! - what a walk was handed and sent back in any other place (`provenance::session_values`: a value an answer of the
//!   walk delivered that a later request sent, in an address, a header or a body), until the site says it again
//!   ([`said_again`]). That reading is the learner's, and it says how a value is made again, not whose it is: a path,
//!   a file name, a scheme and a build number are handed back by every page that loads its own parts, as a login
//!   answer's token is. What tells them apart is the site itself: the node's own call, made again from the root with no
//!   browser, is a separate request, and a value its answer says again is what the site says each time it is asked,
//!   never what it handed one walk to hold. An answer the browser gave is read the same way against a plain request
//!   of the page it came from, with no session at all ([`ask_again`]). A value no such answer says (a token made for the walk, a nonce of one
//!   load) stays held. A value in a session's own place stays held whatever any answer says.
//!
//! A value is masked whole however it is written (`trace::written_forms`, the one list of it: as itself, percent- or
//! form-encoded, as JSON or markup escapes it, as base64). A flag or a value shorter than [`SHORTEST`] carries nothing that signs anyone in
//! and would turn up everywhere, so it is left alone, and so is a short value of plain words, a site's setting
//! ([`a_setting`]: `theme=dark`, `LANGUAGE=en-us`); any other shorter than [`ANYWHERE`] is matched only as a whole word,
//! so a short id doesn't take a piece out of a longer word.
//!
//! The mask is kept in layers ([`layered`]): a finder for every form of every value is its whole cost, so a value is
//! built when the node comes to hold it, beside what was built before, and an answer is read by each layer in turn.
//! What is masked is what is held when the answer is made, whichever layers hold it.

use std::sync::Mutex;

use aho_corasick::{AhoCorasick, MatchKind};
use serde_json::Value;

use crate::sync::Locked;

/// A session value shorter than this is left alone: too common a string to hide everywhere a page says it, and too
/// short to sign anyone in. The same floor the vault's passwords have (`browse::KNOWN_SHORTEST`).
pub(crate) const SHORTEST: usize = 4;
/// A session value at least this long is masked wherever it stands, inside a longer word too; a shorter one only where
/// it stands whole.
pub(crate) const ANYWHERE: usize = unbrowse_learn::trace::WRITTEN_ANYWHERE;
/// What an agent reads where a session value stood.
pub(crate) const SAID: &str = "{session}";

/// The most values [`note_trace`] keeps; the oldest go first.
const NOTED_MOST: usize = 4096;
/// Session values the walks' captures held in a session's own places (a cookie, a credential field, a token-shaped
/// header), the newest last.
static NOTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// What the walks were handed and sent back in any other place, the newest last: held until the site says it again
/// ([`said_again`]).
static HANDED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The most values [`said_again`] remembers the site saying again; the oldest go first.
const SAID_AGAIN_MOST: usize = 16384;
/// What the node's own calls were told again, the newest last: a later walk handed one of these holds nothing by it.
static SAID_AGAIN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The pages each value in [`HANDED`] was handed by: the addresses of the documents its walk read with a GET, which
/// the node may ask again itself ([`ask_again`]).
static HANDED_BY: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());
/// The pages [`ask_again`] has asked, the newest last, at most [`NOTED_MOST`]: each is asked once.
static ASKED_AGAIN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The most pages one answer has [`ask_again`] ask.
const ASK_AGAIN_MOST: usize = 2;
/// How long [`ask_again`] waits for one page.
const ASK_AGAIN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// The layers [`said_again`] last read an answer with: the finders of what was handed back then.
static HANDED_KEPT: Mutex<Vec<std::sync::Arc<Layer>>> = Mutex::new(Vec::new());

/// Whether a short value is a site's setting rather than a credential: under [`ANYWHERE`] characters, and plain words
/// only, joined by `-` or `_` (`en-us`, `en_US`, `none`, `dark`), as `provenance::a_plain_word` reads a word: letters
/// written as a word is, no digits, no case at random. A jar holds a site's settings beside its session (a language
/// cookie, a consent state, a stored `none`), and masking those took the same words out of the site's own answers
/// (`/hc/en-us/articles`, an event's status `none`), while a word that short signs no one in. A token or an id, short
/// or not, has digits or random case and is still masked.
fn a_setting(v: &str) -> bool {
    v.chars().count() < ANYWHERE && v.split(['-', '_']).all(unbrowse_learn::provenance::a_plain_word)
}

/// Whether a value is a dotted name or number a site shows every visitor: two or more labels joined by `.`, each label
/// plain words (`provenance::a_plain_word`) or numbers of at most four digits, joined by `-` (`pypi.org`,
/// `registry.npmjs.org`, `1.54.0`, `19.0.0-rc.1`, `2026.11.18`). A host name or a version number is what a site
/// publishes, and a page sends it back (in an address, or a report of the page), so a walk's capture reads it as a value
/// handed back; masking it took the site's own name and every version number out of its answers (UNB-212). No such
/// value signs anyone in: a token has letters and digits mixed in one label, letters in random case (a JWT's parts,
/// `GA1.1.…`), or a long number (an id, a time), and is still masked.
fn a_dotted_name(v: &str) -> bool {
    let part = |p: &str| (1..=4).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) || unbrowse_learn::provenance::a_plain_word(p);
    let labels: Vec<&str> = v.split('.').collect();
    labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.split('-').all(part))
}

/// The most layers the mask is kept in ([`layered`]): each is read once for every text of an answer.
const LAYERS_MOST: usize = 12;
/// A build of at least twice this many values is split, each part built on a thread of its own ([`Layer::several`]).
const LAYER_APART: usize = 256;
/// The most parts one build is split into.
const PARTS_MOST: usize = 4;

/// The forms of some values, ready to find in text, with the value each form is of.
struct Finder {
    ac: AhoCorasick,
    /// For each form, in the finder's order, which of the layer's values it is a form of.
    of: Vec<u32>,
}

impl Finder {
    /// A finder of `forms`, each with the value it is of; none for no forms. Every match is reported
    /// (`MatchKind::Standard`), so a form of a value no longer held is passed over and a shorter form of one still held,
    /// at the same place, is still found ([`Held::stands`]).
    fn of(forms: Vec<(String, u32)>) -> Result<Option<Finder>, String> {
        if forms.is_empty() {
            return Ok(None);
        }
        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(forms.iter().map(|(f, _)| f.as_str()))
            .map_err(|e| format!("the node couldn't build the mask for the sessions it holds ({e}), so it can't keep them out of this answer"))?;
        Ok(Some(Finder { ac, of: forms.into_iter().map(|(_, of)| of).collect() }))
    }
}

/// One part of the mask: the finders of some of the values the node held when it was built. Building a finder for
/// every form of every value is the mask's whole cost (a value is read in up to `trace::WRITTEN_FORMS_MOST` forms), so
/// it is paid once per value: a layer is kept while most of what it was built for is still held, and what the node
/// comes to hold later is built beside it ([`layered`]).
struct Layer {
    /// The values it was built for, in order: those it leaves alone (a flag, a setting, a short one) too, so each
    /// value is read once.
    values: Vec<String>,
    /// The forms masked wherever they stand.
    anywhere: Option<Finder>,
    /// The forms masked only where they stand whole.
    whole: Option<Finder>,
}

impl Layer {
    /// The values, each in every form a page may say it, short ones and flags left out. An error when a finder can't
    /// be built: a mask that isn't there can't be used as one, so the answer isn't given.
    fn of(mut values: Vec<String>) -> Result<Layer, String> {
        values.sort_unstable();
        values.dedup();
        let (mut anywhere, mut whole): (Vec<(String, u32)>, Vec<(String, u32)>) = (Vec::new(), Vec::new());
        for (i, v) in values.iter().enumerate() {
            if v.trim().is_empty() || unbrowse_learn::slots::bound_by_key(v) || v.chars().count() < SHORTEST || a_setting(v) || a_dotted_name(v) {
                continue;
            }
            let long = v.chars().count() >= ANYWHERE;
            // The forms alone (`trace::written_forms`): a reader of one value (`trace::Written`) builds two finders of
            // its own for them, which nothing here reads.
            for (f, within) in unbrowse_learn::trace::written_forms(v) {
                if f.chars().count() >= SHORTEST {
                    let to = if long || within { &mut anywhere } else { &mut whole };
                    to.push((f, i as u32));
                }
            }
        }
        Ok(Layer { anywhere: Finder::of(anywhere)?, whole: Finder::of(whole)?, values })
    }

    /// Layers that hold `values` between them: one, or, for a build long enough to be worth it (a node's first
    /// answer, with everything it holds to read), up to [`PARTS_MOST`] of about the same size, built side by side.
    fn several(values: Vec<String>) -> Result<Vec<std::sync::Arc<Layer>>, String> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let parts = Layer::parts(values.len(), threads);
        Layer::apart(values, parts)
    }

    /// How many parts a build of `values` values is split into on a machine of `threads` threads: one under twice
    /// [`LAYER_APART`], then one per [`LAYER_APART`], never more than the threads or [`PARTS_MOST`].
    fn parts(values: usize, threads: usize) -> usize {
        (values / LAYER_APART).clamp(1, threads.clamp(1, PARTS_MOST))
    }

    /// `values` as `parts` layers, each built on a thread of its own.
    fn apart(values: Vec<String>, parts: usize) -> Result<Vec<std::sync::Arc<Layer>>, String> {
        if parts <= 1 {
            return Ok(vec![std::sync::Arc::new(Layer::of(values)?)]);
        }
        // Dealt out in turn: the values are in order, and a run of long ones (a page's stored state) would otherwise
        // fall to one part.
        let mut dealt: Vec<Vec<String>> = vec![Vec::new(); parts];
        for (i, v) in values.into_iter().enumerate() {
            dealt[i % parts].push(v);
        }
        std::thread::scope(|s| {
            let built: Vec<_> = dealt.into_iter().map(|part| s.spawn(move || Layer::of(part))).collect();
            built
                .into_iter()
                .map(|b| b.join().unwrap_or_else(|_| Err("the node couldn't build the mask for the sessions it holds, so it can't keep them out of this answer".to_string())).map(std::sync::Arc::new))
                .collect()
        })
    }

    /// Whether it was built for `value`.
    fn has(&self, value: &str) -> bool {
        self.values.binary_search_by(|v| v.as_str().cmp(value)).is_ok()
    }
}

/// The layers that mask `values` (in order, each once), made from the layers `kept` from the last answer: what the
/// node holds changes a little at a time (a walk's new cookies, a jar written again), and a finder for all of it,
/// built again on every change, held each learn's reply for as long as the build took (UNB-263: 50 s of a 70 s first
/// answer, on a node holding 3,400 values). So only what changed is built:
/// - a layer most of whose values are still held is kept as it is (a value of it no longer held is passed over when
///   an answer is read, [`Held::stands`]);
/// - a layer under half held is given up, and what it still holds is built again with what is new;
/// - what no layer has is built as a new layer, which first takes in every layer no more than twice its size, and
///   the smallest while there are more than [`LAYERS_MOST`]: layers stay few and of sizes apart, so a value is built
///   again only a few times however long the node runs.
fn layered(kept: &[std::sync::Arc<Layer>], values: &[String]) -> Result<Vec<std::sync::Arc<Layer>>, String> {
    let held = |v: &&String| values.binary_search(v).is_ok();
    let mut again: Vec<String> = Vec::new();
    // Each layer with how many of its values are still held, the fullest first.
    let mut layers: Vec<(usize, std::sync::Arc<Layer>)> = Vec::new();
    for layer in kept {
        let still = layer.values.iter().filter(held).count();
        if still > 0 && still * 2 >= layer.values.len() {
            layers.push((still, layer.clone()));
        } else {
            again.extend(layer.values.iter().filter(held).cloned());
        }
    }
    again.extend(values.iter().filter(|v| !layers.iter().any(|(_, l)| l.has(v))).cloned());
    again.sort_unstable();
    again.dedup();
    if again.is_empty() {
        return Ok(layers.into_iter().map(|(_, l)| l).collect());
    }
    layers.sort_by_key(|(still, _)| std::cmp::Reverse(*still));
    while let Some((still, _)) = layers.last() {
        if *still > again.len() * 2 && layers.len() < LAYERS_MOST {
            break;
        }
        let (_, layer) = layers.pop().expect("there is a last one");
        again.extend(layer.values.iter().filter(held).cloned());
        again.sort_unstable();
        again.dedup();
    }
    let mut out: Vec<std::sync::Arc<Layer>> = layers.into_iter().map(|(_, l)| l).collect();
    out.extend(Layer::several(again)?);
    Ok(out)
}

/// The session values the node holds now, ready to mask an answer with: the layers that hold them between them, and
/// for each, which of its values are still held (none said: all of them).
pub(crate) struct Held {
    layers: Vec<(std::sync::Arc<Layer>, Option<Vec<bool>>)>,
}

impl Held {
    /// The values, each in every form a page may say it, short ones and flags left out. An error when the finder can't
    /// be built: a mask that isn't there can't be used as one, so the answer isn't given. One finder of all of them:
    /// what a test holds a layered mask against.
    #[cfg(test)]
    pub(crate) fn of(values: impl IntoIterator<Item = String>) -> Result<Held, String> {
        Ok(Held { layers: vec![(std::sync::Arc::new(Layer::of(values.into_iter().collect())?), None)] })
    }

    /// `layers` as the mask of `values` (in order): a value a layer was built for and the node no longer holds is not
    /// masked by it.
    fn over(layers: Vec<std::sync::Arc<Layer>>, values: &[String]) -> Held {
        let layers = layers
            .into_iter()
            .map(|layer| {
                let still: Vec<bool> = layer.values.iter().map(|v| values.binary_search(v).is_ok()).collect();
                let all = still.iter().all(|s| *s);
                (layer, (!all).then_some(still))
            })
            .collect();
        Held { layers }
    }

    /// Where a value still held stands in `text`, by one finder of each layer (`pick`), where `counts` lets it: the
    /// longest at each place, then left to right without overlap, as one finder of every form would read it.
    fn stands<'a>(&'a self, text: &str, pick: impl Fn(&'a Layer) -> Option<&'a Finder>, counts: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
        let mut hits: Vec<(usize, usize)> = Vec::new();
        for (layer, still) in &self.layers {
            // Nothing is listed for a text that holds none: an answer of a page's state is tens of thousands of texts.
            let Some(finder) = pick(layer).filter(|f| f.ac.is_match(text)) else { continue };
            hits.extend(
                finder
                    .ac
                    .find_overlapping_iter(text)
                    .filter(|m| still.as_ref().is_none_or(|still| still[finder.of[m.pattern().as_usize()] as usize]))
                    .map(|m| (m.start(), m.end()))
                    .filter(|(s, e)| counts(*s, *e)),
            );
        }
        hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut last = 0;
        hits.retain(|(s, e)| {
            let stands = *s >= last;
            if stands {
                last = *e;
            }
            stands
        });
        hits
    }

    /// `text` with each of `hits` (in order, apart) said as [`SAID`].
    fn said(text: &str, hits: &[(usize, usize)]) -> String {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (s, e) in hits {
            out.push_str(&text[last..*s]);
            out.push_str(SAID);
            last = *e;
        }
        out.push_str(&text[last..]);
        out
    }

    /// `text` with every session value said as [`SAID`].
    pub(crate) fn text(&self, text: &str) -> String {
        // A long value, or a form that sits inside longer text by nature, wherever it stands; then, in what that
        // left, a short one where it stands whole. The text is copied only where something is found.
        let anywhere = self.stands(text, |l| l.anywhere.as_ref(), |_, _| true);
        let out = if anywhere.is_empty() { std::borrow::Cow::Borrowed(text) } else { std::borrow::Cow::Owned(Held::said(text, &anywhere)) };
        let alnum_at = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let whole = self.stands(&out, |l| l.whole.as_ref(), |s, e| !alnum_at(out[..s].chars().next_back()) && !alnum_at(out[e..].chars().next()));
        if whole.is_empty() {
            return out.into_owned();
        }
        Held::said(&out, &whole)
    }

    /// The values still held that stand in `v`, in any string of it, a key too: each as the mask would find it (a long
    /// one, or a form that sits inside longer text, anywhere; a short one where it stands whole).
    fn standing(&self, v: &Value, found: &mut std::collections::BTreeSet<String>) {
        match v {
            Value::String(s) => self.standing_in(s, found),
            Value::Array(items) => items.iter().for_each(|i| self.standing(i, found)),
            Value::Object(m) => m.iter().for_each(|(k, i)| {
                self.standing_in(k, found);
                self.standing(i, found);
            }),
            _ => {}
        }
    }

    /// [`Held::standing`], of one text.
    fn standing_in(&self, text: &str, found: &mut std::collections::BTreeSet<String>) {
        let alnum_at = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        for (layer, still) in &self.layers {
            for (finder, whole) in [(layer.anywhere.as_ref(), false), (layer.whole.as_ref(), true)] {
                let Some(finder) = finder.filter(|f| f.ac.is_match(text)) else { continue };
                for m in finder.ac.find_overlapping_iter(text) {
                    let of = finder.of[m.pattern().as_usize()] as usize;
                    let held = still.as_ref().is_none_or(|still| still[of]);
                    let stands = !whole || (!alnum_at(text[..m.start()].chars().next_back()) && !alnum_at(text[m.end()..].chars().next()));
                    if held && stands {
                        found.insert(layer.values[of].clone());
                    }
                }
            }
        }
    }

    /// `v` with every string in it, keys too, said through [`Held::text`].
    pub(crate) fn value(&self, v: Value) -> Value {
        if self.layers.iter().all(|(l, _)| l.anywhere.is_none() && l.whole.is_none()) {
            return v;
        }
        match v {
            Value::String(s) => Value::String(self.text(&s)),
            Value::Array(items) => Value::Array(items.into_iter().map(|i| self.value(i)).collect()),
            Value::Object(m) => Value::Object(m.into_iter().map(|(k, i)| (self.text(&k), self.value(i))).collect()),
            other => other,
        }
    }
}

/// The session values the node holds now ([`Held`]). Fails closed: a running browser whose cookies can't be read
/// can't be hidden, so the answer isn't given.
pub(crate) fn read() -> Result<std::sync::Arc<Held>, String> {
    let mut values = jar_values()?;
    values.extend(route_values());
    values.extend(NOTED.locked().iter().cloned());
    values.extend(HANDED.locked().iter().cloned());
    values.extend(crate::browse::session_cookies()?);
    values.sort_unstable();
    values.dedup();
    // The layers of the last answer mask what they were built for; only what the node has come to hold since is
    // built ([`layered`]). One answer builds at a time: the next finds the layers this one made.
    let mut kept = KEPT.locked();
    let layers = layered(&kept, &values)?;
    *kept = layers.clone();
    Ok(std::sync::Arc::new(Held::over(layers, &values)))
}

/// The layers [`read`] masked the last answer with.
static KEPT: Mutex<Vec<std::sync::Arc<Layer>>> = Mutex::new(Vec::new());

/// Every value of every jar the node keeps: `<name>.json` (name to value), `<name>.json.only` (name to a value and
/// how long it lasts) and `<name>.json.storage` (the page's storage). The jar's other files say where and how a cookie
/// goes, never a value. No jar folder, or no such file, is nothing held. A folder or a file that is there and can't be
/// read, isn't JSON, or was written by a newer build is an error: what it holds can't be hidden, so the answer isn't
/// given. A file of the right name whose JSON isn't a jar's shape (a stale file of another kind left in the folder) is
/// no jar: nothing this build sends as a session comes from it, and it is passed over.
fn jar_values() -> Result<Vec<String>, String> {
    use serde_json::Value;
    let unread = |what: &str, e: String| format!("the node couldn't read {what} ({e}), so it can't keep the session it holds out of this answer");
    let dir = match std::fs::read_dir(crate::store::jars_dir()) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unread("its session jars", e.to_string())),
    };
    let texts = |v: Option<&Value>| -> Option<Vec<String>> { v?.as_object()?.values().map(|x| x.as_str().map(String::from)).collect() };
    let mut out = Vec::new();
    for e in dir {
        let path = e.map_err(|e| unread("its session jars", e.to_string()))?.path();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let kind = [".json", ".json.only", ".json.storage"].into_iter().find(|k| name.ends_with(k));
        let Some(kind) = kind else { continue };
        let v: Option<Value> = unbrowse_files::JAR.read_at(&path).map_err(|e| unread(&format!("the jar {name}"), e.message(&path)))?;
        let Some(v) = v else { continue };
        let found = match kind {
            ".json" => texts(Some(&v)),
            ".json.only" => v.as_object().and_then(|m| m.values().map(|o| o.get("value").and_then(Value::as_str).map(String::from)).collect()),
            // What the page kept in its storage when the session was minted, marked as the session's or not: a token a
            // page keeps in `localStorage` is held there, whatever the learner made of it.
            _ => match (texts(v.get("local")), texts(v.get("session"))) {
                (Some(mut l), Some(s)) => {
                    l.extend(s);
                    Some(l)
                }
                (Some(l), None) if v.get("session").is_none() => Some(l),
                (None, Some(s)) if v.get("local").is_none() => Some(s),
                _ => None,
            },
        };
        out.extend(found.unwrap_or_default());
    }
    Ok(out)
}

/// What the routes this node keeps carry as a fixed session value: a cookie, or a value in HTTP's own credential
/// fields (`recipe::credential_field`).
fn route_values() -> Vec<String> {
    use unbrowse_learn::slots::Loc;
    use unbrowse_learn::Class;
    crate::store::load_routes()
        .into_iter()
        .flat_map(|r| r.graph.steps.into_iter().flat_map(|s| s.fields))
        .filter_map(|f| match (&f.loc, f.class) {
            (loc, Class::Constant { value, .. } | Class::Unconfirmed { value }) if matches!(loc, Loc::Cookie(_)) || crate::recipe::credential_field(loc) => Some(value),
            _ => None,
        })
        .collect()
}

/// Notes what a walk's capture held as the session, for [`read`]. What sat in a session's own place is held
/// ([`note`]): each cookie the walk's browser sent or was set, what sat in HTTP's credential fields (the token alone
/// too, after its scheme), and a token-shaped value of any other request header but HTTP's representation fields
/// (`recipe::session_shaped`). What the walk was handed and sent back anywhere else, by the learner's own reading
/// (`provenance::session_values`: a value an answer delivered that a later request sent), is held until the site says
/// it again ([`handed`], [`said_again`]).
pub(crate) fn note_trace(trace: &unbrowse_learn::Trace) {
    let mut own: Vec<String> = Vec::new();
    for ex in &trace.exchanges {
        own.extend(ex.cookies().into_iter().map(|(_, v)| v.trim().to_string()));
        for (k, v) in &ex.response_headers {
            if k.eq_ignore_ascii_case("set-cookie") {
                own.extend(v.lines().filter_map(|line| line.split(';').next()?.split_once('=').map(|(_, v)| v.trim().to_string())));
            }
        }
        // What sat in a header no answer explains: HTTP's credential fields, and a token-shaped value elsewhere.
        for (k, v) in &ex.request_headers {
            if crate::recipe::credential_field(&unbrowse_learn::slots::Loc::Header(k.to_ascii_lowercase())) {
                own.push(v.trim().to_string());
                own.extend(v.trim().split_once(' ').map(|(_, t)| t.trim().to_string()));
            } else if !k.eq_ignore_ascii_case("cookie") && crate::recipe::session_shaped(k, v) {
                own.push(v.trim().to_string());
            }
        }
    }
    // The learner's reading of the walk: its cookies again, and every value an answer delivered that a later request
    // sent back, in any position. A cookie's value is the session's by its place; the rest was handed back.
    let back: Vec<String> = unbrowse_learn::provenance::session_values(trace).into_iter().filter(|v| !own.contains(v)).collect();
    // The pages the walk read: what handed its values to it, and what the node can ask again itself.
    let mut pages: Vec<String> = Vec::new();
    for ex in trace.exchanges.iter().filter(|e| e.is_main_document() && e.method == "GET" && (200..300).contains(&e.status) && matches!(e.url.scheme(), "http" | "https")) {
        if !pages.iter().any(|p| p == ex.url.as_str()) {
            pages.push(ex.url.to_string());
        }
    }
    note(own);
    handed_by(back, &pages);
}

/// Whether the mask would leave `v` alone whoever held it: nothing to keep.
fn kept_by_none(v: &str) -> bool {
    unbrowse_learn::slots::bound_by_key(v) || v.chars().count() < SHORTEST
}

/// Keeps `values` for [`read`], the newest last, at most [`NOTED_MOST`]: what sat in a session's own place.
pub(crate) fn note(values: impl IntoIterator<Item = String>) {
    let mut noted = NOTED.locked();
    for v in values {
        if kept_by_none(&v) {
            continue;
        }
        noted.retain(|n| *n != v);
        noted.push(v);
    }
    let over = noted.len().saturating_sub(NOTED_MOST);
    noted.drain(..over);
}

/// Keeps `values` for [`read`] until the site says them again ([`said_again`]), the newest last, at most
/// [`NOTED_MOST`]: what a walk was handed and sent back outside a session's own places. One the site already said
/// again to the node's own call is what it says each time it is asked, and is not kept.
#[cfg(test)]
pub(crate) fn handed(values: impl IntoIterator<Item = String>) {
    handed_by(values, &[]);
}

/// [`handed`]'s keeping, with the `pages` whose walk handed the values: the documents it read with a GET.
fn handed_by(values: impl IntoIterator<Item = String>, pages: &[String]) {
    let again = SAID_AGAIN.locked();
    let mut handed = HANDED.locked();
    let mut by = HANDED_BY.locked();
    for v in values {
        if kept_by_none(&v) || again.contains(&v) {
            continue;
        }
        handed.retain(|n| *n != v);
        handed.push(v.clone());
        if !pages.is_empty() {
            match by.iter_mut().find(|(held, _)| *held == v) {
                Some((_, at)) => at.extend(pages.iter().filter(|p| !at.contains(p)).cloned().collect::<Vec<_>>()),
                None => by.push((v, pages.to_vec())),
            }
        }
    }
    let over = handed.len().saturating_sub(NOTED_MOST);
    handed.drain(..over);
    by.retain(|(v, _)| handed.contains(v));
}

/// What a walk was handed and sent back ([`handed`]) that stands in `answer`, found as the mask would find it, in
/// every form it is written. Nothing where the finders can't be built: everything handed back then stays held.
fn handed_in(answer: &Value) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    let mut values: Vec<String> = HANDED.locked().clone();
    if values.is_empty() {
        return found;
    }
    values.sort_unstable();
    values.dedup();
    let mut kept = HANDED_KEPT.locked();
    let Ok(layers) = layered(&kept, &values) else { return found };
    *kept = layers.clone();
    Held::over(layers, &values).standing(answer, &mut found);
    found
}

/// Whether `answer` says a value a walk was handed and sent back that no call of the node's own has been told again
/// yet: the mask would take it out, and the site's next answer to the node may say it is the page's own.
pub(crate) fn says_handed(answer: &Value) -> bool {
    !handed_in(answer).is_empty()
}

/// Before `answer` goes to an agent: where it says what a walk was handed and sent back ([`says_handed`]), the node
/// asks the pages that walk read once more itself, plainly, over its own transport with no browser, no cookie and
/// nothing of the walk's (as `learn::learn_plain` asks a page before it is ever walked), and what such an answer says
/// again is no longer held ([`said_again`]). An answer the browser gave (a page read, a snapshot, a walk's list of
/// calls) is the walk's own session speaking and tells nothing by itself; the plain request is one apart from it, from
/// a visitor with no session at all, so a page a sign-in keeps answers it with its door and everything it handed the
/// walk stays held. Each page is asked once, at most [`ASK_AGAIN_MOST`] for one answer, each within
/// [`ASK_AGAIN_WAIT`]; a page that doesn't answer, or a host the owner excluded, releases nothing.
pub(crate) fn ask_again(answer: &Value) {
    let found = handed_in(answer);
    if found.is_empty() {
        return;
    }
    let pages: Vec<String> = {
        let by = HANDED_BY.locked();
        let mut asked = ASKED_AGAIN.locked();
        let mut pages: Vec<String> = Vec::new();
        // The newest page first: the one the answer in hand most likely reads.
        for page in by.iter().filter(|(v, _)| found.contains(v)).flat_map(|(_, at)| at.iter().rev()) {
            if pages.len() < ASK_AGAIN_MOST && !asked.contains(page) && !pages.contains(page) {
                pages.push(page.clone());
            }
        }
        asked.extend(pages.iter().cloned());
        let over = asked.len().saturating_sub(NOTED_MOST);
        asked.drain(..over);
        pages
    };
    for page in pages {
        if let Some(body) = asked_plainly(&page) {
            said_again(&Value::String(body));
        }
    }
}

/// What `page` answers a plain GET over the node's own transport, with nothing of any session: none for an address
/// that isn't a site's, a host the owner excluded, a request that fails or runs past [`ASK_AGAIN_WAIT`], or an answer
/// that isn't a 2xx.
fn asked_plainly(page: &str) -> Option<String> {
    let url = url::Url::parse(page).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let host = url.host_str()?;
    if crate::store::load_settings().excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)) {
        return None;
    }
    let mut transport = unbrowse_learn::http::ChromeFetch::new().ok()?;
    transport.until(Some(std::time::Instant::now() + ASK_AGAIN_WAIT));
    let req = unbrowse_learn::replay::Request { method: "GET".into(), url, exchange: 0, headers: Vec::new(), body: None };
    let got = unbrowse_learn::replay::Fetch::fetch(&mut transport, &req).ok()?;
    (200..300).contains(&got.status).then(|| got.response_body.unwrap_or_default())
}

/// Reads `answer`, what a site answered the node's own call with no browser, for what a walk was handed and sent back
/// ([`handed`]): a value it says again is no longer held as a session's. The call is a request apart from every walk,
/// made again from the route's root, so what its answer says is what the site says each time it is asked (a path, a
/// file name, a scheme, the site's own name), and what a walk alone was handed (a token made for it, a nonce of one
/// page load) is not in it. What sits in a session's own place (a cookie, a credential field, a jar) is not read here
/// and stays held whatever the answer says: a site that says a visitor's cookie back in its page says it on every call.
///
/// Never called with an answer the browser gave: that is the walk's own session speaking, not a request apart.
pub(crate) fn said_again(answer: &Value) {
    let found = handed_in(answer);
    if found.is_empty() {
        return;
    }
    HANDED.locked().retain(|v| !found.contains(v));
    HANDED_BY.locked().retain(|(v, _)| !found.contains(v));
    let mut again = SAID_AGAIN.locked();
    again.retain(|a| !found.contains(a));
    again.extend(found);
    let over = again.len().saturating_sub(SAID_AGAIN_MOST);
    again.drain(..over);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A jar holds a site's settings beside its session: a short value of plain words (a language, a state, a theme)
    /// signs no one in, and masking it took the same words out of the site's own answers. A short token, with digits or
    /// random case, is still masked; so is a word as long as a token could be.
    #[test]
    fn a_sites_setting_is_left_in_its_answers() {
        let held = Held::of(["en-us", "none", "en_US", "dark", "plno0t", "qZxWvK", "Authenticated"].map(String::from)).unwrap();
        assert_eq!(
            held.text("/hc/en-us/articles, status none, locale en_US, theme dark"),
            "/hc/en-us/articles, status none, locale en_US, theme dark"
        );
        assert_eq!(held.text("id plno0t, k qZxWvK"), "id {session}, k {session}", "a short token is still masked");
        assert_eq!(held.text("state Authenticated"), "state {session}", "a word as long as a token is still masked");
        assert!(a_setting("en-us") && a_setting("NONE") && !a_setting("v14iv") && !a_setting("en--") && !a_setting("aBcD"));
    }

    /// A long value goes wherever it stands and however it is written; a short one only as a whole word; a flag and
    /// a value under four characters stay, since they sign no one in and stand in every page.
    /// A site's own host name and its version numbers, which a walk's capture reads as handed back (a page sends them
    /// in an address or a report of itself), stay in its answers; a token written with dots is still the session's
    /// (UNB-212: crates.io's `"default_version": "{session}"`, a PyPI route's site said as `{session}`).
    #[test]
    fn a_host_name_or_a_version_is_left_in_its_answers() {
        let public = ["pypi.org", "registry.npmjs.org", "www.npmjs.com", "1.54.0", "19.2.1", "19.0.0-rc.1", "2026.11.18"];
        let tokens = [
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            "GA1.1.1234567890.1795091264",
            "1234567890.1795091264",
            "s3cr3t.t0ken.v4lue",
            "aB9xQ.zZ7kP",
        ];
        let held = Held::of(public.iter().chain(&tokens).map(|v| v.to_string())).unwrap();
        for v in public {
            let said = format!(r#"{{"site":"{v}","default_version":"{v}"}}"#);
            assert_eq!(held.text(&said), said, "{v} is the site's, not the session's");
        }
        for t in tokens {
            assert_eq!(held.text(&format!("x {t} y")), "x {session} y", "{t} is still the session's");
        }
    }

    #[test]
    fn a_session_value_is_said_as_the_session_however_it_is_written() {
        let held = Held::of(["Zq9xSessionToken77".to_string(), "k9ZpQ".to_string(), "true".to_string(), "en".to_string()]).unwrap();
        assert_eq!(held.text("sid=Zq9xSessionToken77; x"), "sid={session}; x");
        assert_eq!(held.text("abcZq9xSessionToken77def"), "abc{session}def", "a long one inside a longer word too");
        assert_eq!(held.text("t=Zq9xSessionToken77%3D"), "t={session}%3D");
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode("Zq9xSessionToken77");
        assert_eq!(held.text(&format!("blob {b64} end")), "blob {session} end", "as base64");
        assert_eq!(held.text("sid k9ZpQ, k9ZpQx"), "sid {session}, k9ZpQx", "a short one only whole");
        assert_eq!(held.text("true en"), "true en", "a flag and a two-letter value stay");
        let v = held.value(serde_json::json!({ "Zq9xSessionToken77": ["k9ZpQ", 1, { "a": "x Zq9xSessionToken77" }] }));
        assert_eq!(v, serde_json::json!({ "{session}": ["{session}", 1, { "a": "x {session}" }] }));
    }

    /// Session values as a site hands them out: tokens no rule leaves alone, each its own.
    fn tokens(from: usize, to: usize) -> Vec<String> {
        let mut all: Vec<String> = (from..to).map(|i| format!("tk{i:04}Zq9x{:08x}Vw", (i as u32).wrapping_mul(2_654_435_761))).collect();
        all.sort_unstable();
        all
    }

    fn sorted(mut values: Vec<String>) -> Vec<String> {
        values.sort_unstable();
        values.dedup();
        values
    }

    /// UNB-263: a learn's reply was held for as long as a finder of everything the node holds took to build (50 s of
    /// a 70 s answer), since any change to what it holds (a walk's cookies) built all of it again. What the node
    /// comes to hold is built beside what it had: the layers of the last answer are the same ones, and the new layer
    /// was built for the new values alone.
    #[test]
    fn only_what_the_node_came_to_hold_is_built() {
        let before = tokens(0, 40);
        let kept = layered(&[], &before).unwrap();
        let after = sorted(before.iter().cloned().chain(tokens(40, 43)).collect());
        let layers = layered(&kept, &after).unwrap();
        for old in &kept {
            assert!(layers.iter().any(|l| std::sync::Arc::ptr_eq(l, old)), "a layer of what was held is kept, not built again");
        }
        let new: Vec<&std::sync::Arc<Layer>> = layers.iter().filter(|l| !kept.iter().any(|k| std::sync::Arc::ptr_eq(k, l))).collect();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].values, tokens(40, 43), "built for the three new values alone");
        // Nothing new: nothing built.
        let again = layered(&layers, &after).unwrap();
        assert!(again.len() == layers.len() && again.iter().zip(&layers).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)));
        // And the mask reads as one finder of all of it would.
        let (held, whole) = (Held::over(layers, &after), Held::of(after.clone()).unwrap());
        for v in [&after[0], &after[41], &after[42]] {
            let said = format!("a {v} b, c{v}d");
            assert_eq!(held.text(&said), "a {session} b, c{session}d");
            assert_eq!(held.text(&said), whole.text(&said));
        }
    }

    /// A layer is kept while most of what it was built for is still held, and a value of it the node no longer holds
    /// is no longer masked: the answer reads as a mask of what is held now would read it, a shorter value at the same
    /// place included.
    #[test]
    fn a_value_no_longer_held_is_passed_over_in_a_kept_layer() {
        let (long, inside, other) = ("Zq9xSessionToken77Extra".to_string(), "SessionToken77".to_string(), "k9ZpQ".to_string());
        let all = sorted(vec![long.clone(), inside.clone(), other.clone()]);
        let kept = layered(&[], &all).unwrap();
        let now = sorted(vec![inside.clone(), other.clone()]);
        let layers = layered(&kept, &now).unwrap();
        assert!(layers.len() == 1 && std::sync::Arc::ptr_eq(&layers[0], &kept[0]), "two of its three values are held: kept");
        let (held, fresh) = (Held::over(layers, &now), Held::of(now.clone()).unwrap());
        for said in [format!("x {long} y"), format!("sid {other}, {other}x"), format!("{inside}{long}")] {
            assert_eq!(held.text(&said), fresh.text(&said), "{said}");
        }
        assert_eq!(held.text(&format!("x {long} y")), "x Zq9x{session}Extra y", "the longer value is gone, the one inside it is still held");
        // Under half held: the layer is given up and what is still held built again; none held: nothing is masked.
        let one = vec![other.clone()];
        let layers = layered(&kept, &one).unwrap();
        assert!(layers.len() == 1 && layers[0].values == one, "built again from the one value still held");
        let none = Held::over(layered(&kept, &[]).unwrap(), &[]);
        assert_eq!(none.text(&format!("x {long} {other} y")), format!("x {long} {other} y"));
    }

    /// However what the node holds changes (values come, values go, a few at a time or most at once), the layered
    /// mask reads every text as one finder built for exactly what is held now reads it.
    #[test]
    fn the_layered_mask_reads_as_one_finder_of_what_is_held() {
        let pool = tokens(0, 24);
        let short = ["k9ZpQ", "x7Qa2", "plno0t", "en-us", "true"].map(String::from);
        let mut seed = 0x9e37_79b9_u32;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        let mut kept: Vec<std::sync::Arc<Layer>> = Vec::new();
        let mut held_now: Vec<String> = Vec::new();
        use base64::Engine;
        for round in 0..16 {
            // Most rounds a few values come and one goes; now and then most of them go at once.
            if round % 7 == 6 {
                held_now.truncate(held_now.len() / 4);
            } else if !held_now.is_empty() && round % 3 == 2 {
                held_now.remove(next(held_now.len()));
            }
            for _ in 0..1 + next(4) {
                held_now.push(pool[next(pool.len())].clone());
            }
            held_now.push(short[next(short.len())].clone());
            let values = sorted(held_now.clone());
            kept = layered(&kept, &values).unwrap();
            assert!(kept.len() <= LAYERS_MOST);
            let (layered, fresh) = (Held::over(kept.clone(), &values), Held::of(values.clone()).unwrap());
            for i in 0..12 {
                let (a, b, s) = (&pool[next(pool.len())], &pool[next(pool.len())], &short[next(short.len())]);
                let said = match i % 4 {
                    0 => format!("sid={a}; t={b}%3D {s}"),
                    1 => format!("{a}{b} {s}x {s}, {s}"),
                    2 => format!("blob {} end {s}", base64::engine::general_purpose::STANDARD.encode(a)),
                    _ => format!(r#"{{"k":"{a}","{s}":"{b}{s}"}}"#),
                };
                assert_eq!(layered.text(&said), fresh.text(&said), "round {round}: {said}");
            }
        }
    }

    /// A node that goes on learning builds each value a few times, not once per learn: the layers stay few and of
    /// sizes apart. Two hundred rounds of five new values build under fifteen times what is held; a finder of
    /// everything on every change built a hundred times it.
    #[test]
    fn a_node_that_goes_on_learning_builds_each_value_a_few_times() {
        // The layers' own bookkeeping, with no finders built: values of one character are left alone by every layer.
        let value = |i: usize| char::from_u32(0x4e00 + i as u32).unwrap().to_string();
        let mut values: Vec<String> = Vec::new();
        let mut kept: Vec<std::sync::Arc<Layer>> = Vec::new();
        let mut built = 0;
        for round in 0..200 {
            values.extend((round * 5..round * 5 + 5).map(value));
            values.sort_unstable();
            let layers = layered(&kept, &values).unwrap();
            built += layers.iter().filter(|l| !kept.iter().any(|k| std::sync::Arc::ptr_eq(k, l))).map(|l| l.values.len()).sum::<usize>();
            assert!(layers.len() <= LAYERS_MOST, "round {round}: {} layers", layers.len());
            let mut has: Vec<String> = layers.iter().flat_map(|l| l.values.iter().cloned()).collect();
            has.sort_unstable();
            assert_eq!(has, values, "every value in one layer, once");
            kept = layers;
        }
        assert_eq!(values.len(), 1000);
        assert!(built <= 15 * values.len(), "{built} values built for {} held", values.len());
    }

    /// A long build is split into parts built side by side, each value in one part; a short one is not split.
    #[test]
    fn a_long_build_is_split_and_built_side_by_side() {
        assert_eq!(Layer::parts(40, 12), 1);
        assert_eq!(Layer::parts(2 * LAYER_APART - 1, 12), 1);
        assert_eq!(Layer::parts(2 * LAYER_APART, 12), 2);
        assert_eq!(Layer::parts(100 * LAYER_APART, 12), PARTS_MOST);
        assert_eq!(Layer::parts(100 * LAYER_APART, 2), 2);
        assert_eq!(Layer::parts(100 * LAYER_APART, 0), 1);
        let values = tokens(0, 20);
        let layers = Layer::apart(values.clone(), 3).unwrap();
        assert_eq!(layers.iter().map(|l| l.values.len()).collect::<Vec<_>>(), [7, 7, 6]);
        let held = Held::over(layers, &values);
        for v in &values {
            assert_eq!(held.text(&format!("a {v} b")), "a {session} b");
        }
    }

    /// The cost UNB-263 is about, measured: a mask of everything a long-running node holds, then the same node after
    /// one more walk's values. Run in release: `cargo test --release -p unbrowse-node-app the_cost_of_a_walks_new_values -- --ignored --nocapture`.
    /// `one_finder_ms` is what every change to what the node holds cost before; `after_a_walk_of_40_ms` is what it costs now.
    #[test]
    #[ignore = "a measurement of minutes of CPU; run by hand in release"]
    fn the_cost_of_a_walks_new_values() {
        // UNBROWSE_MASK_VALUES_FILE names a JSON list of values to hold (a node's own, to measure what it pays); else
        // UNBROWSE_MASK_VALUES tokens.
        let from_file = std::env::var("UNBROWSE_MASK_VALUES_FILE").ok().map(|f| sorted(serde_json::from_slice::<Vec<String>>(&std::fs::read(f).unwrap()).unwrap()));
        let held = from_file.unwrap_or_else(|| tokens(0, std::env::var("UNBROWSE_MASK_VALUES").ok().and_then(|n| n.parse().ok()).unwrap_or(3400)));
        let n = held.len();
        let forms: usize = held.iter().map(|v| unbrowse_learn::trace::written_forms(v).len()).sum::<usize>() / n.max(1);
        let t = std::time::Instant::now();
        let one = Layer::of(held.clone()).unwrap();
        let whole = t.elapsed();
        drop(one);
        let t = std::time::Instant::now();
        let kept = layered(&[], &held).unwrap();
        let first = t.elapsed();
        let more = sorted(held.iter().cloned().chain(tokens(900_000, 900_040)).collect());
        let t = std::time::Instant::now();
        let layers = layered(&kept, &more).unwrap();
        let walk = t.elapsed();
        let mask = Held::over(layers.clone(), &more);
        let text: Vec<String> = (0..20_000).map(|i| format!("item {i} of the page's state, with nothing held in it")).collect();
        let t = std::time::Instant::now();
        let found = text.iter().filter(|s| mask.text(s) != **s).count();
        let read = t.elapsed();
        println!("MASK_COST values={n} forms_per_value={forms} one_finder_ms={} first_answer_ms={} layers={} after_a_walk_of_40_ms={} layers_after={} read_20000_texts_ms={} found={found}",
            whole.as_millis(), first.as_millis(), kept.len(), walk.as_millis(), layers.len(), read.as_millis());
    }
}
