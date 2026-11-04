//! The node's events: what it tells whoever watches it, the owner's windows over `GET /owner/events`.

use serde_json::Value;

/// What the node tells whoever watches it: the window, over `GET /owner/events`. Nobody listening costs nothing.
#[derive(Clone)]
pub struct Events(tokio::sync::broadcast::Sender<(String, Value)>);

impl Default for Events {
    fn default() -> Self {
        Events(tokio::sync::broadcast::channel(256).0)
    }
}

impl Events {
    /// Sends `event` to everyone watching. A payload that doesn't serialise is said in the log and not sent, rather
    /// than sent as a null a watcher can't tell from a real one; with nobody watching, the send has no one to reach.
    pub fn emit<T: serde::Serialize>(&self, event: &str, payload: T) {
        match serde_json::to_value(payload) {
            // An error here means nobody is watching.
            Ok(v) => drop(self.0.send((event.to_string(), v))),
            Err(e) => eprintln!("events: dropped a {event} event whose payload doesn't serialise: {e}"),
        }
    }

    /// A new watcher's feed of the events sent from now on.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<(String, Value)> {
        self.0.subscribe()
    }

    /// How many watch the node's events now (`GET /owner/events`): the owner's windows, native or web.
    pub fn watchers(&self) -> usize {
        self.0.receiver_count()
    }

    /// The same, also written to the log in a dev build, so a run can be checked headless.
    pub fn tell<T: serde::Serialize>(&self, event: &str, payload: &T) {
        if crate::node::DEV {
            eprintln!("{event} {}", serde_json::to_string(payload).unwrap_or_default());
        }
        self.emit(event, payload);
    }
}
