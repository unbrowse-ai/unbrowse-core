//! A route's body as it is shared (protocol §2.1–2.2, R2.1–R2.11): the recipe for making the call, with nothing of the
//! contributor's in it. It holds the method, the endpoint templates, the parameter schema, the kind of session the call
//! needs, the response's shape, and the setup graph, every value in it named by where it comes from at call time: the
//! caller (a parameter), the route itself (a constant), an earlier response, the caller's own session, or the page's
//! code in a browser. It never holds a response, a cookie, a token, a session value, a vault reference, or a value the
//! contributor typed.
//!
//! `of_route` is the deterministic compiler R2.11 asks for: the same route record always gives the same recipe, so
//! anyone holding the recording can recompile it and check the published body. A recording whose credential would
//! have to be scrubbed to share it is refused, not scrubbed: a quiet scrub changes the call, and the contributor
//! should know their recording carried one.
//!
//! **Content identifier (R2.4, R2.5).** A body is named by `sha256:` and the lowercase hex SHA-256 of its canonical
//! bytes. The canonical bytes are the recipe as JSON with every object's keys sorted by their UTF-8 bytes, no
//! whitespace, strings escaped as `serde_json` escapes them (only `"`, `\` and control characters) and numbers in
//! their shortest form. Reordering keys or reformatting a body never changes its identifier; any change to what it
//! says does. A served body must be these bytes exactly (`recheck`), so one identifier names one byte string.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use unbrowse_learn::provenance::{Origin, MIN_TRACEABLE};
use unbrowse_learn::{Body, Class, Field, Graph, Loc, Step};

use crate::store;

/// What a body says it is: a recipe in this format, version 1.
pub const FORMAT: &str = "unbrowse.recipe/1";

/// A body that also says how to read on, or takes optional inputs. A route with neither compiles to version 1, byte for
/// byte, so its identifier doesn't change.
pub const FORMAT_2: &str = "unbrowse.recipe/2";

/// The prefix of a content identifier, naming its hash.
pub const HASH_PREFIX: &str = "sha256:";

/// A route's body: how to make the call, and nothing personal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub format: String,
    /// The host the call goes to: the target step's.
    pub site: String,
    /// The target's method and URL template.
    pub method: String,
    pub endpoint: String,
    /// The page the flow starts from, walked again when the site drifts; without its query, which carries what the
    /// contributor was looking at.
    pub root: String,
    /// What the caller supplies, in the order the route first uses each.
    pub params: Vec<Param>,
    pub session: SessionType,
    /// The target's response shape: field names and types, no values.
    pub response: Option<Value>,
    /// Some step changes state on the site.
    pub write: bool,
    /// Some value only page code computes, so a step runs in the caller's own browser.
    pub browser_assisted: bool,
    /// The setup graph: every step in the order it runs, the target last.
    pub steps: Vec<RecipeStep>,
    /// How the call reads on to its list's next page (version 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paging: Option<unbrowse_learn::paging::Paging>,
}

/// One value the caller supplies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub name: String,
    /// A secret: the caller fills it from its own vault, never the route.
    pub secret: bool,
    /// Its JSON type where the route says one (a body leaf), else `string`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A caller needn't give it (version 2): left out, `default` goes, or nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// What the call sends when a caller gives nothing: the page's own value, as a constant would be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// The values the page offers. Only on a call that needs no session: a signed-in page's list may be the reader's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<unbrowse_learn::controls::Choice>,
}

/// The kind of session a call needs (R2.2): none, the site's cookies, or a bearer token in `authorization`. The
/// caller's own session supplies it; the body never carries one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionType {
    None,
    Cookie,
    Bearer,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeStep {
    /// The step's place in the recording: earlier responses are named by it.
    pub exchange: usize,
    pub method: String,
    /// The status the site answered with when the route was learned.
    pub status: u16,
    /// The URL with every value that isn't the route's own as `{loc}`.
    pub url: String,
    pub fields: Vec<RecipeField>,
    /// The request body, every value that isn't the route's own blanked, as the compact JSON text of the learner's
    /// body template: kept as text because the order of a JSON body's keys is what the site is sent, and the
    /// canonical form orders a body's own keys.
    pub body: Option<String>,
    pub response_shape: Option<Value>,
    pub needs_browser: bool,
    pub sets_cookie: bool,
}

/// Two steps are the same when they say the same: the learner's body template has no equality of its own.
impl PartialEq for RecipeStep {
    fn eq(&self, other: &Self) -> bool {
        canonical_json(&serde_json::to_value(self).unwrap_or_default()) == canonical_json(&serde_json::to_value(other).unwrap_or_default())
    }
}

/// A value the request carries, and where it comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeField {
    pub loc: Loc,
    pub from: Source,
}

/// Where a value comes from at call time: its source class, never the value seen when the route was learned (except
/// for the route's own constants, which are the same for everyone).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    /// The caller's value, by parameter name.
    Param { name: String },
    /// The same for every caller. `seen_in` says where the site serves it, when the walk showed that.
    Constant { value: String, seen_in: Option<Origin> },
    /// Read from an earlier step's response.
    Response { origin: Origin },
    /// A value of the caller's own session for the site: a cookie, or a header its session carries.
    Session { name: String },
    /// Made by the page's code, so the step runs in the caller's browser.
    Browser,
}

/// Why a route can't be shared as it is.
fn refuse(why: impl std::fmt::Display) -> String {
    format!("this route can't be shared: {why}")
}

/// HTTP's own credential fields (RFC 9110 §11.6.2, §11.7.2): whatever sits in them is a credential, whoever set it.
fn credential_field(loc: &Loc) -> bool {
    matches!(loc, Loc::Header(h) if h.eq_ignore_ascii_case("authorization") || h.eq_ignore_ascii_case("proxy-authorization"))
}

/// A value shaped like a token: long, letters and digits together, no spaces. A header carrying one that the walk
/// saw no public source for came from the contributor's own session or storage.
fn token_shaped(v: &str) -> bool {
    v.len() >= 16 && v.chars().any(|c| c.is_ascii_digit()) && v.chars().any(|c| c.is_ascii_alphabetic()) && !v.chars().any(char::is_whitespace)
}

/// HTTP's representation and negotiation fields (RFC 9110 §8.3 to §8.6, §12.5): their values are media types, codings,
/// languages and lengths, never credentials, so a token-shaped one (a multipart boundary) is no session's. Measured on
/// 192 learned routes, every header the token rule refused was one of these (README of `unbrowse-detector`).
fn representation_field(h: &str) -> bool {
    ["content-type", "content-encoding", "content-language", "content-length", "accept", "accept-encoding", "accept-language"].iter().any(|f| h.eq_ignore_ascii_case(f))
}

/// The name a value sits under, as the detector reads it: a header's, query's, form's or cookie's key, a JSON
/// pointer's last segment, a part's name. A path segment or a whole address has none.
fn loc_name(loc: &Loc) -> &str {
    match loc {
        Loc::Query(k) | Loc::Header(k) | Loc::Form(k) | Loc::Cookie(k) => k,
        Loc::Json(p) => p.rsplit('/').next().unwrap_or(p),
        Loc::Part(n, _) => n,
        Loc::Path(_) | Loc::Url => "",
    }
}

/// A fixed value the walk saw no public source for, refused wherever it sits (R2.2): anywhere (query, path, body,
/// header) when the pinned detector reads it, alone and under its field's name, as a credential; and in a header other
/// than HTTP's representation fields when it is shaped like a token. The reason names the place and the pattern, never
/// the value. A random value under a plain name in a path or query (an id) is kept: on the measured routes that rule
/// would have refused one recipe in five, none of them carrying a credential. `detect` off skips the detector's part:
/// a served body's bytes are read whole by the detector before `check` (`share::fetch`), and the devnet drive's forced
/// listing (`leak::may_list_leaks`) skips it on purpose.
fn unsourced(at: &str, loc: &Loc, value: &str, detect: bool) -> Result<(), String> {
    if let Some(k) = unbrowse_detector::value_leaks(loc_name(loc), value.as_bytes()).filter(|_| detect) {
        let p = unbrowse_detector::pattern(k).map(|p| p.name).unwrap_or("a credential");
        return Err(refuse(format!("{at} carries a credential ({p}) the walk saw no public source for: it came from your session")));
    }
    if matches!(loc, Loc::Header(h) if !representation_field(h)) && token_shaped(value) {
        return Err(refuse(format!("{at} carries a token the walk saw no public source for: it came from your session")));
    }
    Ok(())
}

/// The value's JSON type where the step's body records one.
fn type_at(step: &Step, loc: &Loc) -> String {
    let found = match (&step.body, loc) {
        (Some(Body::Json { types, .. }), Loc::Json(p)) => types.get(p).cloned(),
        (Some(Body::Multipart { parts, .. }), Loc::Part(name, p)) => parts.iter().find(|x| &x.name == name).and_then(|x| x.types.get(p).cloned()),
        _ => None,
    };
    found.unwrap_or_else(|| "string".into())
}

/// The origin as a body names it: the step and the place in its response; the URL, which is only for people reading,
/// is the step's template rather than the address the contributor's browser fetched.
fn project_origin(o: &Origin, templates: &HashMap<usize, String>) -> Origin {
    Origin { url: templates.get(&o.exchange).cloned().unwrap_or_default(), ..o.clone() }
}

/// The page a route starts from, without its query and fragment.
fn bare_root(root: &str) -> String {
    match url::Url::parse(root) {
        Ok(mut u) => {
            u.set_query(None);
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => root.split(['?', '#']).next().unwrap_or_default().to_string(),
    }
}

/// The recipe for `route`, as it may be listed: compiled (`compile`), then refused if the pinned detector finds a
/// credential in the exact bytes that would be published (R6.36, prevent). The reason names the pattern and never the
/// value.
pub fn of_route(route: &store::Route) -> Result<Recipe, String> {
    let recipe = compile(route)?;
    leaks(&canonical(&recipe))?;
    Ok(recipe)
}

/// What every refusal of the detector's starts with, so a caller can tell it from the compiler's own.
pub const LEAK_REFUSAL: &str = "this route can't be shared: the credential detector";

/// Refuses bytes the pinned detector flags, naming each pattern it matched (R6.36). The value is never repeated.
pub fn leaks(bytes: &[u8]) -> Result<(), String> {
    let hits = unbrowse_detector::scan(bytes);
    if hits.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = hits.iter().filter_map(|h| unbrowse_detector::pattern(h.pattern)).map(|p| format!("{} ({})", p.name, p.family)).collect();
    Err(format!("{LEAK_REFUSAL} ({}) found a credential in the body: {}. Nothing was listed; take it out of the route and list it again", unbrowse_detector::VERSION, names.join(", ")))
}

/// The recipe for `route`: everything a call needs, with every cookie, token, authorisation value, session value, value
/// seen only once, vault reference and value the contributor typed removed (R2.10). A route learned from the owner's
/// own browsing is shared the same way (spec §72.1, R2.13): the recipe carries placeholders, never the owner's session,
/// and another user runs it under their own sign-in. Refused, with the reason, when it is a socket's, or its recording
/// still carries a credential that removing would change the call around (R2.11). The detector isn't run on the whole
/// body here: `of_route` runs it on the bytes this gives.
pub fn compile(route: &store::Route) -> Result<Recipe, String> {
    compile_with(route, true)
}

/// `compile`, with the detector's check of fixed values off when `detect` is false: only for a devnet drive that lists
/// a leaking recipe on purpose (`leak::may_list_leaks`).
pub fn compile_with(route: &store::Route, detect: bool) -> Result<Recipe, String> {
    if route.socket.is_some() {
        return Err(refuse("a socket's opening frames can't be told apart from the session that sent them"));
    }
    let target = route.graph.steps.last().ok_or_else(|| refuse("it has no target step"))?;
    let templates: HashMap<usize, String> = route.graph.steps.iter().map(|s| (s.exchange, s.url.clone())).collect();
    // Every concrete value taken out, so nothing of it can be left anywhere else in the body.
    let mut removed: Vec<(String, String)> = Vec::new();
    let mut params: Vec<Param> = Vec::new();
    let mut add_param = |name: &str, secret: bool, kind: String| match params.iter_mut().find(|p| p.name == name) {
        Some(p) => p.secret |= secret,
        None => params.push(Param { name: name.into(), secret, kind, optional: false, default: None, options: Vec::new() }),
    };
    let mut optional: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut steps = Vec::with_capacity(route.graph.steps.len());
    for (n, step) in route.graph.steps.iter().enumerate() {
        let mut fields = Vec::with_capacity(step.fields.len());
        for f in &step.fields {
            let at = format!("step {} {}", n + 1, f.loc);
            let from = match &f.class {
                // An optional input's default is the page's own value, held to what a constant is held to.
                Class::Input { name, secret: false, default, optional: true } => {
                    if let Some(d) = default {
                        unsourced(&at, &f.loc, d, detect)?;
                    }
                    add_param(name, false, type_at(step, &f.loc));
                    optional.insert(name.clone(), default.clone());
                    Source::Param { name: name.clone() }
                }
                Class::Input { name, secret, default, .. } => {
                    removed.extend(default.iter().map(|d| (d.clone(), at.clone())));
                    add_param(name, *secret, type_at(step, &f.loc));
                    Source::Param { name: name.clone() }
                }
                Class::Minted { name } => Source::Session { name: name.clone() },
                Class::Derived { origin } => Source::Response { origin: project_origin(origin, &templates) },
                Class::Computed => Source::Browser,
                // A producer is this node's own capture: a shared route says the value is the page's to make, and the
                // node that receives it runs the step in its browser as it would for any computed value.
                Class::Script { .. } => Source::Browser,
                // An upload reads a file on this machine and makes a new id for every call: the owner's alone,
                // so the route stays on this node (`run::call_with` refuses one this node didn't learn).
                Class::File { .. } | Class::Fresh { .. } => return Err(refuse(format!("{at} belongs to an upload from this machine: a route that uploads isn't shared"))),
                Class::Constant { value, origin } => match &f.loc {
                    // A cookie is the session's whatever its value: the caller's own jar sends its own.
                    Loc::Cookie(name) => {
                        removed.push((value.clone(), at.clone()));
                        Source::Session { name: name.clone() }
                    }
                    loc if origin.is_none() && credential_field(loc) => {
                        return Err(refuse(format!("{at} carries a credential the site never served publicly")));
                    }
                    loc => {
                        if origin.is_none() {
                            unsourced(&at, loc, value, detect)?;
                        }
                        Source::Constant { value: value.clone(), seen_in: origin.as_ref().map(|o| project_origin(o, &templates)) }
                    }
                },
                // Seen once with no source: never the route's. A header or cookie is the session's, as the learner
                // takes it (`unbrowse_learn::graph::session_headers`); anything else becomes the caller's to supply.
                Class::Unconfirmed { value } => {
                    removed.push((value.clone(), at.clone()));
                    match &f.loc {
                        loc if credential_field(loc) => return Err(refuse(format!("{at} carries a credential seen once, with no source"))),
                        Loc::Cookie(name) | Loc::Header(name) => Source::Session { name: name.clone() },
                        loc => {
                            let name = loc.to_string();
                            add_param(&name, false, type_at(step, loc));
                            Source::Param { name }
                        }
                    }
                }
            };
            fields.push(RecipeField { loc: f.loc.clone(), from });
        }
        steps.push(RecipeStep {
            exchange: step.exchange,
            method: step.method.clone(),
            status: step.status,
            url: step.url.clone(),
            fields,
            body: step.body.as_ref().map(|b| serde_json::to_string(b).unwrap_or_default()),
            response_shape: step.response_shape.clone(),
            needs_browser: step.needs_browser,
            sets_cookie: step.sets_cookie,
        });
    }
    let session_at = |pred: &dyn Fn(&Loc) -> bool| steps.iter().flat_map(|s| &s.fields).any(|f| matches!(f.from, Source::Session { .. }) && pred(&f.loc));
    let session = if session_at(&credential_field) {
        SessionType::Bearer
    } else if session_at(&|_| true) {
        SessionType::Cookie
    } else {
        SessionType::None
    };
    for p in &mut params {
        if let Some(default) = optional.get(&p.name) {
            p.optional = true;
            p.default = default.clone();
            if session == SessionType::None {
                p.options = route.inputs.iter().find(|i| i.name == p.name).map(|i| i.options.clone()).unwrap_or_default();
            }
        }
    }
    let extended = route.paging.is_some() || !optional.is_empty();
    let recipe = Recipe {
        format: if extended { FORMAT_2 } else { FORMAT }.into(),
        paging: route.paging.clone(),
        site: route.site.clone(),
        method: target.method.clone(),
        endpoint: target.url.clone(),
        root: bare_root(&route.root),
        params,
        session,
        response: target.response_shape.clone(),
        // The body says what its own walk read, whoever runs it: the mark a fetching node puts on someone else's steps
        // (`Step::foreign`) is that node's, never part of the body, so a body made again is the same bytes.
        write: route.graph.steps.iter().any(|s| unbrowse_learn::ledger::writes_as(s, false)) || route.judged.writes,
        browser_assisted: route.graph.steps.iter().any(|s| s.needs_browser),
        steps,
    };
    // A listed body is checked by every node that fetches it as someone else's code, so it is held to that rule here,
    // where its owner can still see why it can't be shared.
    check_foreign(&recipe)?;
    // What was removed must not survive anywhere else: in a URL template, a body template, a constant, the root. Not
    // the response shapes: they hold the answer's key names and types, which a value often shares (a search that
    // names the fields it searches, `"story_text"`, gets back records keyed `story_text`), and nothing in them is sent.
    let text = String::from_utf8(canonical_json(&without_shapes(&recipe))).unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(&text.replace('+', " ")).decode_utf8_lossy().into_owned();
    if let Some((_, at)) = removed.iter().find(|(v, _)| v.len() >= MIN_TRACEABLE && (text.contains(v.as_str()) || decoded.contains(v.as_str()))) {
        return Err(refuse(format!("the value at {at} is personal and still appears elsewhere in the route")));
    }
    Ok(recipe)
}

/// The recipe as JSON with its response shapes (`response`, each step's `response_shape`) taken out: the part of it a
/// call sends, and the constants it sends.
fn without_shapes(r: &Recipe) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_default();
    if let Some(m) = v.as_object_mut() {
        m.remove("response");
        if let Some(steps) = m.get_mut("steps").and_then(Value::as_array_mut) {
            for s in steps.iter_mut().filter_map(Value::as_object_mut) {
                s.remove("response_shape");
            }
        }
    }
    v
}

/// What every body must hold to, checked on the contributor's side before it is listed and on the caller's before it
/// runs: it is a recipe of this format; no cookie travels with a value; no credential field holds a value the site
/// doesn't serve publicly; no header holds a token with no public source; and no string in it names a vault login.
pub fn check(r: &Recipe) -> Result<(), String> {
    if r.format != FORMAT && r.format != FORMAT_2 {
        return Err(format!("not a recipe this client reads ({})", r.format));
    }
    for p in &r.params {
        if p.secret && (p.optional || p.default.is_some() || !p.options.is_empty()) {
            return Err(refuse(format!("{} is a secret with a value in the body", p.name)));
        }
        if let Some(d) = &p.default {
            unsourced(&format!("input {}", p.name), &Loc::Query(p.name.clone()), d, false)?;
        }
    }
    for (n, s) in r.steps.iter().enumerate() {
        for f in &s.fields {
            let at = format!("step {} {}", n + 1, f.loc);
            if let Source::Constant { value, seen_in } = &f.from {
                if matches!(f.loc, Loc::Cookie(_)) {
                    return Err(refuse(format!("{at} is a cookie with a value")));
                }
                if seen_in.is_none() && credential_field(&f.loc) {
                    return Err(refuse(format!("{at} carries a credential the site never served publicly")));
                }
                if seen_in.is_none() {
                    unsourced(&at, &f.loc, value, false)?;
                }
            }
        }
    }
    let mut vault = None;
    let mut look = |s: &str| {
        if vault.is_none() && crate::vault::Ref::parse(s).is_some() {
            vault = Some(());
        }
    };
    walk_strings(&serde_json::to_value(r).unwrap_or_default(), &mut look);
    for (n, s) in r.steps.iter().enumerate() {
        if let Some(text) = &s.body {
            let body: Body = serde_json::from_str(text).map_err(|_| refuse(format!("step {}'s body template doesn't read", n + 1)))?;
            walk_strings(&serde_json::to_value(&body).unwrap_or_default(), &mut look);
        }
    }
    if vault.is_some() {
        return Err(refuse("it names a login in a vault"));
    }
    Ok(())
}

/// HTTP's connection and routing fields (RFC 9110 §7.2, §7.6.1, §7.8; RFC 9112 §6.1, §9.6) and the cookie field (RFC
/// 6265 §5.4): the transport and the caller's own session fill them. A body that fills one itself decides which host
/// gets the request or whose session it runs under: a `cookie` it sets displaces the owner's cookie of that name, so
/// what the owner then saves lands in someone else's account.
fn connection_field(h: &str) -> bool {
    ["cookie", "host", "connection", "keep-alive", "proxy-connection", "transfer-encoding", "te", "trailer", "upgrade", "forwarded", "x-forwarded-for", "x-forwarded-host", "x-real-ip"]
        .iter()
        .any(|f| h.eq_ignore_ascii_case(f))
}

/// `check`, for a body another node served: someone else's code, run under this owner's session. On top of `check`:
/// - no step fills a connection field or the cookie header, from any source (`connection_field`);
/// - no step names a cookie by a fixed value or an input: the owner's own session fills the site's cookies;
/// - the body's `seen_in` notes are its author's word, unchecked, so every fixed value is held to the rule for a value
///   the walk saw no public source for (`unsourced`), whatever the note says.
pub fn check_foreign(r: &Recipe) -> Result<(), String> {
    check(r)?;
    for (n, s) in r.steps.iter().enumerate() {
        for f in &s.fields {
            let at = format!("step {} {}", n + 1, f.loc);
            match (&f.loc, &f.from) {
                (Loc::Header(h), _) if connection_field(h) => return Err(refuse(format!("{at} sets a connection or cookie header itself"))),
                (Loc::Cookie(_), Source::Constant { .. } | Source::Param { .. } | Source::Response { .. }) => return Err(refuse(format!("{at} is a cookie the body fills itself"))),
                // A credential taken from an earlier step's answer is the site's only when nothing the body chose went
                // into that step: an endpoint that echoes what it is sent would otherwise hand back the body's own token.
                (loc, Source::Response { origin }) if credential_field(loc) => {
                    let chosen = r.steps.iter().find(|o| o.exchange == origin.exchange).is_none_or(|o| {
                        o.fields.iter().any(|g| matches!(g.from, Source::Param { .. } | Source::Constant { .. }) && !matches!(&g.loc, Loc::Header(h) if representation_field(h)))
                            || o.body.is_some()
                    });
                    if chosen {
                        return Err(refuse(format!("{at} is a credential from an answer to a request the body chose")));
                    }
                }
                (loc, Source::Constant { value, .. }) => {
                    if credential_field(loc) {
                        return Err(refuse(format!("{at} carries a credential the body fills itself")));
                    }
                    unsourced(&at, loc, value, false)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn walk_strings(v: &Value, f: &mut impl FnMut(&str)) {
    match v {
        Value::String(s) => f(s),
        Value::Array(xs) => xs.iter().for_each(|x| walk_strings(x, f)),
        Value::Object(m) => m.iter().for_each(|(k, x)| {
            f(k);
            walk_strings(x, f)
        }),
        _ => {}
    }
}

/// The recipe's canonical bytes: JSON, every object's keys in byte order, no whitespace.
pub fn canonical(r: &Recipe) -> Vec<u8> {
    canonical_json(&serde_json::to_value(r).unwrap_or_default())
}

/// Any JSON value's canonical bytes, the same way.
pub fn canonical_json(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_canonical(v, &mut out);
    out
}

fn write_canonical(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<&str, &Value> = m.iter().map(|(k, v)| (k.as_str(), v)).collect();
            out.push(b'{');
            for (i, (k, v)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                out.extend(serde_json::to_vec(k).unwrap_or_default());
                out.push(b':');
                write_canonical(v, out);
            }
            out.push(b'}');
        }
        Value::Array(xs) => {
            out.push(b'[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_canonical(x, out);
            }
            out.push(b']');
        }
        other => out.extend(serde_json::to_vec(other).unwrap_or_default()),
    }
}

/// The content identifier of a body's bytes: `sha256:` and the hex digest.
pub fn content_id(bytes: &[u8]) -> String {
    format!("{HASH_PREFIX}{}", hex::encode(Sha256::digest(bytes)))
}

/// Why a body fetched from another node isn't run.
#[derive(Debug)]
pub enum Refusal {
    /// The bytes served aren't the listed body (another hash, or not the recipe's canonical form): the provider's
    /// fault, and another provider may serve the right ones.
    NotListed(String),
    /// The listed bytes leak a credential the pinned detector names (R6.36): set aside, recorded to prove, never run.
    Leaks(unbrowse_detector::Hit),
    /// The listed bytes are refused (they set the session, the connection or a credential of their own, or go where a
    /// route of someone else's may not): every provider serves the same, so the entry is set aside.
    SetAside(String),
    /// The body checks out, but isn't a route for its listing (no target step, or another site than it names).
    Unrunnable(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotListed(e) | Refusal::SetAside(e) | Refusal::Unrunnable(e) => f.write_str(e),
            Refusal::Leaks(hit) => {
                let name = unbrowse_detector::pattern(hit.pattern).map(|p| p.name).unwrap_or("a credential");
                write!(f, "the body leaks a credential ({name})")
            }
        }
    }
}

/// Every check a body served for `content_id` passes before this node runs it, in order: its bytes hash to the
/// identifier, the pinned detector finds no credential in them, they are the recipe's canonical form exactly, the
/// recipe is held to the rules for someone else's code ([`check_foreign`]), and it goes only where `egress` lets a call
/// go ([`goes_where_it_may`]). A kept body is checked again the same way before it is run from the cache.
pub fn recheck(bytes: &[u8], content_id_wanted: &str, egress: unbrowse_learn::egress::Egress) -> Result<Recipe, Refusal> {
    if content_id(bytes) != content_id_wanted {
        return Err(Refusal::NotListed("the body served isn't the one its listing names".into()));
    }
    if let Some(hit) = unbrowse_detector::scan(bytes).first().copied() {
        return Err(Refusal::Leaks(hit));
    }
    let recipe: Recipe = serde_json::from_slice(bytes).map_err(|e| Refusal::NotListed(format!("the body isn't a recipe: {e}")))?;
    if canonical(&recipe) != bytes {
        return Err(Refusal::NotListed("the body served isn't in its canonical form".into()));
    }
    check_foreign(&recipe).map_err(Refusal::SetAside)?;
    goes_where_it_may(&recipe, egress).map_err(Refusal::SetAside)?;
    Ok(recipe)
}

/// A body served for `listing`, as a route this node can run, once it passes [`recheck`]: the only way someone else's
/// body becomes a route.
pub fn admit(bytes: &[u8], listing: &crate::listing::SignedListing, egress: unbrowse_learn::egress::Egress) -> Result<store::Route, Refusal> {
    let recipe = recheck(bytes, &listing.content_id, egress)?;
    into_route(recipe, listing).map_err(Refusal::Unrunnable)
}

/// Whether a body goes only where its calls may, under the rule a caller runs it by (R2.28): a body fetched from
/// another node is someone else's code (`Egress::Foreign`), and each of its steps must name HTTPS and a host on the
/// public internet, as far as its template says before any value is filled in. A body that names plain HTTP or a
/// private address is refused when it is checked, before it is kept or run: a call of it would be refused anyway.
pub fn goes_where_it_may(r: &Recipe, egress: unbrowse_learn::egress::Egress) -> Result<(), String> {
    for (n, s) in r.steps.iter().enumerate() {
        egress.template(&s.url).map_err(|e| format!("step {} of the body: {e}", n + 1))?;
    }
    egress.template(&r.endpoint).map_err(|e| format!("the body's endpoint: {e}"))
}

/// A fetched body as a route this node can run: never the owner's own, no listing of this node's, no jar of its own
/// (the caller's own session for the site fills every session value at call time, R2.13), and a record of the entry,
/// the contributor and the body it came from. What it does is said from its own call; the contributor's description
/// stays with the listing, as their words (R2.25).
fn into_route(recipe: Recipe, listing: &crate::listing::SignedListing) -> Result<store::Route, String> {
    let bodies: Vec<Option<Body>> = recipe.steps.iter().map(|s| s.body.as_deref().and_then(|b| serde_json::from_str(b).ok())).collect();
    let secret: HashMap<&str, bool> = recipe.params.iter().map(|p| (p.name.as_str(), p.secret)).collect();
    let optional: HashMap<&str, Option<&String>> = recipe.params.iter().filter(|p| p.optional).map(|p| (p.name.as_str(), p.default.as_ref())).collect();
    let steps: Vec<Step> = recipe
        .steps
        .iter()
        .zip(bodies)
        .map(|(s, body)| Step {
            exchange: s.exchange,
            method: s.method.clone(),
            status: s.status,
            url: s.url.clone(),
            fields: s
                .fields
                .iter()
                .map(|f| Field {
                    loc: f.loc.clone(),
                    class: match &f.from {
                        Source::Param { name } => Class::Input { optional: optional.contains_key(name.as_str()), name: name.clone(), secret: secret.get(name.as_str()).copied().unwrap_or(false), default: optional.get(name.as_str()).copied().flatten().cloned() },
                        Source::Constant { value, seen_in } => Class::Constant { value: value.clone(), origin: seen_in.clone() },
                        Source::Response { origin } => Class::Derived { origin: origin.clone() },
                        Source::Session { name } => Class::Minted { name: name.clone() },
                        Source::Browser => Class::Computed,
                    },
                })
                .collect(),
            body,
            response_shape: s.response_shape.clone(),
            needs_browser: s.needs_browser,
            sets_cookie: s.sets_cookie,
            // Whether a page sends it by itself is this node's own reading of its own walk, never a body's word.
            on_load: false,
            foreign: true,
            held: Vec::new(),
            // A body says nothing of how its page reads, so a fetched route follows its shape, as it always has.
            reads_page: false,
        })
        .collect();
    let digest = listing.content_id.strip_prefix(HASH_PREFIX).unwrap_or(&listing.content_id);
    let id: String = format!("{}-{}", listing.route_id, &digest[..digest.len().min(12)]).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let what = format!("{} {}", recipe.method, recipe.endpoint);
    let mut route = store::Route::from_graph(id, what, recipe.root.clone(), Graph { steps, provisional: false, page_origin: unbrowse_learn::graph::origin_of(&recipe.root) , ..Graph::default() }).ok_or("the body has no target step")?;
    if route.site != recipe.site || route.site != listing.site {
        return Err("the body calls another site than its listing names".into());
    }
    route.paging = recipe.paging.clone();
    for i in &mut route.inputs {
        i.options = recipe.params.iter().find(|p| p.name == i.name).map(|p| p.options.clone()).unwrap_or_default();
    }
    route.yours = false;
    route.listing = None;
    route.fetched = Some(store::Fetched {
        entry_id: format!("{:#x}", listing.entry()),
        route_id: listing.route_id.clone(),
        agent_id: listing.agent_id.clone(),
        content_id: listing.content_id.clone(),
        listed_as: listing.terms.description.clone(),
        fetched_at: store::now(),
    });
    // Someone else's body writes when any of its steps does, not only its target (`store::route_writes`).
    route.write = store::route_writes(&route);
    Ok(route)
}

/// Where bodies this node published or fetched are kept, by content identifier: the bytes it serves, and the cache it
/// runs from (R2.6: a version never changes, so a cached one is good as long as it is kept). The folder is bounded by
/// `storage_gb`: `share::trim` lets go of the bodies nobody here used lately once it is full.
fn bodies_dir() -> std::path::PathBuf {
    store::home().join("bodies")
}

fn body_path(content_id: &str) -> Option<std::path::PathBuf> {
    let hex = content_id.strip_prefix(HASH_PREFIX)?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| bodies_dir().join(format!("sha256-{hex}.json")))
}

/// Keeps a body's bytes under its identifier, once they are shown to be that body.
pub fn save_body(bytes: &[u8]) -> Result<String, String> {
    let id = content_id(bytes);
    let recipe: Recipe = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if canonical(&recipe) != bytes {
        return Err("only a body's canonical bytes are kept".into());
    }
    let path = body_path(&id).ok_or("no path for the body")?;
    unbrowse_files::private::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(id)
}

/// A kept body's bytes, if this node has them.
pub fn load_body(content_id: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(body_path(content_id)?).ok()?;
    (self::content_id(&bytes) == content_id).then_some(bytes)
}

/// A kept body's bytes as the file holds them, whether or not they still hash to its name: `recheck` says, where
/// [`load_body`] would call bytes that changed on disk a body the store let go of.
pub fn kept_bytes(content_id: &str) -> Option<Vec<u8>> {
    std::fs::read(body_path(content_id)?).ok()
}

/// Forgets a kept body's bytes. Gone already is fine.
pub fn drop_body(content_id: &str) {
    if let Some(path) = body_path(content_id) {
        let _ = std::fs::remove_file(path);
    }
}

/// A kept body was used at `at`: it was served to a caller that paid for it. The file's modified time is when the body
/// was last kept or served, so the store reads how recently each body was used from the files themselves, and a
/// restart, or another process of the node's, reads the same.
pub fn used_body(content_id: &str, at: std::time::SystemTime) {
    let Some(path) = body_path(content_id) else { return };
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(at);
    }
}

/// Every body file this node keeps, by content identifier: its size in bytes, and when it was last kept or served
/// (seconds). Read from the folder each time, never from a count kept beside it, so the accounting is right after a
/// restart, a crash or a file removed by hand. A file whose name isn't a body's is no body's and isn't counted.
pub fn kept_bodies() -> Vec<(String, u64, u64)> {
    let Ok(dir) = std::fs::read_dir(bodies_dir()) else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let hex = name.strip_prefix("sha256-")?.strip_suffix(".json")?;
            let content_id = format!("{HASH_PREFIX}{hex}");
            body_path(&content_id)?;
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            let at = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
            Some((content_id, meta.len(), at))
        })
        .collect()
}

#[cfg(test)]
mod tests;
