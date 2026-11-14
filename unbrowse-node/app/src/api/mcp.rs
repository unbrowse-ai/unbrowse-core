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

pub(super) async fn mcp_answer(node: Arc<Node>, headers: &HeaderMap, msg: Value) -> (StatusCode, Json<Value>) {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or_default();
    // Notifications get no answer.
    let Some(id) = id else { return (StatusCode::ACCEPTED, Json(Value::Null)) };
    let ok = |result: Value| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "result": result })));
    let err = |code: i64, message: String| (StatusCode::OK, Json(json!({ "jsonrpc": "2.0", "id": id.clone(), "error": { "code": code, "message": message } })));
    // Compact: an agent pays for every character of the text, and indentation was 44% of a search's reply.
    // Each reply's size goes to the log by the tool's name (`reply {…}`), for the x-ray's cost strip: a size, never a value.
    let tool = msg.pointer("/params/name").and_then(|n| n.as_str()).unwrap_or(method).to_string();
    let sized = |text: String| {
        eprintln!("reply {}", json!({ "tool": tool, "bytes": text.len() }));
        text
    };
    let text = |v: Value, is_error: bool| json!({ "content": [{ "type": "text", "text": sized(serde_json::to_string(&v).unwrap_or_default()) }], "isError": is_error });
    // The reply, with the page's picture as an image content block when it carries one (`image`, a path the node
    // wrote): the agent's own model sees the page as a picture, beside the JSON that names it.
    let shot = |v: Value| {
        let bytes = v.get("image").and_then(|i| i.as_str()).and_then(|p| std::fs::read(p).ok());
        let Some(bytes) = bytes else { return text(v, false) };
        let mime = v.get("mime").and_then(|m| m.as_str()).unwrap_or("image/png").to_string();
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);
        json!({ "content": [
            { "type": "image", "data": data, "mimeType": mime },
            { "type": "text", "text": sized(serde_json::to_string(&v).unwrap_or_default()) }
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
                Ok(v) => ok(shot(v)),
                Err((s, m)) => ok(text(answer_of(s, &m).1, true)),
            }
        }
        other => err(-32601, format!("method not found: {other}")),
    }
}
