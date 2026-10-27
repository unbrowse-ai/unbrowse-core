//! Auth primitives: secret masking, signed-in markers, sign-in recipes and re-sign-in on
//! session expiry.
//!
//! A secret the agent typed during browsing (a password, a one-time code) is registered
//! here so every encoded form of it is masked before the value reaches a log, a route
//! description, or a model's context. A signed-in marker records how to check whether a
//! session is still alive. A sign-in recipe records the shape of a sign-in flow (fields and
//! their types, never the values themselves), so an expired session can be renewed by
//! replaying the recipe in the browser with values from the vault.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::replay::{Fetch, Request};

// ---------------------------------------------------------------------------
// 1. Secret masking
// ---------------------------------------------------------------------------

/// A registry of secret values and all their encoded forms. Each secret is pre-computed
/// in every form a page, a URL or a log can show it in; [`Secrets::mask`] replaces every
/// occurrence of every form with `[SECRET]`.
#[derive(Clone)]
pub struct Secrets {
    /// Each encoded form of every registered secret, longest first so a longer form is
    /// replaced before a shorter one that overlaps it.
    forms: Vec<String>,
}

impl Secrets {
    pub fn new() -> Self {
        Self { forms: Vec::new() }
    }

    /// Registers a secret value: pre-computes all encoded forms and adds them to the
    /// registry. Called once for each value the agent typed into a password or code
    /// field during browsing.
    pub fn register(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut new_forms = encoded_forms(value);
        new_forms.retain(|f| !f.is_empty() && !self.forms.contains(f));
        self.forms.extend(new_forms);
        // Longest first: a longer form must be replaced before a shorter sub-form.
        self.forms.sort_by(|a, b| b.len().cmp(&a.len()));
    }

    /// Replaces every occurrence of every registered form with `[SECRET]`.
    pub fn mask(&self, text: &str) -> String {
        let mut result = text.to_string();
        for form in &self.forms {
            // A simple iterative replacement; each form is searched in the current state
            // of the string so a replacement doesn't re-introduce a form from a different
            // secret.
            if result.contains(form.as_str()) {
                result = result.replace(form.as_str(), "[SECRET]");
            }
        }
        result
    }

    /// Whether the registry has any secrets registered.
    pub fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }
}

impl Default for Secrets {
    fn default() -> Self {
        Self::new()
    }
}

/// All the forms a page, a URL or a log can show `value` in. The same logic as the
/// privacy layer: as given, URL-encoded, form-encoded (`+` for space), base64, and
/// JSON-string-escaped (inner content of a JSON string, without the surrounding quotes).
fn encoded_forms(value: &str) -> Vec<String> {
    let mut forms = Vec::new();

    // As given.
    forms.push(value.to_string());

    // URL-encoded (percent-encoded, UTF-8).
    let url_encoded = percent_encoding::utf8_percent_encode(
        value,
        percent_encoding::NON_ALPHANUMERIC,
    )
    .to_string();
    forms.push(url_encoded);

    // Form-encoded: `+` for space, and the characters a form encoder percent-encodes.
    let form_encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("v", value)
        .finish();
    // Strip the leading "v=" to get just the encoded value.
    if let Some(encoded) = form_encoded.strip_prefix("v=") {
        forms.push(encoded.to_string());
    }

    // Base64-encoded.
    use base64::Engine;
    forms.push(base64::engine::general_purpose::STANDARD.encode(value.as_bytes()));

    // JSON-string-escaped: the inner content between the quotes of a JSON string.
    let json_string = serde_json::to_string(value).unwrap_or_default();
    if json_string.len() >= 2 {
        // Strip the surrounding double quotes.
        forms.push(json_string[1..json_string.len() - 1].to_string());
    }

    // Deduplicate: many of these are the same for simple ASCII values.
    forms.sort();
    forms.dedup();
    forms
}

/// Convenience: mask a string with a set of secret inputs. Called from capture and log
/// paths where the full [`Secrets`] registry is not threaded through.
pub fn mask(text: &str, secrets: &[crate::trace::Input]) -> String {
    let mut registry = Secrets::new();
    for input in secrets.iter().filter(|i| i.secret) {
        registry.register(&input.value);
    }
    registry.mask(text)
}

// ---------------------------------------------------------------------------
// 2. Signed-in marker
// ---------------------------------------------------------------------------

/// A marker that tells whether a session is still alive: a CSS selector present on
/// the signed-in page (and absent on the sign-in page), and/or a URL path the signed-in
/// session redirects to. The marker is checked by making a plain HTTP request with the
/// session's cookies and looking for the selector or path in the response.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedInMarker {
    /// A CSS selector that matches an element visible only when signed in, such as an
    /// account menu or a user avatar. `None` when the marker is path-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,

    /// A URL path the signed-in page lives at. The marker checks that a plain request
    /// to this path (with session cookies) returns a 200 that contains the selector.
    /// When the selector is `None`, a 200 at this path (rather than a redirect to a
    /// sign-in page) is the check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_path: Option<String>,

    /// A path the check opens before looking for the selector, when the selector is on
    /// a page other than the site's root (an account settings page, for instance).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_path: Option<String>,
}

/// What the checks of one marker saw. Four checks decide a marker, the way a host decides one: a page seen
/// signed out must not show it, the signed-in page must show it now, it must still show when the page is
/// loaded again, and another signed-in page must show it too when the check had one to try. A marker that
/// fails any of them proves nothing about the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerCheck {
    /// Whether a page fetched without the session's cookies shows the marker. `None` when no such page was
    /// fetched, or the marker could not be read there.
    pub signed_out: Option<bool>,
    /// Whether the signed-in page shows it with the session's cookies.
    pub signed_in_now: bool,
    /// Whether it still shows when the page is loaded again.
    pub fresh_load: bool,
    /// Another signed-in page, when the check had one to try.
    pub second_page: Option<bool>,
}

/// Why a marker is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerRefusal {
    /// A page seen signed out shows it too, so a signed-out page would pass for signed in.
    MatchesSignedOutPage,
    /// A marker with no selector that names the sign-in page itself: a signed-out run lands there too.
    IsLoginPath,
    /// The signed-in page does not show it with the session's cookies.
    NotSignedInNow,
    /// It showed on the first load and not on the next: it is not a property of the session.
    LostOnFreshLoad,
    /// Another signed-in page does not show it.
    MissingOnSecondPage,
}

/// What a check says about a marker it still accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerWarning {
    /// The selector's only distinguishing parts are class names a build tool or CSS-in-JS library made.
    ReliesOnGeneratedClasses,
    /// No signed-out page was fetched, so whether a signed-out page shows the marker is unknown.
    SignedOutPageUnchecked,
}

/// The check's verdict on a marker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerVerdict {
    pub accepted: bool,
    /// Every reason the check refuses it, in a fixed order; empty when accepted.
    pub refusals: Vec<MarkerRefusal>,
    pub warnings: Vec<MarkerWarning>,
}

/// A path alone, as a URL's pathname: `None` for text that is no URL at all. A trailing slash is not part of
/// the path, and the root stays `/`.
fn path_of(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let url = match raw.starts_with('/') {
        true => url::Url::parse(&format!("https://login.invalid{raw}")).ok()?,
        false => url::Url::parse(raw).ok()?,
    };
    let path = url.path().to_string();
    Some(match path.len() > 1 {
        true => path.trim_end_matches('/').to_string(),
        false => path,
    })
}

/// Whether two paths name the same page: the same segments in the same places, with any segment a caller says
/// may differ (`any_segments`, counted from the first segment after the leading slash) having to be present
/// rather than equal. A signed-out run lands on a page with the same shape as the recorded one, its own ids
/// where the recorded page had theirs.
fn path_matches(live: &str, recorded: &str, any_segments: &[usize]) -> bool {
    let parts = |path: &str| -> Vec<String> {
        match path.len() <= 1 {
            true => vec![path.to_string()],
            false => path.trim_end_matches('/').split('/').map(String::from).collect(),
        }
    };
    let (here, there) = (parts(live), parts(recorded));
    here.len() == there.len()
        && there.iter().enumerate().all(|(at, part)| match any_segments.iter().any(|&a| a + 1 == at) {
            true => !here[at].is_empty(),
            false => &here[at] == part,
        })
}

/// A class name a build tool or CSS-in-JS library made: a known prefix, or a last segment of five or more
/// letters and digits carrying digits.
fn generated_class(name: &str) -> bool {
    let prefixed = ["css-", "sc-", "jsx-", "emotion-", "styled-"]
        .iter()
        .any(|p| name.strip_prefix(p).is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())));
    if prefixed || name.strip_prefix("jss").is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())) {
        return true;
    }
    let last = name.split(['-', '_']).next_back().unwrap_or_default();
    if last.len() < 5 || !last.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let digits = last.chars().filter(char::is_ascii_digit).count();
    digits == last.len() || (digits >= 2 && digits < last.len())
}

/// The warning for a selector whose only distinguishing parts are generated class names: an attribute, an id,
/// a pseudo-class or a text pseudo anchors a selector; class names alone do not.
pub fn generated_class_warning(selector: &str) -> Option<MarkerWarning> {
    let chars: Vec<char> = selector.chars().collect();
    let (mut classes, mut anchored) = (Vec::new(), false);
    let (mut at, mut in_brackets, mut quote) = (0, false, None);
    while at < chars.len() {
        let c = chars[at];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            at += 1;
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '[' => (in_brackets, anchored) = (true, true),
            ']' => in_brackets = false,
            '#' => anchored = true,
            ':' => anchored = true,
            '.' if !in_brackets => {
                at += 1;
                let start = at;
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '-' || chars[at] == '_') {
                    at += 1;
                }
                classes.push(chars[start..at].iter().collect::<String>());
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    (!anchored && classes.iter().any(|c| generated_class(c))).then_some(MarkerWarning::ReliesOnGeneratedClasses)
}

/// The refusal for a marker with no selector that names the recorded sign-in page's own path: a signed-out run
/// lands there too, so a 200 there proves nothing.
fn login_path_refusal(marker: &SignedInMarker, login_path: Option<&str>) -> Option<MarkerRefusal> {
    if marker.selector.is_some() {
        return None;
    }
    let (login, path) = (path_of(login_path?)?, path_of(marker.url_path.as_deref()?)?);
    path_matches(&path, &login, &[]).then_some(MarkerRefusal::IsLoginPath)
}

/// The check's verdict on a marker: every refusal its checks give, in a fixed order, and its warnings.
pub fn verdict(marker: &SignedInMarker, check: &MarkerCheck, login_path: Option<&str>) -> MarkerVerdict {
    let refusals: Vec<MarkerRefusal> = [
        (check.signed_out == Some(true)).then_some(MarkerRefusal::MatchesSignedOutPage),
        login_path_refusal(marker, login_path),
        (!check.signed_in_now).then_some(MarkerRefusal::NotSignedInNow),
        (!check.fresh_load).then_some(MarkerRefusal::LostOnFreshLoad),
        (check.second_page == Some(false)).then_some(MarkerRefusal::MissingOnSecondPage),
    ]
    .into_iter()
    .flatten()
    .collect();
    let warnings: Vec<MarkerWarning> = [
        marker.selector.as_deref().and_then(generated_class_warning),
        (check.signed_out.is_none()).then_some(MarkerWarning::SignedOutPageUnchecked),
    ]
    .into_iter()
    .flatten()
    .collect();
    MarkerVerdict { accepted: refusals.is_empty(), refusals, warnings }
}

/// The page a marker names, on the site: its own path, else the account page, else the site's root.
fn marker_page(marker: &SignedInMarker, site: &str) -> Option<url::Url> {
    let path = marker.url_path.as_deref().or(marker.open_path.as_deref()).unwrap_or("/");
    url::Url::parse(&format!("https://{}{path}", site.trim_matches('/'))).ok()
}

/// Whether the page's answer shows the marker: it answered under 300, at the marker's own path when the marker
/// names one and has no selector, and with an element the selector matches when it has one.
fn shows(marker: &SignedInMarker, status: u16, body: &str) -> bool {
    if !(200..300).contains(&status) {
        return false;
    }
    match &marker.selector {
        Some(selector) => css_selector_matches(body, selector),
        None => true,
    }
}

/// Asks `fetch` for `page` with the session's cookies when `signed_in`, and says whether the answer shows the
/// marker. Redirects are not followed: the check asks where a page lands, so a page that moves is seen moving
/// rather than silently replaced by the sign-in page it moved to.
fn ask(fetch: &mut impl Fetch, page: &url::Url, cookie: &str, marker: &SignedInMarker, signed_in: bool) -> bool {
    let req = Request {
        method: "GET".into(),
        url: page.clone(),
        exchange: usize::MAX,
        headers: match signed_in && !cookie.is_empty() {
            true => vec![("cookie".into(), cookie.to_string())],
            false => Vec::new(),
        },
        body: None,
    };
    match fetch.fetch_unredirected(&req) {
        Ok(ex) => shows(marker, ex.status, ex.response_body.as_deref().unwrap_or_default()),
        Err(_) => false,
    }
}

/// Runs the checks on a marker, over the transport the call itself uses, so the check sees what the call sees.
/// Every request is a read: the check writes nothing to the site.
pub fn check_marker(marker: &SignedInMarker, cookies: &BTreeMap<String, String>, site: &str, fetch: &mut impl Fetch) -> MarkerCheck {
    let Some(page) = marker_page(marker, site) else {
        return MarkerCheck::default();
    };
    let cookie = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    // The signed-out page is the same page without the session's cookies: a marker a signed-out page shows proves
    // nothing, and a site that shows it to everyone fails here rather than passing every call.
    let signed_out = match page.scheme() == "https" {
        true => Some(ask(fetch, &page, &cookie, marker, false)),
        false => None,
    };
    let signed_in_now = ask(fetch, &page, &cookie, marker, true);
    let fresh_load = ask(fetch, &page, &cookie, marker, true);
    // Another signed-in page, when the marker names one that is not the page just checked.
    let second_page = marker
        .open_path
        .as_deref()
        .and_then(|p| url::Url::parse(&format!("https://{}{p}", site.trim_matches('/'))).ok())
        .filter(|second| second.path() != page.path())
        .map(|second| ask(fetch, &second, &cookie, marker, true));
    MarkerCheck { signed_out, signed_in_now, fresh_load, second_page }
}

/// Whether the session is still alive: the four checks, run over `fetch`, with any refusal failing the marker.
pub fn check_signed_in(marker: &SignedInMarker, cookies: &BTreeMap<String, String>, site: &str, login_path: Option<&str>, fetch: &mut impl Fetch) -> MarkerVerdict {
    let check = check_marker(marker, cookies, site, fetch);
    verdict(marker, &check, login_path)
}

/// Whether an HTML document contains a visible element matching the CSS selector. Uses the `scraper` crate for a
/// real CSS parse, falling back to a text search when the selector is too complex for the parser.
fn css_selector_matches(html: &str, selector: &str) -> bool {
    let document = scraper::Html::parse_document(html);
    match scraper::Selector::parse(selector) {
        Ok(sel) => document.select(&sel).any(|el| visible(&el)),
        // If the selector can't be parsed (Playwright-specific pseudo-classes, for instance), fall back to
        // checking whether the selector's text appears in the document.
        Err(_) => html.contains(selector),
    }
}

/// Whether an element could be seen, as far as a document read without layout can tell. An element counts as
/// hidden under a `hidden` attribute, an inline `display: none` or `visibility: hidden`, a hidden input, or
/// inside an element a page never renders. An element a stylesheet hides counts as visible: the check refuses a
/// good marker rather than pass a bad one.
fn visible(el: &scraper::ElementRef<'_>) -> bool {
    if el.value().attr("hidden").is_some() {
        return false;
    }
    if let Some(style) = el.value().attr("style") {
        let style = style.to_ascii_lowercase().replace(' ', "");
        if style.contains("display:none") || style.contains("visibility:hidden") {
            return false;
        }
    }
    if el.value().name() == "input" && el.value().attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")) {
        return false;
    }
    let mut at = el.parent();
    while let Some(node) = at {
        if let Some(parent) = scraper::ElementRef::wrap(node) {
            let name = parent.value().name();
            if matches!(name, "head" | "template" | "script" | "style" | "noscript") {
                return false;
            }
            if parent.value().attr("hidden").is_some() {
                return false;
            }
        }
        at = node.parent();
    }
    true
}

// ---------------------------------------------------------------------------
// 3. Sign-in recipe (value-free)
// ---------------------------------------------------------------------------

/// The type of a sign-in field: what the field asks for, never what was typed.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Username,
    Email,
    Password,
    Code,
    Phone,
    /// A recovery code, such as a backup code for two-factor.
    RecoveryCode,
    /// A security question's answer.
    SecurityAnswer,
}

/// One field in a sign-in step: the selector to find it, what it asks for, and how to
/// detect it as an OTP field.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecipeField {
    /// A CSS selector that locates the field on the page.
    pub selector: String,
    /// What the field asks for: its type, not its value.
    pub kind: FieldKind,
}

/// How the sign-in was rejected: a CSS selector for an error message element, a text
/// pattern the page shows, or both.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RejectionMarker {
    /// A CSS selector for the error message element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// A text the error message contains.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One step of a sign-in recipe: the fields to fill, the submit action, and how to
/// detect rejection. Corresponds to one screen of a multi-step sign-in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecipeStep {
    /// The page this step runs on: an absolute URL (origin and path).
    pub page: String,
    /// The fields the step fills, by selector and kind.
    pub fields: Vec<RecipeField>,
    /// A CSS selector for the submit button or action. `None` when the form submits on
    /// Enter in the last field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submit: Option<String>,
    /// How to detect a rejected sign-in on this step's page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejection_markers: Vec<RejectionMarker>,
}

/// A value-free sign-in recipe: the shape of a sign-in flow, recorded once and replayed
/// with values from the vault. Never holds a credential; only selectors, field types and
/// page URLs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignInRecipe {
    /// Recipe format version.
    pub version: u8,
    /// The steps of the sign-in, in order. Most sign-ins have one step (username +
    /// password on one page) or two (username, then password or code).
    pub steps: Vec<RecipeStep>,
    /// The marker that tells whether the sign-in worked.
    pub signed_in: SignedInMarker,
}

impl SignInRecipe {
    /// The current recipe format version.
    pub const VERSION: u8 = 1;

    /// Reads a recipe from a JSON file, if one exists and parses.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Writes the recipe to a JSON file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("no parent directory")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

/// The path to a site's recipe file: `~/.unbrowse/recipes/{site}.json`.
pub fn recipe_path(site: &str) -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".unbrowse/recipes")
        .join(format!("{site}.json"))
}

// ---------------------------------------------------------------------------
// OTP detection heuristics
// ---------------------------------------------------------------------------

/// Whether a field's attributes suggest it asks for a one-time code: the heuristics
/// from Pomerado's OTP detection, stated as properties of the field itself (no site
/// names).
///
/// A field is likely OTP when:
/// - `autocomplete` is `one-time-code`,
/// - its `name` or `id` contains `otp`, `code`, `verify`, `token`, `2fa` or `mfa`,
/// - it is a single-character `maxlength="1"` input in a row of similar inputs (the
///   split-code pattern).
pub fn looks_like_otp(attrs: &HashMap<String, String>) -> bool {
    // autocomplete="one-time-code" is the strongest signal.
    if attrs
        .get("autocomplete")
        .is_some_and(|v| v.eq_ignore_ascii_case("one-time-code"))
    {
        return true;
    }

    // Name or id containing OTP-like words.
    let otp_words = ["otp", "code", "verify", "token", "2fa", "mfa"];
    for key in ["name", "id"] {
        if let Some(value) = attrs.get(key) {
            let lower = value.to_ascii_lowercase();
            if otp_words.iter().any(|w| lower.contains(w)) {
                return true;
            }
        }
    }

    // Single-character input (the split-code pattern).
    if attrs.get("maxlength").is_some_and(|v| v == "1") {
        return true;
    }

    false
}

// ---------------------------------------------------------------------------
// 3a. The submission guard
// ---------------------------------------------------------------------------

/// The script that reads where a sign-in step's controls would send what is typed into them, before anything is
/// typed. It is given the step's selectors and answers with the page's origin and each control's destinations.
pub const SIGN_IN_GUARD_JS: &str = include_str!("sign_in_guard.js");

/// Where one of a sign-in step's controls would send what is typed into it, as the page reports it.
#[derive(Clone, Debug, Deserialize)]
pub struct ControlTarget {
    pub selector: String,
    /// Whether the page still holds an element the selector matches.
    pub found: bool,
    #[serde(default)]
    pub actions: Vec<Destination>,
}

/// One place a submission could go: a form's action and method, or a link's own address.
#[derive(Clone, Debug, Deserialize)]
pub struct Destination {
    /// `form` or `link`.
    pub kind: String,
    /// `get`, `post`, or `link`.
    pub method: String,
    pub action: String,
}

/// What the page said about a sign-in step's controls.
#[derive(Clone, Debug, Deserialize)]
pub struct SignInTargets {
    pub origin: String,
    pub targets: Vec<ControlTarget>,
}

/// Why a sign-in is refused before anything is typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefusedSignIn {
    /// The page no longer holds a control the recipe fills.
    ControlMissing(String),
    /// A control would send what is typed into it to another site: a lookalike form, or a page that has been
    /// changed since the sign-in was recorded.
    LeavesTheSite { selector: String, action: String },
    /// A control submits by GET, which puts a credential in an address, a history and a referrer.
    SendsTheSecretInTheAddress { selector: String, action: String },
}

/// Whether an action is a script that sends nothing: navigating to it puts no entry in an address and runs
/// nothing, so the page's own code does whatever submitting the form does.
fn sends_nothing(action: &str) -> bool {
    let text: String = action.chars().filter(|c| !c.is_whitespace()).collect();
    let head = text.get(.."javascript:".len()).unwrap_or_default();
    if !head.eq_ignore_ascii_case("javascript:") {
        return false;
    }
    let body = text["javascript:".len()..].trim_end_matches(';');
    matches!(body.to_ascii_lowercase().as_str(), "" | "void(0)" | "void(0,0)" | "returnfalse")
}

/// Whether `action` stays on the sign-in's own site. An empty action is the page itself, and a script that sends
/// nothing is the page's own code, so both stay. Any other address must be on the site the sign-in page is on,
/// or an origin the caller names (a site that deliberately signs in through another origin it has configured).
fn stays_on_site(action: &str, site: &str, exempt: &[String]) -> bool {
    let action = action.trim();
    if action.is_empty() || sends_nothing(action) {
        return true;
    }
    let Ok(url) = url::Url::parse(action) else {
        // An address that does not parse is not one this can vouch for.
        return false;
    };
    if exempt.iter().any(|e| url.as_str().starts_with(e.as_str())) {
        return true;
    }
    url.host_str().is_some_and(|h| crate::identity::same_site(h, site))
}

/// Refuses a sign-in whose controls would send what is typed into them off the site, or by GET, before anything
/// is typed: the difference between a recipe that types a password into its own site's form and one that types
/// it into a lookalike's.
pub fn guard_sign_in(targets: &SignInTargets, site: &str, exempt: &[String]) -> Result<(), RefusedSignIn> {
    for target in &targets.targets {
        if !target.found {
            return Err(RefusedSignIn::ControlMissing(target.selector.clone()));
        }
        for destination in &target.actions {
            if destination.method.eq_ignore_ascii_case("get") && !sends_nothing(&destination.action) {
                return Err(RefusedSignIn::SendsTheSecretInTheAddress {
                    selector: target.selector.clone(),
                    action: destination.action.clone(),
                });
            }
            if !stays_on_site(&destination.action, site, exempt) {
                return Err(RefusedSignIn::LeavesTheSite { selector: target.selector.clone(), action: destination.action.clone() });
            }
        }
    }
    Ok(())
}

/// The guard script with the step's selectors in it.
pub fn sign_in_guard_script(selectors: &[String]) -> String {
    let list = serde_json::to_string(selectors).unwrap_or_else(|_| "[]".into());
    SIGN_IN_GUARD_JS.replace("%SELECTORS%", &list)
}

/// Reads the page's report from the browser's answer to [`SIGN_IN_GUARD_JS`]: the script's own value, when the
/// answer is the script's result alone or wrapped in it.
pub fn read_sign_in_targets(answer: &str) -> Option<SignInTargets> {
    let value: serde_json::Value = serde_json::from_str(answer.trim()).ok()?;
    let reported = value.get("result").unwrap_or(&value);
    serde_json::from_value(reported.clone()).ok()
}

// ---------------------------------------------------------------------------
// 4. Re-sign-in from a recipe
// ---------------------------------------------------------------------------

/// Credentials from the vault, keyed by [`FieldKind`]. The caller resolves which vault
/// entry to use; this module only fills the recipe's fields with the values it is given.
pub type Vault = HashMap<FieldKind, String>;

/// A re-sign-in attempt's outcome.
#[derive(Debug)]
pub enum ReSignIn {
    /// The session was refreshed; the new cookies are here.
    Refreshed { cookies: BTreeMap<String, String> },
    /// No recipe exists for this site.
    NoRecipe,
    /// A recipe exists but no vault entry covers its fields.
    NoCredentials,
    /// The re-sign-in was attempted but the site rejected it (the rejection marker
    /// appeared, or the signed-in marker did not appear after submitting).
    Rejected,
    /// The sign-in's own page would send what is typed into it off the site, or by GET, so it was refused
    /// before anything was typed.
    Refused(RefusedSignIn),
    /// The browser could not complete the sign-in (a launch failure, a timeout, a page
    /// that doesn't match the recipe).
    BrowserError(String),
}

/// Attempts a re-sign-in for `site` using its recipe and the given vault, driving the
/// headless browser through the `browser` CLI path. Returns the new cookies on success.
///
/// The flow:
/// 1. Load the recipe from `~/.unbrowse/recipes/{site}.json`.
/// 2. For each step, open its page, fill each field with the vault's value for its kind,
///    and click submit.
/// 3. After the last step, check the signed-in marker.
/// 4. If signed in, harvest the browser's cookies and return them.
pub fn re_sign_in(
    site: &str,
    vault: &Vault,
    browser_path: &str,
    session_name: &str,
) -> ReSignIn {
    let recipe = match SignInRecipe::load(&recipe_path(site)) {
        Some(r) => r,
        None => return ReSignIn::NoRecipe,
    };

    // Check that the vault has a value for every field the recipe needs.
    for step in &recipe.steps {
        for field in &step.fields {
            if !vault.contains_key(&field.kind) {
                return ReSignIn::NoCredentials;
            }
        }
    }

    let ab = |args: &[&str]| -> Result<String, String> {
        let out = std::process::Command::new(browser_path)
            .args(["--session", session_name])
            .args(args)
            .output()
            .map_err(|e| format!("browser launch: {e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    };

    // Close any existing browser for a clean start.
    if let Err(e) = ab(&["close", "--all"]) {
        return ReSignIn::BrowserError(format!("close: {e}"));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));

    for step in &recipe.steps {
        // Open the step's page.
        if let Err(e) = ab(&["open", &step.page, "--headed"]) {
            return ReSignIn::BrowserError(format!("open {}: {e}", step.page));
        }
        std::thread::sleep(std::time::Duration::from_secs(3));

        // Where the page would send what is typed, read before anything is typed: a form that now posts to
        // another site, or a submission that would put a credential in an address, is refused here, so nothing
        // is typed into it at all.
        let selectors: Vec<String> = step.fields.iter().map(|f| f.selector.clone()).chain(step.submit.clone()).collect();
        let site = url::Url::parse(&step.page).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| site.to_string());
        match ab(&["eval", &sign_in_guard_script(&selectors)]) {
            Ok(answer) => match read_sign_in_targets(&answer) {
                Some(targets) => {
                    if let Err(refused) = guard_sign_in(&targets, &site, &[]) {
                        eprintln!("   [auth] sign-in refused before typing: {refused:?}");
                        return ReSignIn::Refused(refused);
                    }
                }
                // The page answered with something the guard could not read: the guard did not run, so a
                // submission it would have refused may still fire.
                None => return ReSignIn::BrowserError(format!("the sign-in guard's answer didn't read: {answer:.200}")),
            },
            Err(e) => return ReSignIn::BrowserError(format!("the sign-in guard couldn't run: {e}")),
        }

        // Fill each field.
        for field in &step.fields {
            let value = match vault.get(&field.kind) {
                Some(v) => v,
                None => return ReSignIn::NoCredentials,
            };
            if let Err(e) = ab(&["fill", &field.selector, value]) {
                return ReSignIn::BrowserError(format!(
                    "fill {}: {e}",
                    field.selector
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        // Submit: click the submit button, or press Enter if there is none.
        match &step.submit {
            Some(selector) => {
                if let Err(e) = ab(&["click", selector]) {
                    return ReSignIn::BrowserError(format!("click submit: {e}"));
                }
            }
            None => {
                if let Err(e) = ab(&["press", "Enter"]) {
                    return ReSignIn::BrowserError(format!("press Enter: {e}"));
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(3));

        // Check for rejection markers: if any appear, the sign-in failed.
        if !step.rejection_markers.is_empty() {
            let snapshot = ab(&["snapshot"]).unwrap_or_default();
            for marker in &step.rejection_markers {
                let rejected = match (&marker.selector, &marker.text) {
                    (Some(sel), _) => snapshot.contains(sel),
                    (_, Some(text)) => snapshot.contains(text),
                    _ => false,
                };
                if rejected {
                    eprintln!(
                        "   [auth] re-sign-in rejected at step {}",
                        step.page
                    );
                    return ReSignIn::Rejected;
                }
            }
        }
    }

    // After the last step, check the signed-in marker.
    if let Some(selector) = &recipe.signed_in.selector {
        let snapshot = ab(&["snapshot"]).unwrap_or_default();
        if !snapshot.contains(selector) {
            eprintln!("   [auth] signed-in marker not found after re-sign-in");
            return ReSignIn::Rejected;
        }
    }

    // Harvest the browser's cookies.
    let jar_json = match ab(&["--json", "cookies", "get"]) {
        Ok(j) => j,
        Err(e) => return ReSignIn::BrowserError(format!("cookies: {e}")),
    };

    let mut cookies = BTreeMap::new();
    for (name, value) in crate::mint::cookies_sent_to(&jar_json, site) {
        cookies.insert(name, value);
    }

    if cookies.is_empty() {
        eprintln!("   [auth] re-sign-in completed but no cookies harvested");
        return ReSignIn::BrowserError("no cookies after sign-in".into());
    }

    eprintln!("   [auth] re-sign-in succeeded, {} cookies harvested", cookies.len());
    ReSignIn::Refreshed { cookies }
}

// ---------------------------------------------------------------------------
// 5. Recording a recipe from a browsing session
// ---------------------------------------------------------------------------

/// Builds a sign-in recipe from the actions the agent took during browsing. Each `fill`
/// or `type` action into a password or code field is a recipe field; each distinct page
/// is a recipe step.
///
/// The recipe is value-free: it records the selector and kind of each field, never the
/// value that was typed.
pub fn record_recipe(
    session: &crate::session::Session,
    signed_in: SignedInMarker,
) -> Option<SignInRecipe> {
    let segments = session.segments();
    let mut steps: Vec<RecipeStep> = Vec::new();
    let mut current_page: Option<String> = None;

    for seg in &segments {
        let action = &seg.action;

        // A navigation starts a new step.
        if action.kind == "navigate" {
            if let Some(url) = &action.value {
                // Strip the URL to origin + path (no query or fragment).
                if let Ok(parsed) = url::Url::parse(url) {
                    let page = format!(
                        "{}://{}{}",
                        parsed.scheme(),
                        parsed.host_str().unwrap_or_default(),
                        parsed.path()
                    );
                    if current_page.as_deref() != Some(&page) {
                        current_page = Some(page.clone());
                        steps.push(RecipeStep {
                            page,
                            fields: Vec::new(),
                            submit: None,
                            rejection_markers: Vec::new(),
                        });
                    }
                }
            }
        }

        // A fill/type into a secret field is a recipe field.
        if matches!(action.kind.as_str(), "fill" | "type") && action.secret {
            let selector = match &action.selector {
                Some(s) => s.clone(),
                None => continue,
            };

            let kind = classify_field(&action.field, &selector);

            // Add to the current step, or create one if there is none yet.
            if steps.is_empty() {
                steps.push(RecipeStep {
                    page: String::new(),
                    fields: Vec::new(),
                    submit: None,
                    rejection_markers: Vec::new(),
                });
            }

            if let Some(step) = steps.last_mut() {
                step.fields.push(RecipeField { selector, kind });
            }
        }

        // A click after typing into secret fields is likely the submit.
        if action.kind == "click" {
            if let (Some(step), Some(selector)) = (steps.last_mut(), &action.selector) {
                if !step.fields.is_empty() && step.submit.is_none() {
                    step.submit = Some(selector.clone());
                }
            }
        }
    }

    // Only keep steps that have fields (the actual sign-in screens).
    steps.retain(|s| !s.fields.is_empty());

    if steps.is_empty() {
        return None;
    }

    Some(SignInRecipe {
        version: SignInRecipe::VERSION,
        steps,
        signed_in,
    })
}

/// Classifies a field by its name, selector and attributes. No site names: the heuristic
/// reads the field's own identity.
fn classify_field(field_name: &Option<String>, selector: &str) -> FieldKind {
    let text = format!(
        "{} {}",
        field_name.as_deref().unwrap_or_default(),
        selector
    )
    .to_ascii_lowercase();

    if text.contains("password") || text.contains("passwd") || text.contains("pwd") {
        return FieldKind::Password;
    }
    if text.contains("email") || text.contains("e-mail") {
        return FieldKind::Email;
    }
    if text.contains("phone") || text.contains("mobile") || text.contains("tel") {
        return FieldKind::Phone;
    }
    if text.contains("otp")
        || text.contains("code")
        || text.contains("verify")
        || text.contains("token")
        || text.contains("2fa")
        || text.contains("mfa")
        || text.contains("one-time")
    {
        return FieldKind::Code;
    }
    if text.contains("user") || text.contains("login") || text.contains("account") {
        return FieldKind::Username;
    }
    if text.contains("recovery") || text.contains("backup") {
        return FieldKind::RecoveryCode;
    }
    if text.contains("security") || text.contains("answer") || text.contains("question") {
        return FieldKind::SecurityAnswer;
    }

    // Default: a field in a sign-in flow with no other signal is most likely the
    // username or email.
    FieldKind::Username
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- Signed-in marker ---

    /// The server a marker check talks to, by path: what each page answers.
    struct Pages(Vec<(String, u16, String)>);

    impl Fetch for Pages {
        fn fetch(&mut self, req: &Request) -> Result<crate::trace::Exchange, crate::replay::ReplayError> {
            let path = req.url.path().to_string();
            let (status, body) = match self.0.iter().find(|(p, _, _)| *p == path) {
                Some((_, s, b)) => (*s, b.clone()),
                None => (404, String::new()),
            };
            Ok(crate::trace::Exchange {
                method: req.method.clone(),
                url: req.url.clone(),
                request_headers: req.headers.clone(),
                request_body: None,
                status,
                response_headers: Vec::new(),
                response_body: Some(body),
                response_mime: "text/html".into(),
                resource_type: Some("Document".into()),
                main_frame: Some(true),
            })
        }
    }

    /// The rule that makes a marker worth anything: a marker a page shows without the session is not a marker,
    /// and a session judged by one is not judged at all.
    #[test]
    fn a_marker_a_signed_out_page_shows_is_refused() {
        let marker = SignedInMarker { selector: Some("#account-menu".into()), url_path: Some("/account".into()), open_path: None };
        // The page shows the menu with and without the session: a signed-out visitor would pass for signed in.
        let mut pages = Pages(vec![("/account".into(), 200, r#"<div id="account-menu">Account</div>"#.into())]);
        let cookies = BTreeMap::from([("sid".to_string(), "abc".to_string())]);
        let verdict = check_signed_in(&marker, &cookies, "shop.example", Some("/login"), &mut pages);
        assert!(!verdict.accepted);
        assert_eq!(verdict.refusals, [MarkerRefusal::MatchesSignedOutPage]);
        // A page that shows it only to the session is a marker.
        let mut signed_in_only = SignedInOnly;
        let verdict = check_signed_in(&marker, &cookies, "shop.example", Some("/login"), &mut signed_in_only);
        assert!(verdict.accepted, "{verdict:?}");
        assert!(verdict.warnings.is_empty(), "{verdict:?}");
    }

    /// A page that shows the marker only when the request carries the session: the smallest honest server.
    struct SignedInOnly;

    impl Fetch for SignedInOnly {
        fn fetch(&mut self, req: &Request) -> Result<crate::trace::Exchange, crate::replay::ReplayError> {
            let sent = req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("cookie") && v.contains("sid="));
            let (status, body) = match (req.url.path(), sent) {
                ("/account", true) => (200, r#"<div id="account-menu">Account</div>"#.to_string()),
                ("/account", false) => (200, r#"<form action="/login">Sign in</form>"#.to_string()),
                _ => (404, String::new()),
            };
            Ok(crate::trace::Exchange {
                method: req.method.clone(),
                url: req.url.clone(),
                request_headers: req.headers.clone(),
                request_body: None,
                status,
                response_headers: Vec::new(),
                response_body: Some(body),
                response_mime: "text/html".into(),
                resource_type: Some("Document".into()),
                main_frame: Some(true),
            })
        }
    }

    /// A marker that shows once and not again is not a property of the session, so the check refuses it.
    #[test]
    fn a_marker_lost_on_a_fresh_load_is_refused() {
        let marker = SignedInMarker { selector: Some("#account-menu".into()), url_path: None, open_path: None };
        let check = MarkerCheck { signed_out: Some(false), signed_in_now: true, fresh_load: false, second_page: None };
        let judged = verdict(&marker, &check, None);
        assert_eq!(judged.refusals, [MarkerRefusal::LostOnFreshLoad]);
        // A path-only marker that names the sign-in page proves nothing: a signed-out run lands there too.
        let path_only = SignedInMarker { selector: None, url_path: Some("/login".into()), open_path: None };
        let check = MarkerCheck { signed_out: Some(false), signed_in_now: true, fresh_load: true, second_page: None };
        let judged = verdict(&path_only, &check, Some("https://shop.example/login"));
        assert_eq!(judged.refusals, [MarkerRefusal::IsLoginPath]);
        // A second signed-in page that does not show it refuses the marker too.
        let check = MarkerCheck { signed_out: Some(false), signed_in_now: true, fresh_load: true, second_page: Some(false) };
        assert_eq!(verdict(&marker, &check, None).refusals, [MarkerRefusal::MissingOnSecondPage]);
        // No signed-out page fetched: accepted, with the warning that says so.
        let check = MarkerCheck { signed_out: None, signed_in_now: true, fresh_load: true, second_page: None };
        let judged = verdict(&marker, &check, None);
        assert!(judged.accepted);
        assert_eq!(judged.warnings, [MarkerWarning::SignedOutPageUnchecked]);
    }

    /// A selector that only a generated class distinguishes breaks at the next build, and the check says so.
    #[test]
    fn a_selector_of_generated_classes_only_is_warned_about() {
        assert_eq!(generated_class_warning("div.css-1x2y3z"), Some(MarkerWarning::ReliesOnGeneratedClasses));
        assert_eq!(generated_class_warning(".sc-bdVaJa"), Some(MarkerWarning::ReliesOnGeneratedClasses));
        assert_eq!(generated_class_warning("div[data-testid='menu'] .css-1x2y3z"), None, "an attribute anchors it");
        assert_eq!(generated_class_warning("#account-menu"), None);
        assert_eq!(generated_class_warning(".account-menu"), None, "a hand-written class is not generated");
    }

    /// A hidden element does not count as showing, and neither does one in the head.
    #[test]
    fn a_marker_hidden_on_the_page_does_not_show() {
        assert!(!css_selector_matches(r#"<div id="menu" hidden>Account</div>"#, "#menu"));
        assert!(!css_selector_matches(r#"<div id="menu" style="display: none">Account</div>"#, "#menu"));
        assert!(!css_selector_matches(r#"<div hidden><span id="menu">Account</span></div>"#, "#menu"));
        assert!(css_selector_matches(r#"<div id="menu">Account</div>"#, "#menu"));
    }

    // --- Submission guard ---

    fn targets(origin: &str, actions: &[(&str, &str, &str)]) -> SignInTargets {
        SignInTargets {
            origin: origin.into(),
            targets: actions
                .iter()
                .map(|(selector, method, action)| ControlTarget {
                    selector: (*selector).into(),
                    found: true,
                    actions: vec![Destination { kind: "form".into(), method: (*method).into(), action: (*action).into() }],
                })
                .collect(),
        }
    }

    /// The guard that makes a recipe safe to replay: a sign-in that posts to another site is refused before a
    /// password is typed into it.
    #[test]
    fn a_sign_in_posting_to_another_site_is_refused_before_typing() {
        let page = targets(
            "https://shop.example",
            &[
                ("input#email", "post", "https://shop.example/session"),
                ("input#password", "post", "https://shop-example.login.example/collect"),
            ],
        );
        assert_eq!(
            guard_sign_in(&page, "shop.example", &[]),
            Err(RefusedSignIn::LeavesTheSite { selector: "input#password".into(), action: "https://shop-example.login.example/collect".into() })
        );
        // A lookalike on a hosting suffix is another site, not a subdomain of this one.
        let lookalike = targets("https://shop.example", &[("input#password", "post", "https://shop.example.evil.github.io/x")]);
        assert!(guard_sign_in(&lookalike, "shop.example", &[]).is_err());
        // The same site's own form passes, and so does one posted to an origin the site configured.
        let own = targets("https://shop.example", &[("input#password", "post", "https://shop.example/session")]);
        assert_eq!(guard_sign_in(&own, "shop.example", &[]), Ok(()));
        let configured = targets("https://shop.example", &[("input#password", "post", "https://signin.example-identity.test/flow")]);
        assert_eq!(guard_sign_in(&configured, "shop.example", &["https://signin.example-identity.test".into()]), Ok(()));
    }

    /// A submission by GET puts the password in an address, a history and a referrer, so it is refused; a
    /// script that does nothing sends nothing and is the page's own code.
    #[test]
    fn a_sign_in_submitted_by_get_is_refused() {
        let get = targets("https://shop.example", &[("input#password", "get", "https://shop.example/session")]);
        assert_eq!(
            guard_sign_in(&get, "shop.example", &[]),
            Err(RefusedSignIn::SendsTheSecretInTheAddress { selector: "input#password".into(), action: "https://shop.example/session".into() })
        );
        let script = targets("https://shop.example", &[("button#go", "get", "javascript:void(0)")]);
        assert_eq!(guard_sign_in(&script, "shop.example", &[]), Ok(()));
        // A control the page no longer holds is refused too: the recipe would type into nothing.
        let gone = SignInTargets {
            origin: "https://shop.example".into(),
            targets: vec![ControlTarget { selector: "input#password".into(), found: false, actions: Vec::new() }],
        };
        assert_eq!(guard_sign_in(&gone, "shop.example", &[]), Err(RefusedSignIn::ControlMissing("input#password".into())));
    }

    // --- Secret masking ---

    #[test]
    fn a_secret_is_masked_in_every_encoded_form() {
        let mut secrets = Secrets::new();
        secrets.register("p@ssw0rd!");

        // As given.
        assert_eq!(secrets.mask("token=p@ssw0rd!"), "token=[SECRET]");

        // URL-encoded.
        assert!(secrets.mask("token=p%40ssw0rd%21").contains("[SECRET]"));

        // Base64-encoded.
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode("p@ssw0rd!");
        assert!(secrets.mask(&format!("auth={b64}")).contains("[SECRET]"));

        // JSON-escaped: the inner content between quotes.
        let json_escaped = serde_json::to_string("p@ssw0rd!").unwrap();
        assert!(secrets.mask(&json_escaped).contains("[SECRET]"));
    }

    #[test]
    fn longer_forms_are_replaced_before_shorter_ones() {
        let mut secrets = Secrets::new();
        secrets.register("abc");
        secrets.register("abcdef");
        // "abcdef" should be replaced as a whole, not as "abc" + "def".
        let masked = secrets.mask("value=abcdef");
        assert_eq!(masked, "value=[SECRET]");
    }

    #[test]
    fn an_empty_secret_is_not_registered() {
        let mut secrets = Secrets::new();
        secrets.register("");
        assert!(secrets.is_empty());
    }

    #[test]
    fn mask_convenience_uses_secret_inputs() {
        let inputs = vec![
            crate::trace::Input::new("q", "lamp"),
            crate::trace::Input::secret("password", "s3cret"),
        ];
        let masked = mask("password=s3cret&q=lamp", &inputs);
        assert!(masked.contains("[SECRET]"));
        assert!(masked.contains("lamp"), "non-secret values are not masked");
    }

    // --- OTP heuristics ---

    #[test]
    fn autocomplete_one_time_code_is_otp() {
        let attrs = HashMap::from([("autocomplete".to_string(), "one-time-code".to_string())]);
        assert!(looks_like_otp(&attrs));
    }

    #[test]
    fn name_containing_otp_is_otp() {
        let attrs = HashMap::from([("name".to_string(), "otp_code".to_string())]);
        assert!(looks_like_otp(&attrs));
    }

    #[test]
    fn single_char_maxlength_is_otp() {
        let attrs = HashMap::from([("maxlength".to_string(), "1".to_string())]);
        assert!(looks_like_otp(&attrs));
    }

    #[test]
    fn a_plain_text_field_is_not_otp() {
        let attrs = HashMap::from([("name".to_string(), "username".to_string())]);
        assert!(!looks_like_otp(&attrs));
    }

    // --- Field classification ---

    #[test]
    fn a_password_field_is_classified_from_its_name() {
        assert_eq!(
            classify_field(&Some("Password".into()), "input#pass"),
            FieldKind::Password
        );
    }

    #[test]
    fn an_email_field_is_classified_from_its_selector() {
        assert_eq!(
            classify_field(&None, "input[type='email']"),
            FieldKind::Email
        );
    }

    #[test]
    fn an_otp_field_is_classified_as_code() {
        assert_eq!(
            classify_field(&Some("OTP Code".into()), "input#code"),
            FieldKind::Code
        );
    }

    // --- Recipe serialization ---

    #[test]
    fn a_recipe_round_trips_through_json() {
        let recipe = SignInRecipe {
            version: SignInRecipe::VERSION,
            steps: vec![RecipeStep {
                page: "https://shop.example/login".into(),
                fields: vec![
                    RecipeField {
                        selector: "input#email".into(),
                        kind: FieldKind::Email,
                    },
                    RecipeField {
                        selector: "input#password".into(),
                        kind: FieldKind::Password,
                    },
                ],
                submit: Some("button[type='submit']".into()),
                rejection_markers: vec![RejectionMarker {
                    selector: Some(".error-message".into()),
                    text: Some("Invalid credentials".into()),
                }],
            }],
            signed_in: SignedInMarker {
                selector: Some(".user-menu".into()),
                url_path: Some("/dashboard".into()),
                open_path: None,
            },
        };
        let json = serde_json::to_string(&recipe).unwrap();
        let parsed: SignInRecipe = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.version, recipe.version);
        assert_eq!(parsed.steps.len(), 1);
        assert_eq!(parsed.steps[0].fields.len(), 2);
        assert_eq!(parsed.steps[0].fields[0].kind, FieldKind::Email);
        assert_eq!(parsed.steps[0].fields[1].kind, FieldKind::Password);
    }
}
