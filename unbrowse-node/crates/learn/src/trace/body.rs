//! The data a response body carries: the JSON state a page embeds in its scripts, and an event stream's events.

/// Pulls the data out of a server-side-rendered page: many sites embed the
/// page's state as JSON inside `<script type="application/json">` tags (with
/// `/` escaped as `\u002F` so the blob stays script-safe). The largest such
/// blob is the page's data; a learned route's response is that JSON, not the
/// surrounding HTML.
pub fn embedded_json(body: &str) -> Option<String> {
    embedded_json_like(body, None)
}

/// An event stream's answer as JSON (`text/event-stream`, a search that sends its results as they come): the `data` of
/// each of its events that is JSON, in order, as one list. Read from the body's own shape, whatever its type says:
/// every line is a field of an event (`data:`, `event:`, `id:`, `retry:`) or a comment (`:`), and a blank line ends one.
/// None for any other body, and for a stream none of whose events holds JSON.
pub fn event_stream_json(body: &str) -> Option<serde_json::Value> {
    let lines: Vec<&str> = body.lines().map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let field = |l: &str| ["data:", "event:", "id:", "retry:", ":"].iter().any(|f| l.starts_with(f)) || ["data", "event", "id", "retry"].contains(&l);
    if !lines.iter().any(|l| l.starts_with("data")) || !lines.iter().all(|l| l.is_empty() || field(l)) {
        return None;
    }
    let mut events = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for l in lines.iter().chain(std::iter::once(&"")) {
        if l.is_empty() {
            if !data.is_empty() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&data.join("\n")) {
                    events.push(v);
                }
                data.clear();
            }
        } else if let Some(d) = l.strip_prefix("data") {
            let d = d.strip_prefix(':').unwrap_or(d);
            data.push(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    (!events.is_empty()).then_some(serde_json::Value::Array(events))
}

/// The page's JSON state blob shaped `like` (the answer a route recorded from this page): the blob that shares the
/// most top-level keys with it, else the largest. The largest isn't always the state: a search with no results
/// shrinks its state below a settings blob the page also carries, and that page is the route's answer all the same.
pub fn embedded_json_like(body: &str, like: Option<&serde_json::Value>) -> Option<String> {
    let keys: Vec<&String> = like.and_then(|l| l.as_object()).map(|o| o.keys().collect()).unwrap_or_default();
    if !keys.is_empty() {
        let shared = |c: &str| serde_json::from_str::<serde_json::Value>(c).ok().and_then(|v| v.as_object().map(|o| keys.iter().filter(|k| o.contains_key(k.as_str())).count())).unwrap_or(0);
        let best = json_blobs(body).into_iter().map(|c| (shared(c), c.len(), c)).filter(|(n, _, _)| *n > 0).max_by_key(|(n, len, _)| (*n, *len));
        if let Some((_, _, c)) = best {
            return Some(c.to_string());
        }
    }
    json_blobs(body).into_iter().max_by_key(|c| c.len()).map(String::from)
}

/// Each script on the page whose tag says it holds JSON, and that parses, in the page's order.
pub(super) fn json_blobs(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(start) = body[from..].find("<script") {
        let tag_start = from + start;
        let Some(tag_len) = body[tag_start..].find('>') else { break };
        let attrs = body[tag_start..tag_start + tag_len].to_ascii_lowercase();
        let content_start = tag_start + tag_len + 1;
        let Some(rel_end) = body[content_start..].find("</script>") else { break };
        // A state blob's tag says it holds JSON, whatever else it carries (`id="__NEXT_DATA__"` before or after).
        let json = attrs.contains(r#"type="application/json""#) || attrs.contains("type='application/json'");
        let candidate = &body[content_start..content_start + rel_end];
        if json && serde_json::from_str::<serde_json::Value>(candidate).is_ok() {
            out.push(candidate);
        }
        from = content_start + rel_end;
    }
    out
}

/// Whether `v` has at least half the top-level keys of `like`: the same kind of answer, as a replay weighs it.
pub fn shares_top_keys(v: &serde_json::Value, like: &serde_json::Value) -> bool {
    match (v.as_object(), like.as_object()) {
        (Some(o), Some(l)) if !l.is_empty() => l.keys().filter(|k| o.contains_key(k.as_str())).count() * 2 >= l.len(),
        _ => false,
    }
}
