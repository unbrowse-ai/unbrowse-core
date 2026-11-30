//! Programmatic PII and unorthodox-credential detection for the publishing boundary.
//!
//! Like `card`, this is not part of the pinned `unbrowse-detector/1` verifier set: it is what the publishing node runs
//! before listing a route body, sign-in recipe, or listing description (`recipe::leaks`, `recipe::of_route`,
//! `setups::shared`, `listing::publish`), so passwords, usernames, emails, phones, SSNs, IBANs, and unorthodox login
//! payloads never leave the machine.
//!
//! All rules are properties of the value or its field's name, never site or vendor names.

use std::sync::OnceLock;

use regex::bytes::Regex;
use serde_json::Value;

use crate::{card, exclude, keys};

/// The kind of PII or unorthodox credential found. Never carries the value itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Email,
    Phone,
    Credential,
    Ssn,
    Iban,
    PersonalField,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Email => "an email address",
            Kind::Phone => "a phone number",
            Kind::Credential => "a password or credential",
            Kind::Ssn => "a government ID / SSN",
            Kind::Iban => "a bank account number (IBAN)",
            Kind::PersonalField => "personal account information",
        }
    }
}

/// A PII or unorthodox-credential finding: its kind, never the value itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: Kind,
}

/// Split a field name into lowercase alphanumeric tokens, respecting `_`, `-`, `.`, `/`, spaces, and camelCase.
fn name_tokens(name: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            cur.push(c.to_ascii_lowercase());
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Tokens indicating a field is metadata/configuration/anti-forgery rather than holding a real credential or PII value.
const NON_SECRET_CONTEXT: &[&str] = &[
    "csrf", "xsrf", "nonce", "captcha", "recaptcha", "public", "publishable", "cursor", "page", "next", "continuation",
    "has", "is", "require", "requires", "required", "allow", "allowed", "enable", "enabled", "disable", "disabled",
    "reset", "forgot", "hint", "policy", "strength", "min", "max", "length", "len", "type", "kind", "format", "mode",
    "label", "placeholder", "error", "message", "msg", "title", "url", "uri", "path", "href", "redirect", "return",
    "callback", "method", "version", "count", "status", "state", "verified", "confirmed", "consent", "opt", "flag",
    "show", "hide", "visible", "autocomplete", "autofill", "remember", "expire", "expires", "ttl", "timeout",
];

/// Single tokens that identify a credential/password/PIN/OTP/CVV field.
const CREDENTIAL_TOKENS: &[&str] = &[
    "password", "passwd", "pwd", "pass", "passphrase", "passcode", "secret", "pin", "otp", "totp", "mfa",
    "cvv", "cvc", "csc", "credential", "credentials", "apikey", "accesskey", "accesstoken", "refreshtoken",
    "authtoken", "privatekey", "bearer",
];

/// Two-token combinations that identify a credential field (e.g. `security_code`, `auth_code`, `login_pw`, `api_key`).
const CREDENTIAL_PAIRS: &[(&str, &str)] = &[
    ("security", "code"),
    ("auth", "code"),
    ("access", "code"),
    ("verification", "code"),
    ("login", "pw"),
    ("user", "pw"),
    ("api", "key"),
    ("access", "key"),
    ("private", "key"),
    ("access", "token"),
    ("refresh", "token"),
    ("auth", "token"),
    ("session", "token"),
    ("session", "id"),
];

/// Single tokens that identify a non-secret personal PII field (email, username, phone, DOB, SSN, passport).
const PERSONAL_TOKENS: &[&str] = &[
    "email", "username", "phone", "mobile", "telephone", "tel", "cellphone", "whatsapp",
    "dob", "birthday", "birthdate", "ssn", "nric", "passport", "surname", "postcode", "zipcode",
];

/// Two-token combinations that identify a non-secret personal PII field.
const PERSONAL_PAIRS: &[(&str, &str)] = &[
    ("e", "mail"),
    ("user", "name"),
    ("login", "id"),
    ("account", "name"),
    ("phone", "number"),
    ("first", "name"),
    ("last", "name"),
    ("full", "name"),
    ("given", "name"),
    ("family", "name"),
    ("middle", "name"),
    ("birth", "date"),
    ("date", "birth"),
    ("tax", "id"),
    ("national", "id"),
    ("drivers", "license"),
    ("driver", "license"),
    ("street", "address"),
    ("home", "address"),
    ("billing", "address"),
    ("shipping", "address"),
    ("postal", "code"),
    ("zip", "code"),
];

fn has_pair(tokens: &[String], pairs: &[(&str, &str)]) -> bool {
    pairs.iter().any(|(a, b)| {
        tokens.windows(2).any(|w| w[0] == *a && w[1] == *b)
            || (tokens.iter().any(|t| t == a) && tokens.iter().any(|t| t == b))
    })
}

/// Whether a field's name indicates a secret/password/PIN/OTP/CVV that must NEVER hold a concrete constant value.
pub fn is_credential_field(name: &str) -> bool {
    let tokens = name_tokens(name);
    if tokens.is_empty() || tokens.iter().any(|t| NON_SECRET_CONTEXT.contains(&t.as_str())) {
        return false;
    }
    tokens.iter().any(|t| CREDENTIAL_TOKENS.contains(&t.as_str())) || has_pair(&tokens, CREDENTIAL_PAIRS)
}

/// Whether a field's name indicates non-secret personal identity/contact data (email, username, phone, name, address)
/// that may be safely auto-parameterized into a caller input when it sits in a request field.
pub fn is_personal_field(name: &str) -> bool {
    let tokens = name_tokens(name);
    if tokens.is_empty() || tokens.iter().any(|t| NON_SECRET_CONTEXT.contains(&t.as_str())) {
        return false;
    }
    tokens.iter().any(|t| PERSONAL_TOKENS.contains(&t.as_str())) || has_pair(&tokens, PERSONAL_PAIRS)
}

/// Values that are schema types, booleans, or template placeholders — never concrete personal data.
fn is_placeholder(v: &str) -> bool {
    let t = v.trim();
    if t.is_empty() {
        return true;
    }
    if (t.starts_with('{') && t.ends_with('}'))
        || (t.starts_with('<') && t.ends_with('>'))
        || (t.starts_with('[') && t.ends_with(']') && !t.contains('@'))
        || t.starts_with("${")
        || t.starts_with("vault:")
    {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "string" | "number" | "integer" | "float" | "boolean" | "bool" | "object" | "array" | "null" | "none" | "undefined" | "true" | "false" | "empty" | "unknown" | "n/a"
    ) {
        return true;
    }
    exclude::excluded(t.as_bytes())
}

fn email_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)(?:^|[^A-Za-z0-9._%+\-/])([A-Za-z0-9._%+\-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9\-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9\-]{0,61}[A-Za-z0-9])?)*\.[A-Za-z]{2,24})(?:$|[^A-Za-z0-9.\-])")
            .expect("email regex compiles")
    })
}

fn basic_auth_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)(?i:\bbasic)(?:[ \t]+|%20|\+)([A-Za-z0-9+/=_\-]{8,512})").expect("basic auth regex compiles")
    })
}

fn url_userinfo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?-u)https?://([^/\s:@"'<>]{1,128}):([^/\s:@"'<>]{1,128})@[^\s/"'<>]+"#).expect("userinfo regex compiles")
    })
}

fn phone_intl_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Requires a leading '+' followed by country code + separator + grouped digits (7-15 total digits),
        // or parenthesized area code like (415) 555-2671. Avoids dates, timestamps, versions, and IDs.
        Regex::new(r"(?-u)(?:^|[^\dA-Za-z])(\+[1-9]\d{0,2}[\s.\-]\(?\d{1,4}\)?(?:[\s.\-]\d{2,5}){1,4}|\(\d{3}\)[\s.\-]\d{3}[\s.\-]\d{4})(?:$|[^\dA-Za-z])")
            .expect("phone regex compiles")
    })
}

fn ssn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)(?:^|[^A-Za-z0-9\-])(\d{3})-(\d{2})-(\d{4})(?:$|[^A-Za-z0-9\-])").expect("ssn regex compiles")
    })
}

fn iban_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)\b([A-Z]{2}\d{2}[A-Z0-9]{11,30})\b").expect("iban regex compiles")
    })
}

fn graphql_arg_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?-u)\b([A-Za-z_][A-Za-z0-9_]{0,48})\s*:\s*"([^"\\]{1,512})""#).expect("graphql arg regex compiles")
    })
}

fn xml_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)<([A-Za-z_][A-Za-z0-9_:\-]{0,48})[^>]*>([^<]{1,512})</([A-Za-z_][A-Za-z0-9_:\-]{0,48})>")
            .expect("xml tag regex compiles")
    })
}

fn valid_iban(candidate: &str) -> bool {
    if !(15..=34).contains(&candidate.len()) {
        return false;
    }
    // ISO 7064 Mod 97-10: move first 4 chars to end, convert A-Z to 10-35, remainder mod 97 == 1.
    let mut rem: u32 = 0;
    for b in candidate.bytes().skip(4).chain(candidate.bytes().take(4)) {
        match b {
            b'0'..=b'9' => rem = (rem * 10 + u32::from(b - b'0')) % 97,
            b'A'..=b'Z' => {
                let v = u32::from(b - b'A' + 10);
                rem = (rem * 100 + v) % 97;
            }
            _ => return false,
        }
    }
    rem == 1
}

fn valid_ssn(area: &str, group: &str, serial: &str) -> bool {
    let (Ok(a), Ok(g), Ok(s)) = (area.parse::<u16>(), group.parse::<u16>(), serial.parse::<u16>()) else {
        return false;
    };
    a != 0 && a != 666 && a < 900 && g != 0 && s != 0
}

fn has_valid_basic_auth(text: &str) -> bool {
    for cap in basic_auth_re().captures_iter(text.as_bytes()) {
        let Some(m) = cap.get(1) else { continue };
        let Some(decoded) = keys::b64url(m.as_bytes()) else { continue };
        let Ok(s) = std::str::from_utf8(&decoded) else { continue };
        if let Some((u, p)) = s.split_once(':') {
            if !u.is_empty() && !p.is_empty() && u.chars().all(|c| !c.is_control()) && p.chars().all(|c| !c.is_control()) && !is_placeholder(p) {
                return true;
            }
        }
    }
    false
}

/// Scans plain text for value-based PII and unorthodox credentials (regardless of field name).
fn scan_text_values(text: &str) -> Option<Hit> {
    let bytes = text.as_bytes();
    if has_valid_basic_auth(text) {
        return Some(Hit { kind: Kind::Credential });
    }
    if let Some(cap) = url_userinfo_re().captures(bytes) {
        let u = cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()).unwrap_or_default();
        let p = cap.get(2).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()).unwrap_or_default();
        if !is_placeholder(u) && !is_placeholder(p) {
            return Some(Hit { kind: Kind::Credential });
        }
    }
    if let Some(cap) = email_re().captures(bytes) {
        let addr = cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()).unwrap_or_default();
        if !is_placeholder(addr) {
            return Some(Hit { kind: Kind::Email });
        }
    }
    if let Some(cap) = phone_intl_re().captures(bytes) {
        let raw = cap.get(1).map(|m| m.as_bytes()).unwrap_or_default();
        let digits = raw.iter().filter(|b| b.is_ascii_digit()).count();
        if (7..=15).contains(&digits) {
            return Some(Hit { kind: Kind::Phone });
        }
    }
    for cap in ssn_re().captures_iter(bytes) {
        let (Some(a), Some(g), Some(s)) = (
            cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
            cap.get(2).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
            cap.get(3).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
        ) else {
            continue;
        };
        if valid_ssn(a, g, s) {
            return Some(Hit { kind: Kind::Ssn });
        }
    }
    for cap in iban_re().captures_iter(bytes) {
        let Some(m) = cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()) else { continue };
        if valid_iban(m) {
            return Some(Hit { kind: Kind::Iban });
        }
    }
    // GraphQL inline arguments: `mutation { login(password: "hunter2") }`
    for cap in graphql_arg_re().captures_iter(bytes) {
        let (Some(k), Some(v)) = (
            cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
            cap.get(2).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
        ) else {
            continue;
        };
        if let Some(hit) = check_named_value(k, v) {
            return Some(hit);
        }
    }
    // XML/SOAP tags: `<password>hunter2</password>`
    for cap in xml_tag_re().captures_iter(bytes) {
        let (Some(open), Some(val), Some(close)) = (
            cap.get(1).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
            cap.get(2).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
            cap.get(3).and_then(|m| std::str::from_utf8(m.as_bytes()).ok()),
        ) else {
            continue;
        };
        let open_local = open.rsplit(':').next().unwrap_or(open);
        let close_local = close.rsplit(':').next().unwrap_or(close);
        if open_local.eq_ignore_ascii_case(close_local) {
            if let Some(hit) = check_named_value(open_local, val) {
                return Some(hit);
            }
        }
    }
    None
}

fn check_named_value(name: &str, value: &str) -> Option<Hit> {
    let trimmed = value.trim();
    if is_placeholder(trimmed) {
        return None;
    }
    if is_credential_field(name) {
        return Some(Hit { kind: Kind::Credential });
    }
    if is_personal_field(name) {
        let tokens = name_tokens(name);
        if tokens.iter().any(|t| matches!(t.as_str(), "phone" | "mobile" | "telephone" | "tel" | "cellphone" | "whatsapp")) {
            let digits = trimmed.bytes().filter(u8::is_ascii_digit).count();
            if (7..=15).contains(&digits) {
                return Some(Hit { kind: Kind::Phone });
            }
        }
        if tokens.iter().any(|t| matches!(t.as_str(), "email" | "mail")) && trimmed.contains('@') {
            return Some(Hit { kind: Kind::Email });
        }
        if tokens.iter().any(|t| matches!(t.as_str(), "ssn" | "nric" | "passport")) {
            return Some(Hit { kind: Kind::Ssn });
        }
        return Some(Hit { kind: Kind::PersonalField });
    }
    None
}

/// Whether one fixed value under `name` (header, query, form, JSON key, multipart part) carries PII or a credential.
pub fn value_is_pii(name: &str, value: &str) -> Option<Hit> {
    if let Some(hit) = check_named_value(name, value) {
        return Some(hit);
    }
    if let Some(hit) = scan_text_values(value) {
        return Some(hit);
    }
    // Check decoded forms of the single value (base64, percent, unicode escapes, hex, nested JSON)
    let t = value.trim_start();
    if (t.starts_with('{') || t.starts_with('[')) && serde_json::from_str::<Value>(t).is_ok() {
        if let Some(hit) = find_anywhere(t.as_bytes()) {
            return Some(hit);
        }
    }
    for decoded in card::decodings(value) {
        if let Some(hit) = scan_text_values(&decoded) {
            return Some(hit);
        }
        let dt = decoded.trim_start();
        if dt.starts_with('{') || dt.starts_with('[') {
            if let Ok(inner) = serde_json::from_str::<Value>(dt) {
                if let Some(hit) = walk_json(&inner, 0) {
                    return Some(hit);
                }
            }
        }
    }
    None
}

fn loc_key_name(loc: &Value) -> Option<String> {
    match loc.get("key")? {
        Value::String(k) => Some(k.rsplit('/').next().unwrap_or(k).to_string()),
        Value::Array(xs) => {
            // Loc::Part(name, pointer): prefer the JSON pointer's last key if non-empty, else the part name.
            let pointer = xs.get(1).and_then(|x| x.as_str()).unwrap_or_default();
            if !pointer.is_empty() {
                Some(pointer.rsplit('/').next().unwrap_or(pointer).to_string())
            } else {
                xs.first().and_then(|x| x.as_str()).map(str::to_string)
            }
        }
        _ => None,
    }
}

fn walk_json(v: &Value, depth: usize) -> Option<Hit> {
    if depth > 32 {
        return None;
    }
    match v {
        Value::Object(m) => {
            // RecipeField shape: {"from": {"source": "constant", "value": "..."}, "loc": {"in": "...", "key": "..."}}
            if let (Some(loc), Some(from)) = (m.get("loc"), m.get("from")) {
                if let Some(Value::String(val)) = from.get("value") {
                    if let Some(name) = loc_key_name(loc) {
                        if let Some(hit) = value_is_pii(&name, val) {
                            return Some(hit);
                        }
                    }
                }
            }
            for (k, x) in m {
                // Skip recipe schema metadata keys whose values are field names or schema types, not user payloads.
                if matches!(k.as_str(), "response" | "response_shape" | "types" | "params") {
                    // Still scan response_shape KEYS for dynamic PII (e.g. {"alice@corp.com": {...}})
                    if matches!(k.as_str(), "response" | "response_shape") {
                        if let Some(hit) = scan_shape_keys(x, depth + 1) {
                            return Some(hit);
                        }
                    }
                    continue;
                }
                match x {
                    Value::String(s) => {
                        // A Recipe's `body` field is a JSON-encoded Body template (`{"kind":"json","template":...}`):
                        // unwrap and walk it structurally rather than treating `"body"` as a literal key.
                        let trimmed = s.trim_start();
                        if (trimmed.starts_with('{') || trimmed.starts_with('[')) && depth < 32 {
                            if let Ok(inner) = serde_json::from_str::<Value>(trimmed) {
                                if let Some(hit) = walk_json(&inner, depth + 1) {
                                    return Some(hit);
                                }
                                continue;
                            }
                        }
                        if let Some(hit) = value_is_pii(k, s) {
                            return Some(hit);
                        }
                        // Query-string pairs embedded inside a string (e.g. URL query or form-encoded string)
                        if let Some(q) = s.split_once('?').map(|(_, q)| q) {
                            for kv in q.split(['&', '#']) {
                                if let Some((qk, qv)) = kv.split_once('=') {
                                    if let Some(hit) = value_is_pii(qk, qv) {
                                        return Some(hit);
                                    }
                                }
                            }
                        }
                    }
                    Value::Number(n) => {
                        if let Some(hit) = check_named_value(k, &n.to_string()) {
                            return Some(hit);
                        }
                    }
                    other => {
                        if let Some(hit) = walk_json(other, depth + 1) {
                            return Some(hit);
                        }
                    }
                }
            }
            None
        }
        Value::Array(xs) => {
            // Body::Form serializes fields as `[["key", "value"], ...]`
            if xs.len() == 2 {
                if let (Some(Value::String(k)), Some(Value::String(val))) = (xs.first(), xs.get(1)) {
                    if let Some(hit) = value_is_pii(k, val) {
                        return Some(hit);
                    }
                }
            }
            xs.iter().find_map(|x| walk_json(x, depth + 1))
        }
        Value::String(s) => {
            let trimmed = s.trim_start();
            if (trimmed.starts_with('{') || trimmed.starts_with('[')) && depth < 32 {
                if let Ok(inner) = serde_json::from_str::<Value>(trimmed) {
                    if let Some(hit) = walk_json(&inner, depth + 1) {
                        return Some(hit);
                    }
                }
            }
            scan_text_values(s)
        }
        _ => None,
    }
}

/// Scans keys of a response shape for dynamic PII (e.g., an API returning `{"alice@corp.com": {"id": "number"}}`).
fn scan_shape_keys(v: &Value, depth: usize) -> Option<Hit> {
    if depth > 32 {
        return None;
    }
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if let Some(hit) = scan_text_values(k) {
                    return Some(hit);
                }
                if let Some(hit) = scan_shape_keys(x, depth + 1) {
                    return Some(hit);
                }
            }
            None
        }
        Value::Array(xs) => xs.iter().find_map(|x| scan_shape_keys(x, depth + 1)),
        _ => None,
    }
}

/// Whether `bytes` carry any PII or unorthodox credential, raw or decoded (percent, unicode/HTML escapes, base64, hex,
/// nested JSON strings, GraphQL inline args, XML tags, Basic auth).
pub fn find_anywhere(bytes: &[u8]) -> Option<Hit> {
    let text = String::from_utf8_lossy(bytes);
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        if let Some(hit) = walk_json(&v, 0) {
            return Some(hit);
        }
    } else if let Some(hit) = scan_text_values(&text) {
        return Some(hit);
    }
    // Scan decoded layers for encoded/obfuscated PII or credentials
    for decoded in card::decodings(&text) {
        if let Some(hit) = scan_text_values(&decoded) {
            return Some(hit);
        }
        let dt = decoded.trim_start();
        if dt.starts_with('{') || dt.starts_with('[') {
            if let Ok(inner) = serde_json::from_str::<Value>(dt) {
                if let Some(hit) = walk_json(&inner, 0) {
                    return Some(hit);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_short_and_unorthodox_passwords() {
        // Short human password under "password" (bypasses unbrowse-detector/1 MIN_VALUE=20)
        assert_eq!(value_is_pii("password", "hunter2").map(|h| h.kind), Some(Kind::Credential));
        assert_eq!(value_is_pii("pwd", "MyPass12!").map(|h| h.kind), Some(Kind::Credential));
        assert_eq!(value_is_pii("passphrase", "correct horse battery staple").map(|h| h.kind), Some(Kind::Credential));
        assert_eq!(value_is_pii("pin", "4829").map(|h| h.kind), Some(Kind::Credential));
        assert_eq!(value_is_pii("otp", "123456").map(|h| h.kind), Some(Kind::Credential));
        assert_eq!(value_is_pii("cvv", "842").map(|h| h.kind), Some(Kind::Credential));
        // Template placeholders and booleans are not credentials
        assert_eq!(value_is_pii("password", ""), None);
        assert_eq!(value_is_pii("password", "{password}"), None);
        assert_eq!(value_is_pii("has_password", "true"), None);
        // Public CSRF/nonce fields remain allowed
        assert_eq!(value_is_pii("csrf_token", "abc123"), None);
    }

    #[test]
    fn catches_unorthodox_login_payload_formats() {
        // Basic auth in a non-Authorization JSON field
        let basic = br#"{"steps":[{"body":"{\"auth\":\"Basic YWxpY2VAY29ycC5jb206aHVudGVyMg==\"}"}]}"#;
        assert_eq!(find_anywhere(basic).map(|h| h.kind), Some(Kind::Credential));

        // GraphQL inline login mutation
        let gql = br#"{"query":"mutation { login(email: \"alice@corp.com\", password: \"hunter2\") { token } }"}"#;
        assert!(find_anywhere(gql).is_some(), "GraphQL inline login must be caught");

        // Double-encoded JSON string payload
        let nested = br#"{"payload":"{\"u\":\"alice@corp.com\",\"pwd\":\"MySecret12!\"}"}"#;
        assert!(find_anywhere(nested).is_some(), "double-encoded JSON login must be caught");

        // Base64-encoded JSON login payload ({"user":"alice@corp.com","pass":"hunter2"})
        let b64 = br#"{"blob":"eyJ1c2VyIjoiYWxpY2VAY29ycC5jb20iLCJwYXNzIjoiaHVudGVyMiJ9"}"#;
        assert!(find_anywhere(b64).is_some(), "base64-encoded JSON login must be caught");

        // XML/SOAP login payload
        let xml = br#"<login><username>alice@corp.com</username><password>hunter2</password></login>"#;
        assert!(find_anywhere(xml).is_some(), "XML login payload must be caught");

        // URL with embedded userinfo credentials
        let userinfo = br#"{"url":"https://alice:hunter2@api.shop.example/v1/login"}"#;
        assert_eq!(find_anywhere(userinfo).map(|h| h.kind), Some(Kind::Credential));
    }

    #[test]
    fn catches_emails_phones_ssns_and_ibans() {
        assert_eq!(find_anywhere(br#"{"contact":"alice.smith@company.co.uk"}"#).map(|h| h.kind), Some(Kind::Email));
        assert_eq!(find_anywhere(br#"{"note":"call +1-415-555-0199 now"}"#).map(|h| h.kind), Some(Kind::Phone));
        assert_eq!(find_anywhere(br#"{"tel":"+65 9123 4567"}"#).map(|h| h.kind), Some(Kind::Phone));
        assert_eq!(find_anywhere(br#"{"id":"123-45-6789"}"#).map(|h| h.kind), Some(Kind::Ssn));
        assert_eq!(find_anywhere(br#"{"iban":"GB82WEST12345698765432"}"#).map(|h| h.kind), Some(Kind::Iban));
        // Invalid IBAN check digits must not false-positive
        assert_eq!(find_anywhere(br#"{"code":"GB00WEST12345698765432"}"#), None);
    }

    #[test]
    fn avoids_false_positives_on_normal_route_recipes() {
        let clean = br#"{"endpoint":"https://api.shop.example/v1/items?q={q}","format":"unbrowse.recipe/1","method":"GET","params":[{"name":"q","secret":false,"type":"string"}],"response":{"items":[{"created_at":"string","id":"number","price":"number"}]},"root":"https://shop.example/search","session":"none","site":"api.shop.example","steps":[{"body":"{\"kind\":\"json\",\"template\":{\"limit\":20,\"page\":1,\"sort\":\"price\",\"version\":\"2026-11-30\"},\"types\":{}}","exchange":0,"fields":[{"from":{"seen_in":null,"source":"constant","value":"20"},"loc":{"in":"json","key":"/limit"}},{"from":{"seen_in":null,"source":"constant","value":"2026-11-30"},"loc":{"in":"json","key":"/version"}},{"from":{"name":"q","source":"param"},"loc":{"in":"query","key":"q"}}],"method":"GET","needs_browser":false,"response_shape":{"items":[{"id":"number"}]},"sets_cookie":false,"status":200,"url":"https://api.shop.example/v1/items?q={q}"}],"write":false}"#;
        assert_eq!(find_anywhere(clean), None, "clean recipe must not be flagged");
    }
}
