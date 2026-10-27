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

/// Checks whether the session is still alive by making a plain HTTP request with the
/// session's cookies and looking for the marker in the response.
///
/// Returns `true` when the marker is found: the session is alive. Returns `false` when
/// the session is expired, the marker is absent, or the request fails.
pub fn check_signed_in(
    marker: &SignedInMarker,
    cookies: &BTreeMap<String, String>,
    site: &str,
) -> bool {
    // Build the check URL: the marker's open_path or url_path, on the site's origin.
    let path = marker
        .open_path
        .as_deref()
        .or(marker.url_path.as_deref())
        .unwrap_or("/");
    let url = format!("https://{site}{path}");
    let Ok(url) = url::Url::parse(&url) else {
        return false;
    };

    // Build the cookie header from the session's cookies.
    let cookie_header: String = cookies
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");

    // Make the request.
    let client = match reqwest::blocking::Client::builder()
        .user_agent(concat!("unbrowse-node/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };

    let response = match client
        .get(url.as_str())
        .header("cookie", &cookie_header)
        .send()
    {
        Ok(r) => r,
        Err(_) => return false,
    };

    // A redirect to a sign-in page or a non-200 means the session is gone.
    if !response.status().is_success() {
        return false;
    }

    // If the marker has a url_path, check that the final URL's path matches it
    // (the server didn't redirect us away to a sign-in page).
    if let Some(expected_path) = &marker.url_path {
        let final_url = response.url();
        let final_path = final_url.path();
        // The path must start with the expected path (trailing slashes and query
        // parameters are allowed).
        if !final_path.starts_with(expected_path.as_str()) {
            return false;
        }
    }

    // If there is no selector, a 200 at the right path is enough.
    let Some(selector) = &marker.selector else {
        return true;
    };

    // Check for the selector in the response body. A simple substring search on the
    // CSS selector's text content (the element's inner text or an attribute value)
    // would miss most cases. Instead, parse the HTML and look for the selector.
    let body = match response.text() {
        Ok(b) => b,
        Err(_) => return false,
    };

    css_selector_matches(&body, selector)
}

/// Whether an HTML document contains an element matching the CSS selector. Uses the
/// `scraper` crate for a real CSS parse, falling back to a text search when the
/// selector is too complex for the parser.
fn css_selector_matches(html: &str, selector: &str) -> bool {
    let document = scraper::Html::parse_document(html);
    match scraper::Selector::parse(selector) {
        Ok(sel) => document.select(&sel).next().is_some(),
        // If the selector can't be parsed (Playwright-specific pseudo-classes, for
        // instance), fall back to checking whether the selector's text appears in the
        // document as a simple heuristic.
        Err(_) => html.contains(selector),
    }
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
