//! Unbrowse fork: `auth login` says logged in only when the page has stopped asking.
//!
//! Upstream answered `loggedIn: true` whatever came back.

use tokio::sync::broadcast;

use super::{BrowserManager, CdpEvent};

/// What a page shows that says a sign-in isn't over, read from its visible controls. Nothing about a site: a password box
/// is how a page asks for a password, and `one-time-code` is the standard's name for the box that asks for a code.
const LOGIN_FACTS_JS: &str = r#"(() => {
  const shown = e => { const r = e.getBoundingClientRect(), s = getComputedStyle(e);
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'; };
  const any = selector => [...document.querySelectorAll(selector)].some(shown);
  return { password: any('input[type=password]'), code: any('input[autocomplete=one-time-code]') };
})()"#;

/// What the page shows says about a login just sent: `Err` names what is still asked for. A page that has stopped asking
/// is all a browser can see of a login that worked; one still asking has not logged anyone in, whatever the reason.
fn login_outcome(password_showing: bool, code_asked: bool) -> Result<(), String> {
    if code_asked {
        return Err("the sign-in went through to a page asking for a one-time code: the session is not logged in yet".to_string());
    }
    if password_showing {
        return Err(
            "the sign-in form is still showing after it was sent: the password was refused, or the page wants more (a captcha). \
             Take a snapshot to see what it says"
                .to_string(),
        );
    }
    Ok(())
}

/// Waits for a login form just sent to come to something and says what. The page gets `timeout_ms` to stop asking: a new
/// document is read once it has loaded, and a page that answers in place is read until it has stopped asking twice over,
/// since a form hidden behind a spinner comes back when the password was wrong.
pub(super) async fn wait_for_login_outcome(
    mgr: &BrowserManager,
    rx: &mut broadcast::Receiver<CdpEvent>,
    session_id: &str,
    timeout_ms: u64,
) -> Result<(), String> {
    const READ_EVERY: tokio::time::Duration = tokio::time::Duration::from_millis(250);
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_millis(timeout_ms);
    let (mut replaced, mut loading, mut clear_reads) = (false, false, 0);
    let mut last = Ok(());
    loop {
        let tick = deadline.min(tokio::time::Instant::now() + READ_EVERY);
        while let Ok(received) = tokio::time::timeout_at(tick, rx.recv()).await {
            match received {
                Ok(event) if event.session_id.as_deref() == Some(session_id) => match event.method.as_str() {
                    "Page.frameNavigated" if event.params["frame"].get("parentId").is_none() => (replaced, loading) = (true, true),
                    "Page.loadEventFired" => loading = false,
                    _ => {}
                },
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return Err("the browser went away while the sign-in was being sent".to_string()),
            }
        }
        let timed_out = tokio::time::Instant::now() >= deadline;
        // An open dialog or a page mid-load can hold the answer; nothing here may outlast the wait.
        let facts = if loading { None } else { mgr.evaluate_within(LOGIN_FACTS_JS, READ_EVERY * 2).await.ok() };
        if let Some(facts) = facts {
            let (password, code) = (facts["password"] == true, facts["code"] == true);
            last = login_outcome(password, code);
            clear_reads = if last.is_ok() { clear_reads + 1 } else { 0 };
            if code || (replaced && password) || clear_reads >= 2 {
                return last;
            }
        }
        if timed_out {
            return last;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page still asking for a password or a code has logged nobody in: only one that has stopped asking may say so.
    #[test]
    fn a_login_is_over_only_when_the_page_has_stopped_asking() {
        assert!(login_outcome(false, false).is_ok());
        assert!(login_outcome(true, false).is_err_and(|e| e.contains("still showing")));
        assert!(login_outcome(false, true).is_err_and(|e| e.contains("one-time code")));
        assert!(login_outcome(true, true).is_err_and(|e| e.contains("one-time code")));
    }
}
