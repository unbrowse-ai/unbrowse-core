//! MCP over Streamable HTTP, answered as plain JSON: the same primitives as tools.

use super::*;

// ---- MCP (Streamable HTTP, answered as plain JSON) ----

/// The MCP tools: the primitives, as MCP lists them.
pub(super) fn tools() -> Value {
    Value::Array(PRIMITIVES.iter().map(|p| json!({ "name": p.tool, "description": p.description, "inputSchema": (p.schema)() })).collect())
}

/// A tool's object of values, each as a string (a number sent bare is its text).
pub(super) fn strings(v: Option<&Value>) -> HashMap<String, String> {
    decoded(v)
        .as_ref()
        .and_then(|i| i.as_object())
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect())
        .unwrap_or_default()
}

/// The MCP session a client opened (`Mcp-Session-Id`, issued at `initialize`), joined to a session the agent named:
/// the browsing session its tools run in (`browse_session`).
pub(super) fn in_mcp_session(headers: &HeaderMap, mut args: Value) -> Value {
    let Some(mcp) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()) else { return args };
    let named = text_arg(&args, "session");
    let session = if named.trim().is_empty() { format!("mcp:{mcp}") } else { format!("mcp:{mcp}/{}", named.trim()) };
    if let Some(o) = args.as_object_mut() {
        o.insert("session".into(), json!(session));
    }
    args
}

/// A fresh MCP session id: what each client that connects is told at `initialize` and sends on every request after.
pub(super) fn new_mcp_session() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS gives no randomness");
    hex::encode(bytes)
}

pub(super) async fn mcp(State(node): State<Arc<Node>>, headers: HeaderMap, Json(msg): Json<Value>) -> axum::response::Response {
    use axum::response::IntoResponse;
    // Every client gets its own session at `initialize`, and its browsing runs in a tab of its own (`in_mcp_session`).
    let fresh = msg.get("method").and_then(|m| m.as_str()) == Some("initialize") && msg.get("id").is_some();
    let answer = mcp_answer(node, &headers, msg).await;
    if fresh {
        let sid = new_mcp_session();
        return ([(axum::http::HeaderName::from_static("mcp-session-id"), sid)], answer).into_response();
    }
    answer.into_response()
}

/// The picture a tool's reply carries, as bytes for an MCP image block: only the reply of the tool that takes pictures
/// (`unbrowse_challenge`, whose `image` is the file it just wrote for this agent's own session), and only a file that
/// tool took (`challenge::picture`). Any other reply carries none, whatever its `image` says: a field a site's answer
/// or a listing could fill never reads a file, another agent's picture included, into this agent's answer. Once
/// handed over the picture is removed: it shows a signed-in page and has no use after this.
fn picture_of(tool: &str, v: &Value) -> Option<Vec<u8>> {
    if tool != "unbrowse_challenge" {
        return None;
    }
    let path = v.get("image")?.as_str()?;
    let bytes = crate::challenge::picture(path)?;
    if let Ok(real) = std::fs::canonicalize(path) {
        let _ = std::fs::remove_file(real);
    }
    Some(bytes)
}
pub(super) async fn mcp_answer(node: Arc<Node>, headers: &HeaderMap, msg: Value) -> (StatusCode, Json<Value>) {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or_default();
    // Notifications get no answer.
    let Some(id) = id else { return (StatusCode::ACCEPTED, Json(Value::Null)) };
    let ok = |result: Value| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "result": result })));
    let err = |code: i64, message: String| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "error": { "code": code, "message": message } })));
    let text = |v: Value, is_error: bool| json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }], "isError": is_error });
    // The reply, with the page's picture as an image content block when it carries one (`image`, a path the node
    // wrote): the agent's own model sees the page as a picture, beside the JSON that names it.
    let shot = |tool: &str, v: Value| {
        let Some(bytes) = picture_of(tool, &v) else { return text(v, false) };
        let mime = v.get("mime").and_then(|m| m.as_str()).unwrap_or("image/png").to_string();
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);
        json!({ "content": [
            { "type": "image", "data": data, "mimeType": mime },
            { "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }
        ], "isError": false })
    };

    match method {
        "initialize" => ok(json!({
            "protocolVersion": msg.pointer("/params/protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "unbrowse-node", "version": node.info.version },
            "instructions": "Unbrowse turns websites into calls. Say what you want with unbrowse_do, with the url of a page that does it: the node calls the route that does it, or learns one from the page and calls that. Calls go straight to the site's own API, no browser. For many pages (one per item, coin or user, on one site or several), make one unbrowse_do call with all of them in pages: the node runs them side by side, and a route learned on a site's first page answers the rest. Only when unbrowse_do says the page needs hands (how: browse), drive it with unbrowse_browse, never another browser: the node learns from every step."
        })),
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({ "tools": tools() })),
        "tools/call" => {
            let a = match agent(&node, headers) {
                Ok(a) => a,
                Err((_, m)) => return err(-32001, m),
            };
            let name = msg.pointer("/params/name").and_then(|n| n.as_str()).unwrap_or_default();
            let args = in_mcp_session(headers, msg.pointer("/params/arguments").cloned().unwrap_or(json!({})));
            let Some(p) = PRIMITIVES.iter().find(|p| p.tool == name) else { return err(-32602, format!("no tool {name}")) };
            if let Some(k) = missing_arg(p, &args) {
                return err(-32602, format!("{name} needs {k}"));
            }
            let r = run_primitive(p, &node, &a, args, p.tool).await;
            match r {
                // A reply that carries a picture of a page is given to the agent as an MCP image content block beside
                // its text: the agent's own model looks at it (`unbrowse_challenge`).
                Ok(v) => ok(shot(p.tool, v)),
                Err((s, m)) => ok(text(answer_of(s, &m).1, true)),
            }
        }
        other => err(-32601, format!("method not found: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture goes into an answer only from the reply of the tool that took it: the same `image`, naming a real
    /// picture the challenge tool took, in any other tool's reply reads nothing.
    #[test]
    fn only_the_challenge_reply_carries_its_picture() {
        let _home = crate::store::scratch_home("mcp-picture");
        let dir = crate::store::home().join("shots");
        std::fs::create_dir_all(&dir).unwrap();
        let shot = dir.join("challenge-1-a-1.png");
        std::fs::write(&shot, b"png").unwrap();
        let reply = json!({ "image": shot.to_string_lossy(), "mime": "image/png" });
        for tool in PRIMITIVES.iter().map(|p| p.tool).filter(|t| *t != "unbrowse_challenge") {
            assert!(picture_of(tool, &reply).is_none(), "{tool} carried a picture");
        }
        assert_eq!(picture_of("unbrowse_challenge", &reply).as_deref(), Some(&b"png"[..]));
    }

    /// A reply's `image` is a file's path, and a reply may be what a site said. Only the challenge tool's reply names
    /// a picture, only one the node wrote under its own `shots` folder, and it is gone once it has been handed over.
    #[test]
    fn only_a_challenges_own_picture_is_read_and_then_it_is_gone() {
        let _home = crate::store::scratch_home("mcp-shot");
        let home = crate::store::home();
        let shots = home.join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        let shot = shots.join("challenge-s-1.png");
        std::fs::write(&shot, b"png").unwrap();
        let secret = home.join("root.key");
        std::fs::write(&secret, b"key").unwrap();
        let names = |p: &std::path::Path| json!({ "image": p.to_string_lossy() });
        // Another tool's reply is a site's answer: whatever path it names is not read.
        assert_eq!(picture_of("unbrowse_do", &names(&shot)), None);
        assert!(shot.exists());
        // The challenge tool's reply names only what is under the node's shots, however the path is written.
        assert_eq!(picture_of("unbrowse_challenge", &names(&secret)), None);
        assert_eq!(picture_of("unbrowse_challenge", &names(&shots.join("..").join("root.key"))), None);
        #[cfg(unix)]
        {
            let link = shots.join("challenge-link.png");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert_eq!(picture_of("unbrowse_challenge", &names(&link)), None);
        }
        assert!(secret.exists());
        assert_eq!(picture_of("unbrowse_challenge", &names(&shot)).as_deref(), Some(&b"png"[..]));
        assert!(!shot.exists(), "the picture is still there after it was handed over");
    }
}
