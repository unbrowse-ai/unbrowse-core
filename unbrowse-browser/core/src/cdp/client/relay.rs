//! Unbrowse fork: a walk reads everything the browser said, and ends when it goes.
//!
//! Upstream's raw broadcast keeps 4096 messages and drops the oldest, and never closes while the client lives.

use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use super::RawCdpMessage;

/// What a walk reads from the browser: every message, however long it goes without reading. A broadcast keeps its
/// newest few thousand and drops from the front, and the front of a walk is its document, so this reads the broadcast
/// as fast as it comes, and holds what it read until asked. It ends when the line closes, which a broadcast never says:
/// the client keeps its sender for as long as it lives.
pub struct Relay {
    rx: mpsc::UnboundedReceiver<Result<RawCdpMessage, u64>>,
    task: JoinHandle<()>,
}

impl Relay {
    pub fn new(mut raw: broadcast::Receiver<RawCdpMessage>, mut closed: watch::Receiver<bool>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    // What the browser said before the line closed comes first.
                    biased;
                    message = raw.recv() => match message {
                        Ok(message) => {
                            if tx.send(Ok(message)).is_err() {
                                return;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            if tx.send(Err(n)).is_err() {
                                return;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    gone = closed.wait_for(|closed| *closed) => {
                        let _ = gone;
                        return;
                    }
                }
            }
        });
        Self { rx, task }
    }

    /// Whether the line has closed. What it said before that can still be read.
    pub fn line_closed(&self) -> bool {
        self.task.is_finished()
    }

    /// The next message, `Err` with how many went by unread, or None once the line has closed and all it said is read.
    pub async fn recv(&mut self) -> Option<Result<RawCdpMessage, u64>> {
        self.rx.recv().await
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(n: usize) -> RawCdpMessage {
        RawCdpMessage { text: n.to_string(), session_id: None }
    }

    /// A walk waiting at a page's door reads nothing for seconds. The first thing the browser said, the document, is
    /// still there when it starts reading, where a broadcast read that late has dropped it.
    #[tokio::test]
    async fn a_reader_that_waits_keeps_the_first_thing_the_browser_said() {
        let (tx, late) = broadcast::channel(16);
        let (_closed_tx, closed) = watch::channel(false);
        let mut relay = Relay::new(tx.subscribe(), closed);
        for n in 0..100 {
            tx.send(raw(n)).unwrap();
            tokio::task::yield_now().await;
        }
        let mut late = late;
        assert!(matches!(late.recv().await, Err(broadcast::error::RecvError::Lagged(_))), "a broadcast drops the front");
        for n in 0..100 {
            let got = relay.recv().await.unwrap().unwrap();
            assert_eq!(got.text, n.to_string());
        }
    }

    /// A broadcast's sender lives as long as the client, so only this says the line went. What came first is read first.
    #[tokio::test]
    async fn a_reader_is_told_the_line_closed_after_what_it_said() {
        let (tx, _keep) = broadcast::channel(16);
        let (closed_tx, closed) = watch::channel(false);
        let mut relay = Relay::new(tx.subscribe(), closed);
        tx.send(raw(1)).unwrap();
        tokio::task::yield_now().await;
        closed_tx.send(true).unwrap();
        assert_eq!(relay.recv().await.unwrap().unwrap().text, "1");
        assert!(relay.recv().await.is_none());
        tokio::task::yield_now().await;
        assert!(relay.line_closed());
        drop(tx);
    }
}
