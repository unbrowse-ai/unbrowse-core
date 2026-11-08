//! Unbrowse fork: `download` ends on its own file's completion, not another tab's, and puts the browser's download
//! behaviour back as the launch set it.

use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::{BrowserManager, CdpEvent};

/// What a download event says about the download a click started.
#[derive(Debug, PartialEq)]
pub(super) enum DownloadNews {
    Began(String),
    Completed,
    Canceled,
    Nothing,
}

/// Read a download event for the download on `page_session`. Browser-domain events can arrive with no session, and any tab
/// can raise one, so the guid is what ties them to this download: a page's own `downloadWillBegin` names it, and another
/// download finishing says nothing about this one. Reading that as done renamed a file Chrome was still writing.
pub(super) fn download_news(event: &CdpEvent, page_session: &str, ours: Option<&str>) -> DownloadNews {
    let on_our_page = event.session_id.as_deref() == Some(page_session);
    let guid = event.params.get("guid").and_then(Value::as_str);
    match event.method.as_str() {
        "Page.downloadWillBegin" if on_our_page => guid.map_or(DownloadNews::Nothing, |g| DownloadNews::Began(g.to_string())),
        "Browser.downloadWillBegin" if ours.is_none() => {
            guid.map_or(DownloadNews::Nothing, |g| DownloadNews::Began(g.to_string()))
        }
        "Browser.downloadProgress" | "Page.downloadProgress"
            if (event.method.starts_with("Browser.") || on_our_page) && (guid.is_none() || guid == ours) =>
        {
            match event.params.get("state").and_then(Value::as_str) {
                Some("completed") => DownloadNews::Completed,
                Some("canceled") => DownloadNews::Canceled,
                _ => DownloadNews::Nothing,
            }
        }
        _ => DownloadNews::Nothing,
    }
}

/// Wait for the download a click on `page_session` started. Returns its guid, when one was seen.
pub(super) async fn wait_for_download_to_end(
    rx: &mut broadcast::Receiver<CdpEvent>,
    page_session: &str,
    within: tokio::time::Duration,
) -> Result<Option<String>, String> {
    let deadline = tokio::time::Instant::now() + within;
    let mut guid: Option<String> = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("Timeout waiting for download to complete".to_string());
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(event)) => match download_news(&event, page_session, guid.as_deref()) {
                DownloadNews::Began(began) => guid = Some(began),
                DownloadNews::Completed => return Ok(guid),
                DownloadNews::Canceled => return Err("Download was canceled".to_string()),
                DownloadNews::Nothing => {}
            },
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => return Err("Event stream closed".to_string()),
            Err(_) => return Err("Timeout waiting for download to complete".to_string()),
        }
    }
}

/// Put downloads back as the launch set them. `download` names files by guid so it can rename its own, and left on, every
/// later download landed in that folder under a guid. `eventsEnabled` stays, for `waitfordownload`.
pub(super) async fn restore_download_behavior(mgr: &BrowserManager) {
    let params = match mgr.download_path {
        Some(ref path) => json!({ "behavior": "allow", "downloadPath": path, "eventsEnabled": true }),
        None => json!({ "behavior": "default", "eventsEnabled": true }),
    };
    if let Err(error) = mgr.client.send_command("Browser.setDownloadBehavior", Some(params), None).await {
        eprintln!("[download] could not restore the download behaviour: {error}");
    }
}

#[cfg(test)]
mod tests {
    fn download_event(method: &str, session: Option<&str>, params: serde_json::Value) -> super::CdpEvent {
        super::CdpEvent { method: method.to_string(), params, session_id: session.map(String::from) }
    }

    /// Another tab's download finishing says nothing about this one, and only this one's end is the end of the wait.
    #[tokio::test]
    async fn a_download_waits_for_its_own_file() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(16);
        let progress = |guid: &str, state: &str| {
            download_event("Browser.downloadProgress", None, serde_json::json!({ "guid": guid, "state": state }))
        };
        tx.send(download_event("Browser.downloadWillBegin", None, serde_json::json!({ "guid": "other" }))).unwrap();
        tx.send(download_event("Page.downloadWillBegin", Some("PAGE"), serde_json::json!({ "guid": "mine" }))).unwrap();
        tx.send(download_event("Page.downloadWillBegin", Some("ELSEWHERE"), serde_json::json!({ "guid": "third" }))).unwrap();
        tx.send(progress("other", "completed")).unwrap();
        tx.send(progress("third", "canceled")).unwrap();
        tx.send(progress("mine", "inProgress")).unwrap();
        tx.send(progress("mine", "completed")).unwrap();
        drop(tx);

        let ended = super::wait_for_download_to_end(&mut rx, "PAGE", tokio::time::Duration::from_secs(5)).await;

        assert_eq!(ended, Ok(Some("mine".to_string())));
        assert!(rx.try_recv().is_err(), "the wait must end on this download's own completion, the last event");
    }

    #[test]
    fn a_download_with_no_guid_on_its_events_still_ends() {
        let done = download_event("Page.downloadProgress", Some("PAGE"), serde_json::json!({ "state": "completed" }));
        assert_eq!(super::download_news(&done, "PAGE", None), super::DownloadNews::Completed);
    }
}
