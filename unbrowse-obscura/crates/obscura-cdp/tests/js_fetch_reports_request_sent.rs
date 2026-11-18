// A script's request must reach CDP clients as it was sent: its headers (the page's own, such as an auth token and a
// content type) and its body. Before this, every Network.requestWillBeSent carried `headers: {}` and no `postData`,
// so a client recording the page's calls could see that a POST happened but not what it asked.

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SENT: &str = r#"{"q":"rust","page":2}"#;

// An HTML page that POSTs JSON with an auth header to /api/search, and the JSON answer.
async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..8 {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..]);
                let (ct, body) = if req.starts_with("POST /api/search") {
                    // What the POST carried, echoed back so the test can compare the wire with the events.
                    let ua = req.lines().find_map(|l| l.strip_prefix("user-agent: ").or_else(|| l.strip_prefix("User-Agent: "))).unwrap_or("").to_string();
                    ("application/json", serde_json::json!({"hits": [1, 2, 3], "ua": ua}).to_string())
                } else {
                    ("text/html\r\nSet-Cookie: sid=s-42; Path=/", format!(
                        r#"<html><body><script>
window.__done = fetch("/api/search", {{
  method: "POST",
  headers: {{ "Content-Type": "application/json", "X-Api-Key": "k-123" }},
  body: '{SENT}'
}}).then(function (r) {{ return r.json(); }});
</script></body></html>"#
                    ))
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/")
}

async fn cdp(ctx: &mut CdpContext, id: u64, method: &str, params: Value, session_id: &str) -> Value {
    let resp = dispatch(
        &CdpRequest { id, method: method.to_string(), params, session_id: Some(session_id.to_string()) },
        ctx,
    )
    .await;
    assert!(resp.error.is_none(), "CDP {method} failed: {:?}", resp.error);
    resp.result.unwrap_or_else(|| json!({}))
}

#[tokio::test(flavor = "current_thread")]
async fn script_post_reports_its_headers_and_body() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let base = serve().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "session-1";
    ctx.sessions.insert(session_id.to_string(), page_id.clone());

    cdp(&mut ctx, 0, "Network.setUserAgentOverride", json!({"userAgent": "UnbrowseTest/1.0"}), session_id).await;
    cdp(&mut ctx, 1, "Page.navigate", json!({"url": base, "waitUntil": "networkidle0"}), session_id).await;

    let event = ctx
        .pending_events
        .iter()
        .find(|e| {
            e.method == "Network.requestWillBeSent"
                && e.params.pointer("/request/url").and_then(|u| u.as_str()).is_some_and(|u| u.contains("/api/search"))
        })
        .expect("the script's POST must emit Network.requestWillBeSent")
        .params
        .clone();
    let request = &event["request"];
    assert_eq!(request["method"], "POST");
    let header = |name: &str| {
        request["headers"]
            .as_object()
            .and_then(|h| h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
            .and_then(|(_, v)| v.as_str())
            .map(str::to_string)
    };
    assert_eq!(header("X-Api-Key").as_deref(), Some("k-123"), "the page's own header: {request}");
    assert_eq!(header("Content-Type").as_deref(), Some("application/json"), "the content type: {request}");
    assert_eq!(request["postData"], SENT, "the body as sent: {request}");
    assert_eq!(request["hasPostData"], true);
    use base64::Engine as _;
    assert_eq!(
        request["postDataEntries"][0]["bytes"],
        base64::engine::general_purpose::STANDARD.encode(SENT),
        "the body as bytes: {request}"
    );

    assert_eq!(header("User-Agent").as_deref(), Some("UnbrowseTest/1.0"), "the overriding UA: {request}");
    assert_eq!(header("Cookie"), None, "Cookie goes in extra info only, as Chrome reports it: {request}");

    let request_id = event["requestId"].as_str().unwrap().to_string();
    let extra = ctx
        .pending_events
        .iter()
        .find(|e| e.method == "Network.requestWillBeSentExtraInfo" && e.params["requestId"] == request_id.as_str())
        .expect("the POST must emit Network.requestWillBeSentExtraInfo")
        .params
        .clone();
    let wire = |name: &str| {
        extra["headers"].as_object().and_then(|h| h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))).and_then(|(_, v)| v.as_str()).map(str::to_string)
    };
    assert_eq!(wire("Cookie").as_deref(), Some("sid=s-42"), "the cookie sent: {extra}");
    assert_eq!(wire("X-Api-Key").as_deref(), Some("k-123"), "every header sent: {extra}");
    let posted = cdp(&mut ctx, 2, "Network.getRequestPostData", json!({"requestId": request_id}), session_id).await;
    assert_eq!(posted["postData"], SENT);

    // The UA in the event is the one on the wire.
    let answered = cdp(&mut ctx, 3, "Network.getResponseBody", json!({"requestId": request_id}), session_id).await;
    let answered: Value = serde_json::from_str(answered["body"].as_str().unwrap()).unwrap();
    assert_eq!(answered["ua"], "UnbrowseTest/1.0", "the UA the server saw");
}
