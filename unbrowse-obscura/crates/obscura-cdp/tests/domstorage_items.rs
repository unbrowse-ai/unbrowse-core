// A page's Web Storage must be readable and writable over CDP's DOMStorage domain, as clients read it from Chrome:
// a session handed back after a walk is the cookies plus the tokens the site keeps in localStorage/sessionStorage.
// Before this, every DOMStorage call failed with "Unknown domain: DOMStorage".

use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await.unwrap();
                let body = r#"<html><body><script>
localStorage.setItem("auth_token", "tok-1");
sessionStorage.setItem("csrf", "c-2");
</script></body></html>"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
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

fn entries(items: &Value) -> Vec<(String, String)> {
    items["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_str().unwrap().to_string()))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn page_storage_reads_and_writes_over_cdp() {
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let origin = serve().await;
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session = "session-1";
    ctx.sessions.insert(session.to_string(), page_id.clone());

    cdp(&mut ctx, 1, "DOMStorage.enable", json!({}), session).await;
    cdp(&mut ctx, 2, "Page.navigate", json!({"url": format!("{origin}/"), "waitUntil": "load"}), session).await;

    let local = cdp(&mut ctx, 3, "DOMStorage.getDOMStorageItems",
        json!({"storageId": {"securityOrigin": origin, "isLocalStorage": true}}), session).await;
    assert_eq!(entries(&local), vec![("auth_token".to_string(), "tok-1".to_string())]);
    // Chrome's newer form: a storage key, with a trailing slash.
    let by_key = cdp(&mut ctx, 4, "DOMStorage.getDOMStorageItems",
        json!({"storageId": {"storageKey": format!("{origin}/"), "isLocalStorage": true}}), session).await;
    assert_eq!(entries(&by_key), entries(&local));
    let session_items = cdp(&mut ctx, 5, "DOMStorage.getDOMStorageItems",
        json!({"storageId": {"securityOrigin": origin, "isLocalStorage": false}}), session).await;
    assert_eq!(entries(&session_items), vec![("csrf".to_string(), "c-2".to_string())]);

    // A value set over CDP is the page's.
    cdp(&mut ctx, 6, "DOMStorage.setDOMStorageItem",
        json!({"storageId": {"securityOrigin": origin, "isLocalStorage": true}, "key": "seeded", "value": "s-3"}), session).await;
    let seen = cdp(&mut ctx, 7, "Runtime.evaluate",
        json!({"expression": "localStorage.getItem('seeded')", "returnByValue": true}), session).await;
    assert_eq!(seen["result"]["value"], "s-3");

    cdp(&mut ctx, 8, "DOMStorage.removeDOMStorageItem",
        json!({"storageId": {"securityOrigin": origin, "isLocalStorage": true}, "key": "auth_token"}), session).await;
    let left = cdp(&mut ctx, 9, "DOMStorage.getDOMStorageItems",
        json!({"storageId": {"securityOrigin": origin, "isLocalStorage": true}}), session).await;
    assert_eq!(entries(&left), vec![("seeded".to_string(), "s-3".to_string())]);
}
