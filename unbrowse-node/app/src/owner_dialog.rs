//! The owner's yes, asked by the node itself in a native dialog on this machine's screen.
//!
//! The owner's token (`owner.token`) is a file this user's other programs can read, so a command that holds it proves
//! only that it runs as this user, not that the owner is there. A command that hands out a secret the node can never
//! take back (the recovery phrase, a vault password, a backup of the key), and a wallet a website hands the node to pay
//! out to, wait instead on a dialog the node opens itself: nothing sent over HTTP answers it, so holding the token, or
//! answering for the website, is not enough. Where the node can show no dialog (no screen, no dialog program), it
//! refuses and says so.
//!
//! What this does not stop: a program running as the same user that can press buttons in other programs' windows (an
//! X11 session lets any client do it; macOS needs it granted Accessibility first), or reads the node's key where its
//! store lets this user's programs read it (`root.key`, on a Linux machine without a working keyring, or a Linux
//! Secret Service collection). Closing those needs the agents to run as another OS user than the node.

/// How long a dialog waits for the owner before it counts as no.
#[cfg(not(test))]
const WAIT_SECS: u64 = 120;

/// Asks the owner `question` in a native dialog, and answers Ok only on their yes. Blocks until they answer or
/// two minutes pass, off the async runtime's threads.
pub async fn ask(question: String) -> Result<(), String> {
    #[cfg(test)]
    {
        test_answer(&question)
    }
    #[cfg(not(test))]
    {
        tokio::task::spawn_blocking(move || ask_now(&question)).await.map_err(|e| e.to_string())?
    }
}

/// [`ask`], from code with no async runtime (the shell's commands).
pub fn ask_blocking(question: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        test_answer(question)
    }
    #[cfg(not(test))]
    {
        ask_now(question)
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
fn test_answer(question: &str) -> Result<(), String> {
    ASKED.with(|a| a.borrow_mut().push(question.to_string()));
    match ANSWER.with(|a| a.get()) {
        Some(true) => Ok(()),
        Some(false) => Err(declined()),
        None => Err(unshown("a test shows no dialog")),
    }
}

fn declined() -> String {
    "the owner said no in the dialog on this machine's screen (or didn't answer in time): nothing was done".into()
}

fn unshown(why: &str) -> String {
    format!(
        "this needs the owner's yes in a dialog on this machine's screen, and the node couldn't show one ({why}): nothing was done. Run it where the node can show a dialog (a desktop session; zenity or kdialog on Linux)"
    )
}

/// The dialog, on this OS: Ok on the owner's yes.
#[cfg(not(test))]
fn ask_now(question: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let run = |mut c: Command| -> Result<std::process::Output, String> { c.stdin(Stdio::null()).output().map_err(|e| e.to_string()) };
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
        let out = run(c).map_err(|e| unshown(&e))?;
        let said = String::from_utf8_lossy(&out.stdout);
        return if out.status.success() && said.contains("button returned:Allow") && !said.contains("gave up:true") { Ok(()) } else { Err(declined()) };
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
        let out = run(c).map_err(|e| unshown(&e))?;
        return if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "OK" { Ok(()) } else { Err(declined()) };
    }
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err(unshown("no DISPLAY or WAYLAND_DISPLAY in the node's environment"));
    }
    // zenity reads its text as markup.
    let marked = question.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut zenity = Command::new("zenity");
    zenity.args(["--question", "--title=Unbrowse", "--ok-label=Allow", "--cancel-label=Cancel", "--default-cancel", &format!("--timeout={WAIT_SECS}"), &format!("--text={marked}")]);
    // 0 is Allow, 1 Cancel, 5 the wait running out; anything else is zenity failing to show it.
    match run(zenity).map(|out| out.status.code()) {
        Ok(Some(0)) => return Ok(()),
        Ok(Some(1 | 5)) => return Err(declined()),
        _ => {}
    }
    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", "Unbrowse", "--warningcontinuecancel", question, "--continue-label", "Allow"]);
    match run(kdialog) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(_) => Err(declined()),
        Err(_) => Err(unshown("neither zenity nor kdialog is installed")),
    }
}
