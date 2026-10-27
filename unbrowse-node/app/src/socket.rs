//! Running a route whose target is a frame sent over a page's socket: the node opens the socket itself, with the
//! headers the page chose and the owner's cookies from the jar, speaks the protocol's opening frames, sends the
//! frame with the caller's values in it, and returns the socket's answer. When the site has moved on (the socket
//! is refused, or closes), the node's browser opens the route's page again, and the socket it opens there is the
//! route's from then on.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::Message;

use crate::store::{self, Piece, Route, SocketRoute};

/// How long the socket has to answer at each step.
const WAIT: Duration = Duration::from_secs(8);

/// The frame with the caller's values in it, each as it would sit inside a JSON string.
fn frame_of(s: &SocketRoute, values: &HashMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    for p in &s.frame {
        match p {
            Piece::Text { text } => out.push_str(text),
            Piece::Input { name } => {
                let v = values.get(name).ok_or_else(|| format!("the route needs a value for {name}"))?;
                let quoted = serde_json::to_string(v).map_err(|e| e.to_string())?;
                out.push_str(&quoted[1..quoted.len() - 1]);
            }
        }
    }
    Ok(out)
}

/// The answer as data: the frame's JSON after its kind when it has one, else its JSON, else its text.
fn answer(frame: &str, word: &str) -> serde_json::Value {
    let rest = frame.strip_prefix(word).unwrap_or(frame);
    serde_json::from_str(rest.trim()).unwrap_or_else(|_| serde_json::Value::String(frame.to_string()))
}

/// How long to keep listening once some frame has come back, for one that is plainly the answer.
const LINGER: Duration = Duration::from_millis(1500);

/// Opens the socket, speaks, sends the frame, and waits for its answer: a frame back of the sent frame's kind, or
/// one that names what the caller sent; else the first frame back that isn't the echo of an opening frame.
async fn speak(s: &SocketRoute, frame: &str, sent: &[String]) -> Result<serde_json::Value, String> {
    // The build carries more than one TLS crypto backend; the socket's TLS needs one chosen. Once is enough.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let word = crate::learn::frame_kind(&s.frame);
    let mut req = s.url.as_str().into_client_request().map_err(|e| format!("the socket's address: {e}"))?;
    let host = req.uri().host().unwrap_or_default().to_string();
    for (k, v) in &s.headers {
        if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            req.headers_mut().insert(k, v);
        }
    }
    let jar: std::collections::BTreeMap<String, String> = store::read_json(&store::home().join("jars").join(format!("{host}.json")));
    if !jar.is_empty() {
        let cookie = jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        if let Ok(v) = HeaderValue::from_str(&cookie) {
            req.headers_mut().insert("cookie", v);
        }
    }
    let (mut ws, _) = tokio::time::timeout(WAIT, tokio_tungstenite::connect_async(req))
        .await
        .map_err(|_| "the socket didn't open in time".to_string())?
        .map_err(|e| format!("the socket refused: {e}"))?;
    let text_of = |m: Message| match m {
        Message::Text(t) => Some(t.to_string()),
        _ => None,
    };
    if s.server_first {
        match tokio::time::timeout(WAIT, ws.next()).await {
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => return Err("the socket closed as it opened".into()),
            Ok(Some(Err(e))) => return Err(format!("the socket failed as it opened: {e}")),
            _ => {}
        }
    }
    for f in &s.opening {
        ws.send(Message::Text(f.clone().into())).await.map_err(|e| format!("the socket closed: {e}"))?;
    }
    ws.send(Message::Text(frame.to_string().into())).await.map_err(|e| format!("the socket closed: {e}"))?;
    let mut deadline = tokio::time::Instant::now() + WAIT;
    let mut first: Option<String> = None;
    let names_what_was_sent = |t: &str| sent.iter().any(|v| v.trim().len() >= 2 && crate::learn::frame_carries(t, v));
    while let Ok(Some(msg)) = tokio::time::timeout_at(deadline, ws.next()).await {
        match msg {
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(m) => {
                let Some(t) = text_of(m) else { continue };
                if (!word.is_empty() && crate::learn::frame_word(&t) == word) || names_what_was_sent(&t) {
                    let _ = ws.close(None).await;
                    return Ok(answer(&t, &word));
                }
                if first.is_none() && !s.opening.contains(&t) {
                    first = Some(t);
                    deadline = deadline.min(tokio::time::Instant::now() + LINGER);
                }
            }
        }
    }
    let _ = ws.close(None).await;
    match first {
        Some(t) => Ok(answer(&t, &word)),
        None => Err("the socket took the frame but said nothing back".into()),
    }
}

/// The socket the node's browser opened most recently on the same host as the route's: its address and the headers
/// the page chose, from the browsing log's tail.
fn freshest(site: &str, host: &str) -> Option<(String, Vec<(String, String)>)> {
    use std::io::{Read, Seek, SeekFrom};
    let path = crate::browse::capture_dir().join(format!("{}.jsonl", crate::browse::session_of(site)));
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(16 << 20))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<serde_json::Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).filter(|v: &serde_json::Value| v["type"] == "socket").collect();
    let open = lines.iter().rev().find(|v| v["event"] == "open" && v["url"].as_str().and_then(|u| url::Url::parse(u).ok()).is_some_and(|u| u.host_str() == Some(host)))?;
    let id = open["id"].as_str()?;
    let headers = lines
        .iter()
        .rev()
        .find(|v| v["event"] == "handshake" && v["id"] == id)
        .and_then(|v| v["headers"].as_object().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| crate::learn::chosen_header(k))
        .map(|(k, v)| (k, v.as_str().map(String::from).unwrap_or_default()))
        .collect();
    Some((open["url"].as_str()?.to_string(), headers))
}

/// Calls a socket route. Blocking. A refused or closed socket heals once: the node's browser opens the route's page,
/// and the route takes the socket that page opens.
pub fn call(route: &mut Route, values: &HashMap<String, String>, who: &str) -> Result<serde_json::Value, String> {
    let s = route.socket.clone().ok_or("not a socket route")?;
    let frame = frame_of(&s, values)?;
    let sent: Vec<String> = values.values().cloned().collect();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    match rt.block_on(speak(&s, &frame, &sent)) {
        Ok(v) => Ok(v),
        Err(first) => {
            let host = url::Url::parse(&s.url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
            let site = unbrowse_learn::walk::site_suffix(&route.site);
            crate::browse::act(&["open".to_string(), route.root.clone()], Some(&site), who).map_err(|e| format!("{first}; and the page didn't open again: {e}"))?;
            std::thread::sleep(Duration::from_secs(6));
            let (url, headers) = freshest(&site, &host).ok_or_else(|| format!("{first}; and the page opened no socket to {host}"))?;
            let healed = SocketRoute { url, headers, ..s };
            let v = rt.block_on(speak(&healed, &frame, &sent)).map_err(|e| format!("{first}; after opening the page again: {e}"))?;
            route.socket = Some(healed);
            Ok(v)
        }
    }
}
