//! The owner's yes, asked by the node itself: in a native dialog on this machine's screen, or, on a node with no screen,
//! with the owner passphrase typed on a terminal.
//!
//! The owner's token (`owner.token`) is a file this user's other programs can read, so a command that holds it proves
//! only that it runs as this user, not that the owner is there. A command that hands out a secret the node can never
//! take back (the recovery phrase, a vault password, a backup of the key), puts a new key in the node's place, lets an
//! agent key spend more, or keeps a wallet a website handed the node to pay out to, waits instead on the owner's yes:
//!
//! - **A screen.** A dialog the node opens itself. Nothing sent over HTTP answers it, so holding the token, or
//!   answering for the website, is not enough.
//! - **No screen** (a server, a session over SSH). The node waits on the owner passphrase, which the owner set on a
//!   terminal (`unbrowse-node passphrase`) and types on one again (`unbrowse-node confirm`). The node keeps only its slow
//!   hash, sealed with the node's root key (`unbrowse_core::owner_pass`), so a program that holds the token and can
//!   write the owner's files still can't answer: it doesn't know the passphrase and can't seal one of its own. Wrong
//!   guesses decline the question after [`TRIES_PER_QUESTION`] and lock every question for [`LOCK_SECS`] after
//!   [`TRIES_BEFORE_LOCK`] in a row. With no passphrase set, the node refuses and says how to set one.
//!
//! Why a passphrase and not a second device: the node has no channel to an owner device it trusts. The sign-in relay
//! is the site's (whoever serves it answers for it), and a linked wallet is optional and confirmed through this same
//! yes. A passphrase in the owner's head needs nothing paired and works on any node with a terminal.
//!
//! What this does not stop: a program running as the same user that can press buttons in other programs' windows (an
//! X11 session lets any client do it; macOS needs it granted Accessibility first), reads what the owner types on the
//! terminal, or reads the node's key where its store lets this user's programs read it (`root.key`, on a Linux machine
//! without a working keyring, or a Linux Secret Service collection). Closing those needs the agents to run as another
//! OS user than the node.

use std::sync::Mutex;

use serde::Serialize;
use unbrowse_core::owner_pass::Record;
use unbrowse_core::{KeyStore, RootKey};

use crate::store;

/// How long the owner has to answer, in a dialog or on a terminal, before it counts as no.
#[cfg(not(test))]
pub const WAIT_SECS: u64 = 120;
#[cfg(test)]
pub const WAIT_SECS: u64 = 20;

/// Wrong passphrases one question takes before it counts as no.
pub const TRIES_PER_QUESTION: u32 = 3;
/// Wrong passphrases in a row, over any questions, before the node takes none for [`LOCK_SECS`].
pub const TRIES_BEFORE_LOCK: u32 = 5;
pub const LOCK_SECS: u64 = 15 * 60;

/// Asks the owner `question`, and answers Ok only on their yes. `keys` is the node's key store, which seals the
/// passphrase a node with no screen waits on; `None` while the node can't read its key yet. Blocks until the owner
/// answers or [`WAIT_SECS`] pass, off the async runtime's threads.
pub async fn ask(keys: Option<&(dyn KeyStore + Send + Sync)>, question: String) -> Result<(), String> {
    let passphrase = keys.map(|k| passphrase(k));
    let why = match show(question.clone()).await {
        Shown::Answered(r) => return r,
        Shown::Not(why) => why,
    };
    let record = match passphrase {
        Some(Ok(Some(r))) => r,
        Some(Ok(None)) => return Err(unshown(&why, NO_PASSPHRASE)),
        Some(Err(e)) => return Err(unshown(&why, &e)),
        None => return Err(unshown(&why, "the node can't read its key yet, which seals the owner passphrase")),
    };
    wait_for_terminal(record, question).await
}

/// [`ask`], from a shell's command (no async runtime): with no screen, the owner types the passphrase on this
/// process's own terminal.
pub fn ask_blocking(keys: &dyn KeyStore, question: &str) -> Result<(), String> {
    let record = passphrase(keys);
    let why = match show_now(question) {
        Shown::Answered(r) => return r,
        Shown::Not(why) => why,
    };
    let record = match record {
        Ok(Some(r)) => r,
        Ok(None) => return Err(unshown(&why, NO_PASSPHRASE)),
        Err(e) => return Err(unshown(&why, &e)),
    };
    crate::tty::say(&format!("\n{question}\n"))?;
    for _ in 0..TRIES_PER_QUESTION {
        let typed = crate::tty::read_secret("Type the owner passphrase to allow it, or press Enter to refuse: ")?;
        if typed.is_empty() {
            return Err(declined());
        }
        match check(&record, &typed)? {
            true => return Ok(()),
            false => crate::tty::say("That isn't the owner passphrase.\n")?,
        }
    }
    Err(declined())
}

const NO_PASSPHRASE: &str = "and no owner passphrase is set: run `unbrowse-node passphrase` on this machine's terminal to set one, then `unbrowse-node confirm` there when the node asks";

enum Shown {
    /// The dialog was shown, and this is what the owner said.
    Answered(Result<(), String>),
    /// No dialog could be shown, for this reason.
    Not(String),
}

async fn show(question: String) -> Shown {
    #[cfg(test)]
    {
        show_now(&question)
    }
    #[cfg(not(test))]
    {
        tokio::task::spawn_blocking(move || show_now(&question)).await.unwrap_or_else(|e| Shown::Not(e.to_string()))
    }
}

fn show_now(question: &str) -> Shown {
    #[cfg(test)]
    {
        test_answer(question)
    }
    #[cfg(not(test))]
    {
        dialog(question)
    }
}

#[cfg(test)]
thread_local! {
    static ANSWER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static ASKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How the owner answers the dialogs a test's code asks on this thread: yes, no, or no dialog at all (`None`, the
/// default: a test has no screen).
#[cfg(test)]
pub fn answer_in_test(yes: Option<bool>) {
    ANSWER.with(|a| a.set(yes));
}

/// The questions asked on this thread so far, oldest first.
#[cfg(test)]
pub fn asked_in_test() -> Vec<String> {
    ASKED.with(|a| a.borrow().clone())
}

#[cfg(test)]
fn test_answer(question: &str) -> Shown {
    ASKED.with(|a| a.borrow_mut().push(question.to_string()));
    match ANSWER.with(|a| a.get()) {
        Some(true) => Shown::Answered(Ok(())),
        Some(false) => Shown::Answered(Err(declined())),
        None => Shown::Not("a test shows no dialog".into()),
    }
}

fn declined() -> String {
    "the owner said no (in the dialog on this machine's screen, or on its terminal), or didn't answer in time: nothing was done".into()
}

fn unshown(why: &str, then: &str) -> String {
    format!("this needs the owner's yes in a dialog on this machine's screen, and the node couldn't show one ({why}), {then}: nothing was done")
}

// ---- the owner passphrase ----

/// Where the owner passphrase's sealed hash is kept: beside the owner's token, readable by the owner's user only.
pub fn passphrase_file() -> std::path::PathBuf {
    store::home().join("owner.passphrase")
}

/// Where wrong passphrases are counted, so restarting the node doesn't reset the count.
fn tries_file() -> std::path::PathBuf {
    store::home().join("owner.passphrase.tries")
}

/// The owner passphrase as this node keeps it, once its key is known to have sealed it; `None` when none is set. A
/// record this node's key didn't seal is refused, never trusted.
pub fn passphrase(keys: &dyn KeyStore) -> Result<Option<Record>, String> {
    let path = passphrase_file();
    unbrowse_core::keystore::keep_private(&path).map_err(|e| e.to_string())?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let record: Record = serde_json::from_str(&text).map_err(|e| format!("{} isn't an owner passphrase: {e}", path.display()))?;
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    record.sealed_by(&root).map_err(|e| format!("{e}: set it again with `unbrowse-node passphrase`"))?;
    Ok(Some(record))
}

/// Keeps `record` as the owner passphrase, readable by this user only.
pub fn keep_passphrase(record: &Record) -> Result<(), String> {
    let path = passphrase_file();
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    let part = path.with_extension("passphrase.part");
    let _ = std::fs::remove_file(&part);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut f = open.open(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    unbrowse_core::keystore::keep_private(&path).map_err(|e| e.to_string())
}

#[derive(serde::Deserialize, Serialize, Default)]
struct Tries {
    wrong: u32,
    locked_until: u64,
}

/// One passphrase check at a time, so guesses can't run side by side.
static CHECKING: Mutex<()> = Mutex::new(());

/// Whether `typed` is the owner passphrase `record` keeps, counting a wrong one. Refused, without checking, while
/// wrong ones have locked it. Slow on purpose.
pub fn check(record: &Record, typed: &str) -> Result<bool, String> {
    let _one = CHECKING.lock().unwrap_or_else(|p| p.into_inner());
    let path = tries_file();
    let mut tries: Tries = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let now = store::now();
    if tries.locked_until > now {
        return Err(format!(
            "too many wrong owner passphrases: the node takes none for {} more minutes",
            (tries.locked_until - now).div_ceil(60)
        ));
    }
    let right = record.opens(typed).map_err(|e| e.to_string())?;
    if right {
        tries = Tries::default();
    } else {
        tries.wrong += 1;
        if tries.wrong >= TRIES_BEFORE_LOCK {
            tries = Tries { wrong: 0, locked_until: now + LOCK_SECS };
        }
    }
    std::fs::write(&path, serde_json::to_string(&tries).unwrap_or_default()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(right)
}

// ---- questions waiting on the terminal ----

/// A question a node with no screen is waiting on the owner's passphrase for.
struct Waiting {
    id: String,
    question: String,
    until: u64,
    record: Record,
    wrong: u32,
    answer: Option<tokio::sync::oneshot::Sender<bool>>,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

fn waiting() -> std::sync::MutexGuard<'static, Vec<Waiting>> {
    WAITING.lock().unwrap_or_else(|p| p.into_inner())
}

/// A question waiting on the owner, as `confirmations` lists it: what `unbrowse-node confirm` shows.
#[derive(Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Confirmation {
    pub id: String,
    pub question: String,
    pub seconds_left: u64,
}

async fn wait_for_terminal(record: Record, question: String) -> Result<(), String> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let id = hex::encode(raw);
    let (tx, rx) = tokio::sync::oneshot::channel();
    waiting().push(Waiting { id: id.clone(), question: question.clone(), until: store::now() + WAIT_SECS, record, wrong: 0, answer: Some(tx) });
    eprintln!("Unbrowse is waiting for the owner's yes: {question}\nThis machine shows no dialog: run `unbrowse-node confirm` on its terminal within {} minutes to answer.", WAIT_SECS / 60);
    let said = tokio::time::timeout(std::time::Duration::from_secs(WAIT_SECS), rx).await;
    waiting().retain(|w| w.id != id);
    match said {
        Ok(Ok(true)) => Ok(()),
        _ => Err(declined()),
    }
}

/// `confirmations`: the questions waiting on the owner's passphrase now.
pub fn confirmations() -> Vec<Confirmation> {
    let now = store::now();
    waiting()
        .iter()
        .filter(|w| w.answer.is_some() && w.until > now)
        .map(|w| Confirmation { id: w.id.clone(), question: w.question.clone(), seconds_left: w.until - now })
        .collect()
}

/// `confirm`: the owner's answer to the question `id`, with the owner passphrase to allow it, or none to refuse it.
/// A wrong passphrase leaves it waiting, up to [`TRIES_PER_QUESTION`] of them.
pub async fn confirm(id: String, passphrase: Option<String>) -> Result<String, String> {
    let gone = || format!("nothing waits on the owner under {id}: it was answered, or its {} minutes ran out", WAIT_SECS / 60);
    let Some(typed) = passphrase.filter(|p| !p.is_empty()).map(zeroize::Zeroizing::new) else {
        let tx = waiting().iter_mut().find(|w| w.id == id).and_then(|w| w.answer.take()).ok_or_else(gone)?;
        let _ = tx.send(false);
        return Ok("refused".into());
    };
    let record = waiting().iter().find(|w| w.id == id && w.answer.is_some()).map(|w| w.record.clone()).ok_or_else(gone)?;
    let right = tokio::task::spawn_blocking(move || check(&record, &typed)).await.map_err(|e| e.to_string())??;
    let mut all = waiting();
    let w = all.iter_mut().find(|w| w.id == id && w.answer.is_some()).ok_or_else(gone)?;
    if right {
        let _ = w.answer.take().map(|tx| tx.send(true));
        return Ok("allowed".into());
    }
    w.wrong += 1;
    if w.wrong >= TRIES_PER_QUESTION {
        let _ = w.answer.take().map(|tx| tx.send(false));
        return Err(format!("that isn't the owner passphrase, {TRIES_PER_QUESTION} times: the question was refused"));
    }
    Err(format!("that isn't the owner passphrase: {} more tries for this question", TRIES_PER_QUESTION - w.wrong))
}

// ---- the dialog, on this OS ----

/// The dialog: answered when it was shown, or why it couldn't be.
#[cfg(not(test))]
fn dialog(question: &str) -> Shown {
    use std::process::{Command, Stdio};
    let run = |mut c: Command| -> Result<std::process::Output, String> { c.stdin(Stdio::null()).output().map_err(|e| e.to_string()) };
    let yes = |y: bool| Shown::Answered(if y { Ok(()) } else { Err(declined()) });
    if cfg!(target_os = "macos") {
        // The question goes in as an argument, never as script text.
        let mut c = Command::new("osascript");
        c.args([
            "-e",
            "on run argv",
            "-e",
            &format!("display dialog (item 1 of argv) with title \"Unbrowse\" buttons {{\"Cancel\", \"Allow\"}} default button \"Cancel\" cancel button \"Cancel\" with icon caution giving up after {WAIT_SECS}"),
            "-e",
            "end run",
            question,
        ]);
        return match run(c) {
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stdout);
                // osascript fails with "-128" on Cancel; any other failure is no window server to show it on.
                if !out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("-128") {
                    return Shown::Not(format!("osascript couldn't show it: {}", String::from_utf8_lossy(&out.stderr).trim()));
                }
                yes(out.status.success() && said.contains("button returned:Allow") && !said.contains("gave up:true"))
            }
            Err(e) => Shown::Not(e),
        };
    }
    if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show($env:UNBROWSE_ASK, 'Unbrowse', 'OKCancel', 'Warning', 'Button2')",
        ])
        .env("UNBROWSE_ASK", question);
        return match run(c) {
            Ok(out) if out.status.success() => yes(String::from_utf8_lossy(&out.stdout).trim() == "OK"),
            // A service's session has no desktop to show a message box on: PowerShell fails rather than answer.
            Ok(out) => Shown::Not(format!("PowerShell couldn't show it: {}", String::from_utf8_lossy(&out.stderr).trim())),
            Err(e) => Shown::Not(e),
        };
    }
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Shown::Not("no DISPLAY or WAYLAND_DISPLAY in the node's environment".into());
    }
    // zenity reads its text as markup.
    let marked = question.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut zenity = Command::new("zenity");
    zenity.args(["--question", "--title=Unbrowse", "--ok-label=Allow", "--cancel-label=Cancel", "--default-cancel", &format!("--timeout={WAIT_SECS}"), &format!("--text={marked}")]);
    // 0 is Allow, 1 Cancel, 5 the wait running out; anything else is zenity failing to show it.
    match run(zenity).map(|out| out.status.code()) {
        Ok(Some(0)) => return yes(true),
        Ok(Some(1 | 5)) => return yes(false),
        _ => {}
    }
    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", "Unbrowse", "--warningcontinuecancel", question, "--continue-label", "Allow"]);
    match run(kdialog) {
        Ok(out) => yes(out.status.success()),
        Err(_) => Shown::Not("neither zenity nor kdialog is installed".into()),
    }
}
