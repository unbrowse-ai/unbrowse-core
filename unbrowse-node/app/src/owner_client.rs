//! The shell's side of the owner's commands: one command posted to the running node's `/owner`, signed with the owner's
//! token, and why it came back with no answer told apart (`Unanswered`).

use crate::{signed_client, store};

/// One owner command on the running node, as the window sends it.
pub(crate) fn call(cmd: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    call_within(cmd, body, std::time::Duration::from_secs(60))
}

/// The same, waiting up to `wait` for the answer.
pub(crate) fn call_within(cmd: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, String> {
    ask(cmd, body, wait).map_err(String::from)
}

/// Why an owner command came back with no answer to use. Only `NoNode` says the node isn't running: a command that
/// does the work itself when there is no node (`update`) must never do it beside one that refused, or that is still on
/// it past the wait. Told apart by what the connection did, never by the words of the error.
#[derive(Debug)]
pub(crate) enum Unanswered {
    /// No node to ask: none has started here (no owner token), or nothing takes a connection on its port.
    NoNode(String),
    /// The node took the command: it refused it, its answer didn't read, or it is still on it past the wait.
    Node(String),
}

impl From<Unanswered> for String {
    fn from(a: Unanswered) -> String {
        match a {
            Unanswered::NoNode(e) | Unanswered::Node(e) => e,
        }
    }
}

/// One owner command on the running node, waiting up to `wait`, with why it failed told apart (`Unanswered`).
pub(crate) fn ask(cmd: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, Unanswered> {
    let token = std::fs::read_to_string(store::home().join("owner.token")).map_err(|_| Unanswered::NoNode("start the node first (`unbrowse-node` or the app)".into()))?;
    ask_at(&format!("http://127.0.0.1:{}/owner/{cmd}", store::api_port()), token.trim(), body, wait)
}

/// `body` posted to `url` with the owner's `token`. A connection refused is no node; one that times out reached a node
/// that is still busy (a timed-out connect included: something listens there), and any other failure happened after
/// the node took the command.
///
/// The request is signed with the token, which never leaves this process, and the answer is used only when the node
/// signed it (`signed_client`).
pub(crate) fn ask_at(url: &str, token: &str, body: serde_json::Value, wait: std::time::Duration) -> Result<serde_json::Value, Unanswered> {
    let bytes = serde_json::to_vec(&body).map_err(|e| Unanswered::Node(e.to_string()))?;
    let r = signed_client::send(reqwest::Method::POST, url, token, Some(&bytes), &[], Some(wait)).map_err(|e| match e {
        signed_client::Failed::Send(e) if e.is_timeout() => {
            Unanswered::Node(format!("the node hasn't answered in {}s: it is running, and may still be doing it", wait.as_secs()))
        }
        signed_client::Failed::Send(e) if e.is_connect() => Unanswered::NoNode("the node isn't answering: start it first (`unbrowse-node` or the app)".into()),
        signed_client::Failed::Send(e) => Unanswered::Node(format!("the node took the command but its answer never came: {e}")),
        signed_client::Failed::NotTheNodes(why) => Unanswered::Node(why),
        signed_client::Failed::Refused(status) => Unanswered::Node(signed_client::unsigned_refusal(status)),
    })?;
    let ok = (200..300).contains(&r.status);
    let v: serde_json::Value = serde_json::from_slice(&r.body).map_err(|e| Unanswered::Node(e.to_string()))?;
    if ok {
        Ok(v)
    } else {
        Err(Unanswered::Node(v["error"].as_str().unwrap_or("the node refused it").to_string()))
    }
}

/// Whether something takes connections on this machine's `port`: the node, when it is the node's API port.
pub(crate) fn listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(1)).is_ok()
}
