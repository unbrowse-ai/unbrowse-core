//! Which of the cookies a browser holds go where: read from its DevTools answer, each with the domain it was set
//! for, and sent to a host the way the browser itself would send it.

/// The cookies in the browser's `--json cookies get` answer: name, value and the domain each was set for.
pub fn cookies_of(answer: &str) -> Vec<(String, String, String)> {
    let v: serde_json::Value = serde_json::from_str(answer.trim()).unwrap_or_default();
    let list = v.pointer("/data/cookies").or_else(|| v.get("cookies")).and_then(|l| l.as_array()).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|c| Some((c["name"].as_str()?.to_string(), c["value"].as_str()?.to_string(), c["domain"].as_str().unwrap_or_default().to_string())))
        .filter(|(k, _, _)| !k.is_empty())
        .collect()
}

/// Whether the browser sends a cookie it holds under `domain` (as DevTools reports it) to `host`. A cookie set with a
/// Domain attribute is reported with a leading dot and goes to that domain and every name under it; one set without
/// (host-only) is reported bare and goes to exactly the host that set it, never to a name under it.
pub fn sent_to(domain: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let lower = domain.to_ascii_lowercase();
    match lower.strip_prefix('.') {
        Some(d) => !d.is_empty() && (host == d || host.ends_with(&format!(".{d}"))),
        None => !lower.is_empty() && host == lower,
    }
}

/// The cookies in the browser's `--json cookies get` answer that it would send to `host`. The browser holds every
/// frame's and every other site's cookies too; sent along, they swell a request past what the site accepts.
pub fn cookies_sent_to(answer: &str, host: &str) -> Vec<(String, String)> {
    cookies_of(answer).into_iter().filter(|(_, _, d)| sent_to(d, host)).map(|(k, v, _)| (k, v)).collect()
}

/// The reach of the cookies a browser holds for `host`, by name: those set for a whole domain (DevTools reports
/// them with the leading dot), so a caller can keep the `Domain` beside the jar's value and send the cookie where
/// this browser would — down the site, as far as the domain goes. A cookie set for one host alone is left out: its
/// host is the whole of its reach, and the jar alone says where it goes.
pub fn scopes_of(held: &[(String, String, String)], host: &str) -> std::collections::HashMap<String, String> {
    held.iter()
        .filter(|(_, _, d)| d.starts_with('.') && sent_to(d, host))
        .map(|(k, _, d)| (k.clone(), d.to_ascii_lowercase()))
        .collect()
}

/// A host's jar with the browser's cookies in it. The browser is the truth for cookies: those it would send to the
/// host are the jar's cookies, and any other name leaves (another site's, a frame's, one it has since dropped), so a
/// jar filled before cookies were scoped sheds what never belonged to it. What the host's routes mint that isn't a
/// cookie (`tokens`: header and body tokens) stays. A browser holding nothing changes nothing.
pub fn jar_with(
    jar: std::collections::BTreeMap<String, String>,
    held: &[(String, String, String)],
    host: &str,
    tokens: &std::collections::HashSet<String>,
) -> std::collections::BTreeMap<String, String> {
    if held.is_empty() {
        return jar;
    }
    let sent = |d: &str| sent_to(d, host);
    let mut out: std::collections::BTreeMap<String, String> = jar.into_iter().filter(|(k, _)| tokens.contains(k)).collect();
    out.extend(held.iter().filter(|(_, _, d)| sent(d)).map(|(k, v, _)| (k.clone(), v.clone())));
    out
}
