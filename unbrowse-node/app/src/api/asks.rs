//! An ask: one tool call an agent made, from the moment the node takes it to the end of the work it set off, its reply
//! and whatever goes on behind it (a second look at the page, a try of its controls). Each has an id, said on the reply
//! of every tool that names its outcome (`ask`), and the stop flag every walk it starts ends on (`mint::stops_with`):
//! the id lives with the flag. Its life is written to `asks.jsonl` in the node's home, a line per event, names and
//! shapes only, never a value: `started` (the tool), `reply` (its outcome), `behind` (the work still going on after
//! the reply, by name) and `ended` (when the last of it ended, and whether its stop flag was set).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::sync::Locked;

/// One ask.
pub(crate) struct Ask {
    /// What its replies and its log lines name it by: `ask_` and 16 hex digits drawn at random.
    pub(crate) id: String,
    /// The tool asked.
    pub(crate) tool: &'static str,
    /// Set when the ask gives up (cancelled, or its request dropped unanswered): every walk it started ends.
    pub(crate) stop: Arc<AtomicBool>,
    started: std::time::Instant,
    /// `asks.jsonl` in the home of the node that took it (read once, where it was taken).
    log: std::path::PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    replied: bool,
    /// The work going on for it, each with a number of its own and its name.
    behind: Vec<(u64, &'static str)>,
    next: u64,
    ended: bool,
}

tokio::task_local! {
    /// The ask the task works for.
    static ASK: Arc<Ask>;
}

/// The asks not yet ended: what a thread that has only an ask's stop flag finds it by (`by_stop`).
static LIVE: Mutex<Vec<Arc<Ask>>> = Mutex::new(Vec::new());

impl Ask {
    /// A new ask of `tool`, its `started` written.
    pub(crate) fn begin(tool: &'static str) -> Arc<Ask> {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("the OS gives no randomness");
        let ask = Arc::new(Ask {
            id: format!("ask_{}", hex::encode(bytes)),
            tool,
            stop: Arc::default(),
            started: std::time::Instant::now(),
            log: crate::store::home().join("asks.jsonl"),
            state: Mutex::default(),
        });
        ask.write(json!({ "event": "started", "tool": tool }));
        LIVE.locked().push(ask.clone());
        ask
    }

    /// One line of `asks.jsonl`: the event, when, the ask and how long since it began.
    fn write(&self, mut line: Value) {
        use std::io::Write;
        line["at"] = json!(crate::store::now());
        line["ask"] = json!(self.id);
        line["ms"] = json!(self.started.elapsed().as_millis() as u64);
        let wrote = std::fs::OpenOptions::new().create(true).append(true).open(&self.log).and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = wrote {
            eprintln!("asks: {} not written to {}: {e}", line["event"], self.log.display());
        }
    }

    /// The reply is given, having come to `outcome`: said once. The work still going on for the ask is said as
    /// behind it; with none, the ask has ended.
    pub(crate) fn replied(&self, outcome: Option<&str>) {
        let mut st = self.state.locked();
        if st.replied {
            return;
        }
        st.replied = true;
        self.write(json!({ "event": "reply", "tool": self.tool, "outcome": outcome }));
        if st.behind.is_empty() {
            self.end(&mut st);
        } else {
            let work: Vec<&str> = st.behind.iter().map(|(_, w)| *w).collect();
            self.write(json!({ "event": "behind", "work": work }));
        }
    }

    /// Whether the ask and all its work have ended.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn has_ended(&self) -> bool {
        self.state.locked().ended
    }

    /// Work for this ask named `what`, going on until the token is dropped: said as behind the reply when it is still
    /// going on once the reply is given.
    pub(crate) fn behind(self: &Arc<Self>, what: &'static str) -> Behind {
        let mut st = self.state.locked();
        let n = st.next;
        st.next += 1;
        st.behind.push((n, what));
        if st.replied {
            self.write(json!({ "event": "behind", "work": [what] }));
        }
        Behind { ask: self.clone(), n }
    }

    fn end(&self, st: &mut State) {
        if st.ended {
            return;
        }
        st.ended = true;
        self.write(json!({ "event": "ended", "stopped": self.stop.load(Ordering::Relaxed) }));
        LIVE.locked().retain(|a| !std::ptr::eq(Arc::as_ptr(a), self));
    }
}

/// Work going on for an ask (`Ask::behind`): when the last of it ends after the reply, so has the ask.
pub(crate) struct Behind {
    ask: Arc<Ask>,
    n: u64,
}

impl Drop for Behind {
    fn drop(&mut self) {
        let mut st = self.ask.state.locked();
        st.behind.retain(|(n, _)| *n != self.n);
        if st.replied && st.behind.is_empty() {
            self.ask.end(&mut st);
        }
    }
}

/// The ask this task works for, if it works for one.
pub(crate) fn current() -> Option<Arc<Ask>> {
    ASK.try_with(Arc::clone).ok()
}

/// `fut`, working for `ask`: what it starts is the ask's (`current`, `ask_stop`).
pub(crate) async fn within<F: std::future::Future>(ask: Arc<Ask>, fut: F) -> F::Output {
    ASK.scope(ask, fut).await
}

/// The ask whose stop flag is `stop`, while it has not ended: the one a thread working under that flag works for.
pub(crate) fn by_stop(stop: &Arc<AtomicBool>) -> Option<Arc<Ask>> {
    LIVE.locked().iter().find(|a| Arc::ptr_eq(&a.stop, stop)).cloned()
}

/// The ask this task or thread works for: the task's, else the one whose stop flag the thread's walks end on.
pub(crate) fn this_one() -> Option<Arc<Ask>> {
    current().or_else(|| unbrowse_learn::mint::stop_flag().and_then(|s| by_stop(&s)))
}

/// Runs `work` on a thread of its own, as work of the ask this task or thread works for (`this_one`), named `what`:
/// said as behind its reply while it goes on, and its walks ending on the ask's stop flag. Outside an ask it is a
/// thread like any other.
pub(crate) fn spawn_behind<T: Send + 'static>(what: &'static str, work: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<T> {
    match this_one() {
        Some(ask) => {
            let behind = ask.behind(what);
            let stop = ask.stop.clone();
            std::thread::spawn(move || {
                let _behind = behind;
                unbrowse_learn::mint::stops_with(stop, work)
            })
        }
        None => std::thread::spawn(work),
    }
}

/// A reply as it leaves the node, naming the ask it answers (`ask`): one that names one already (the kept answer of an
/// earlier ask, collected) keeps it.
pub(crate) fn put(id: &str, r: &mut Result<Value, crate::outcome::Failed>) {
    match r {
        Ok(v) => {
            if let Some(o) = v.as_object_mut() {
                o.entry("ask").or_insert(json!(id));
            }
        }
        Err(f) => {
            f.ask.get_or_insert_with(|| id.to_string());
        }
    }
}

/// What a reply came to, as its log line says it.
pub(crate) fn outcome_word(r: &Result<Value, crate::outcome::Failed>) -> Option<String> {
    match r {
        Ok(v) => v.get("outcome").and_then(Value::as_str).map(String::from),
        Err(f) => f.said.as_ref().map(|s| s.outcome.word().to_string()),
    }
}

/// Says an ask replied when dropped before it did (its request dropped unanswered): its reply is `stopped`.
pub(crate) struct Replying(pub(crate) Arc<Ask>);

impl Drop for Replying {
    fn drop(&mut self) {
        self.0.replied(Some(crate::outcome::Outcome::Stopped.word()));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The lines of `asks.jsonl` in `home` for the ask `id`, by event.
    pub(crate) fn events(home: &std::path::Path, id: &str) -> Vec<Value> {
        std::fs::read_to_string(home.join("asks.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["ask"] == id)
            .collect()
    }

    /// An ask's work that goes on after its reply is said as behind it, and the ask ends only when that work does:
    /// `started`, `reply` with its outcome, `behind` naming the work, then `ended`, each line naming the ask and
    /// nothing of what was asked. The work ran under the ask's stop flag.
    #[test]
    fn an_asks_own_work_behind_its_reply_says_when_it_ended() {
        let home = crate::store::scratch_home("asks-behind");
        crate::store::use_home(&home);
        let ask = Ask::begin("unbrowse_do");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let stop_seen = Arc::new(Mutex::new(None));
        let seen = stop_seen.clone();
        let work = rt.block_on(within(ask.clone(), async move {
            spawn_behind("second_look", move || {
                *seen.locked() = Some(unbrowse_learn::mint::stop_flag().is_some());
                let _ = wait.recv();
            })
        }));
        ask.replied(Some("answered"));
        let names = |evs: &[Value]| evs.iter().map(|e| e["event"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
        let so_far = events(&home, &ask.id);
        assert_eq!(names(&so_far), ["started", "reply", "behind"], "{so_far:?}");
        assert_eq!(so_far[1]["outcome"], "answered");
        assert_eq!(so_far[2]["work"], json!(["second_look"]));
        assert!(!ask.has_ended(), "its work goes on");
        go.send(()).unwrap();
        work.join().unwrap();
        let all = events(&home, &ask.id);
        assert_eq!(names(&all), ["started", "reply", "behind", "ended"], "{all:?}");
        assert_eq!(all[3]["stopped"], false);
        assert!(all.iter().all(|e| e["ms"].is_u64() && e["at"].is_u64()));
        assert_eq!(*stop_seen.locked(), Some(true), "the work's walks end on the ask's stop flag");
        assert!(ask.has_ended() && by_stop(&ask.stop).is_none());

        // With nothing behind it, an ask ends as it replies; one dropped before it replied says it stopped.
        let quick = Ask::begin("unbrowse_call");
        quick.replied(Some("call_failed"));
        assert_eq!(names(&events(&home, &quick.id)), ["started", "reply", "ended"]);
        let dropped = Ask::begin("unbrowse_do");
        drop(Replying(dropped.clone()));
        assert_eq!(events(&home, &dropped.id)[1]["outcome"], "stopped");
        let _ = std::fs::remove_dir_all(&home);
    }
}
