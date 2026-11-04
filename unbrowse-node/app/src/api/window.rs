//! The owner's window: its token, and the commands, frames and events behind it.

use super::*;

// ---- the owner's window ----

/// The owner's token, made fresh each start. It is written down only by the node that holds the port (`serve`, once
/// its listener is bound): a node that can't bind -- a supervisor restarting it while another node still serves --
/// must not replace the token the window is using, or every owner call fails until the two stop fighting.
pub fn owner_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(hex::encode(bytes))
}

/// Where a macOS release keeps the owner's token: a Keychain item, one per data folder.
pub const OWNER_TOKEN_SERVICE: &str = "network.unbrowse.owner-token";

/// Whether this node keeps the owner's token in the macOS Keychain rather than in `owner.token`: a macOS release
/// does. A dev build keeps the file, as it keeps its root key in one (the Keychain asks again after every rebuild).
/// Linux and Windows keep the file: their keystores hand an item to any program of the same user, so the file, readable
/// by this user alone, is as good (`agent-user` keeps agents out of it).
pub fn owner_token_in_keychain() -> bool {
    cfg!(target_os = "macos") && !crate::DEV
}

/// The programs a Keychain-kept owner's token is readable by without asking: this node, and the window beside it
/// (they ship in one folder: `Unbrowse.app/Contents/MacOS`, the npm package's `bin`, a release's folder).
pub fn owner_token_readers() -> Vec<std::path::PathBuf> {
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let mut out: Vec<std::path::PathBuf> = me.iter().cloned().collect();
    if let Some(dir) = me.as_ref().and_then(|p| p.parent()) {
        out.push(dir.join("unbrowse-window"));
    }
    out
}

/// The owner's token as this machine keeps it now: the Keychain item a macOS release keeps it in, else `owner.token`.
pub fn read_owner_token() -> Option<String> {
    #[cfg(target_os = "macos")]
    if owner_token_in_keychain() {
        if let Ok(Some(t)) = crate::macos_keychain::find(OWNER_TOKEN_SERVICE, &store::home().to_string_lossy()) {
            return String::from_utf8(t).ok();
        }
    }
    std::fs::read_to_string(store::home().join("owner.token")).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Keeps the owner's token where only the owner's programs read it. A macOS release keeps it in a Keychain item only
/// the node and the window read without asking (`macos_keychain`), and leaves no `owner.token`: another program of the
/// owner's user (an agent) gets the Keychain's prompt instead. Where the Keychain refuses (a locked login keychain over
/// SSH) it falls back to the file, and says so. Everywhere else, the file.
pub(super) fn write_owner_token(token: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if owner_token_in_keychain() {
        let readers = owner_token_readers();
        let refs: Vec<&std::path::Path> = readers.iter().map(|p| p.as_path()).collect();
        match crate::macos_keychain::replace(OWNER_TOKEN_SERVICE, &store::home().to_string_lossy(), "Unbrowse owner token", token.as_bytes(), &refs) {
            Ok(()) => {
                crate::agent_user::keep_folder_private(&store::home()).map_err(std::io::Error::other)?;
                let _ = std::fs::remove_file(store::home().join("owner.token"));
                return Ok(());
            }
            Err(e) => eprintln!("the owner's token goes in {}/owner.token, readable by this user, since {e}", store::home().display()),
        }
    }
    write_owner_token_file(token)
}

/// `owner.token`, readable by this user only.
fn write_owner_token_file(token: &str) -> std::io::Result<()> {
    use std::io::Write;
    let path = store::home().join("owner.token");
    // The node's folder holds this token and, on a node without a keystore, the root key: only this user may list or
    // read it, or anything directly in it, whatever an older node or a copy left them as. An agent run as another OS
    // user (`unbrowse-node agent-user`) reads none of it.
    crate::agent_user::keep_folder_private(&store::home()).map_err(std::io::Error::other)?;
    let _ = std::fs::remove_file(&path);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    // Windows keeps a file in the user's profile to that user already.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(&path)?.write_all(token.as_bytes())
}

#[derive(Clone)]
pub(super) struct Door {
    pub(super) node: Arc<Node>,
    pub(super) owner: Arc<String>,
}

pub(super) fn is_owner(door: &Door, headers: &HeaderMap) -> bool {
    let sent = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    // Compared whole, without stopping at the first difference: an agent's token is compared the same way, in one place.
    agents::constant_time_eq(sent, &door.owner)
}

/// `POST /owner/{command}` with the command's arguments as a JSON object: everything the window does.
pub(super) async fn owner_command(State(door): State<Door>, Path(cmd): Path<String>, headers: HeaderMap, body: Option<Json<Value>>) -> Reply {
    if !is_owner(&door, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "the owner's token only");
    }
    let args = body.map(|Json(v)| v).unwrap_or(json!({}));
    match crate::owner(&door.node, &cmd, args).await {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(crate::OwnerError::Unknown) => refuse(StatusCode::NOT_FOUND, &format!("no command {cmd}")),
        Err(crate::OwnerError::Failed(m)) if m == crate::WAITING_FOR_KEY => refuse(StatusCode::SERVICE_UNAVAILABLE, &m),
        Err(crate::OwnerError::Failed(m)) => refuse(StatusCode::BAD_REQUEST, &m),
    }
}

#[derive(Deserialize)]
pub(super) struct FrameQuery {
    #[serde(default)]
    pub(super) walk: String,
}

/// What a picture is, read from its own first bytes: a PNG (`screencast::FORMAT` off a Mac), else a JPEG.
pub(super) fn picture_type(pic: &[u8]) -> &'static str {
    if pic.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// `GET /owner/frame?walk=…`: the latest picture of a walk (the newest walk's without one), as a JPEG.
pub(super) async fn owner_frame(State(door): State<Door>, headers: HeaderMap, Query(q): Query<FrameQuery>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !is_owner(&door, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "the owner's token only").into_response();
    }
    // The pictures of a page the owner is watching to take over (`hands:<site>`), else a walk's.
    match crate::hands::frame(&q.walk).or_else(|| door.node.walks.1.get(&q.walk)) {
        Some(pic) => ([(axum::http::header::CONTENT_TYPE, picture_type(&pic)), (axum::http::header::CACHE_CONTROL, "no-store")], pic).into_response(),
        None => refuse(StatusCode::NOT_FOUND, "no picture of that walk").into_response(),
    }
}

/// `GET /owner/events`: what happens on the node as it happens, as server-sent events.
pub(super) async fn owner_events(State(door): State<Door>, headers: HeaderMap) -> axum::response::Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use axum::response::IntoResponse;
    if !is_owner(&door, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "the owner's token only").into_response();
    }
    let rx = door.node.events.0.subscribe();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok((name, data)) => return Some((Ok::<_, std::convert::Infallible>(Event::default().event(name).data(data.to_string())), rx)),
                // A watcher too slow to keep up misses some; it refetches on the next event.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default()).into_response()
}
