//! Which browser the node walks and browses in. The owner's choice when there is one (`browser.json`), else the
//! engine's own pick (the Chrome for Testing it downloaded, then a Chrome installed here), else any other Chromium
//! browser installed here. With none at all, the node downloads Chrome for Testing through the engine
//! (`agent-browser install`) when it starts.
//!
//! A Chromium browser is read from the app itself, never from a list of names: a bundle that opens web links (it
//! handles `http` and `https`) and carries Chromium's renderer helper (`… Helper (Renderer).app`), the engine that
//! speaks DevTools. Safari and Firefox open links but carry no such helper; an Electron app carries the helper but
//! opens no links.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store;

/// A browser the node can drive.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    pub name: String,
    /// The program to launch.
    pub path: String,
    /// Chrome for Testing the engine downloaded, rather than an app installed here.
    pub downloaded: bool,
}

/// What the window shows: the browser in use, the owner's choice, the ones to choose from, and the download.
#[derive(Clone, Debug, Serialize)]
pub struct View {
    pub using: Option<String>,
    pub chosen: Option<String>,
    pub found: Vec<Found>,
    pub downloading: bool,
    pub download_error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Choice {
    path: Option<String>,
}

fn choice_file() -> PathBuf {
    store::home().join("browser.json")
}

/// The owner's choice, while that browser is still there.
pub fn chosen() -> Option<String> {
    let c: Choice = std::fs::read(choice_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    c.path.filter(|p| Path::new(p).is_file())
}

/// The browser the node uses now, if it has one.
pub fn current() -> Option<String> {
    chosen()
        .or_else(|| unbrowse_learn::mint::engine_chromium().map(|p| p.display().to_string()))
        .or_else(|| installed().into_iter().next().map(|f| f.path))
}

/// Every browser the node can drive: the downloaded Chrome for Testing first, then the apps installed here.
pub fn found() -> Vec<Found> {
    let mut out: Vec<Found> = unbrowse_learn::mint::downloaded_chromium()
        .map(|p| Found { name: "Chrome for Testing".into(), path: p.display().to_string(), downloaded: true })
        .into_iter()
        .collect();
    out.extend(installed());
    out
}

/// The Chromium browsers in /Applications and ~/Applications, by name.
fn installed() -> Vec<Found> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut out: Vec<Found> = [PathBuf::from("/Applications"), home.join("Applications")]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .filter_map(|app| chromium_app(&app))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The app at `bundle` as a browser the node can drive, if it is one.
fn chromium_app(bundle: &Path) -> Option<Found> {
    let info = plist(&bundle.join("Contents/Info.plist"))?;
    if !opens_web_links(&info) || !has_renderer_helper(&bundle.join("Contents/Frameworks")) {
        return None;
    }
    let exe = bundle.join("Contents/MacOS").join(info.get("CFBundleExecutable")?.as_str()?);
    let stem = bundle.file_stem()?.to_string_lossy().to_string();
    let name = ["CFBundleDisplayName", "CFBundleName"].iter().find_map(|k| info.get(*k)?.as_str().map(String::from)).unwrap_or(stem);
    exe.is_file().then(|| Found { name, path: exe.display().to_string(), downloaded: false })
}

/// An Info.plist as JSON, binary or XML alike.
fn plist(path: &Path) -> Option<Value> {
    let out = std::process::Command::new("plutil").args(["-convert", "json", "-o", "-"]).arg(path).output().ok()?;
    out.status.success().then(|| serde_json::from_slice(&out.stdout).ok()).flatten()
}

/// The app says it opens `http` and `https` links: a web browser.
fn opens_web_links(info: &Value) -> bool {
    let schemes: Vec<&str> = info
        .get("CFBundleURLTypes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("CFBundleURLSchemes")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    ["http", "https"].iter().all(|s| schemes.iter().any(|x| x.eq_ignore_ascii_case(s)))
}

/// Chromium's renderer helper is somewhere in the app's frameworks (in Chromium's own framework, or beside it).
fn has_renderer_helper(frameworks: &Path) -> bool {
    fn walk(dir: &Path, depth: usize) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else { return false };
        entries.flatten().any(|e| {
            let Ok(kind) = e.file_type() else { return false };
            if !kind.is_dir() {
                return false;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(" Helper (Renderer).app") {
                return true;
            }
            depth > 0 && !name.ends_with(".app") && walk(&e.path(), depth - 1)
        })
    }
    walk(frameworks, 5)
}

/// Gives the walks and the browsing the browser in use now.
pub fn apply() {
    unbrowse_learn::mint::set_chromium(current());
}

/// The owner picks a browser from those found, or None to let the node pick. Browsers already running keep theirs;
/// the next one the node starts is the new choice.
pub fn choose(path: Option<String>) -> Result<View, String> {
    if let Some(p) = &path {
        if !found().iter().any(|f| &f.path == p) {
            return Err(format!("{p} isn't a Chromium browser on this Mac"));
        }
    }
    let bytes = serde_json::to_vec_pretty(&Choice { path }).map_err(|e| e.to_string())?;
    std::fs::write(choice_file(), bytes).map_err(|e| format!("keeping the browser: {e}"))?;
    apply();
    Ok(view())
}

#[derive(Default)]
struct Download {
    running: bool,
    error: Option<String>,
}

static DOWNLOAD: Mutex<Download> = Mutex::new(Download { running: false, error: None });

pub fn view() -> View {
    let d = DOWNLOAD.lock().unwrap();
    View { using: current(), chosen: chosen(), found: found(), downloading: d.running, download_error: d.error.clone() }
}

/// Downloads Chrome for Testing through the engine, on its own thread; the window hears `browser` when it starts and
/// when it ends. A download already running is left to finish.
pub fn download(node: Arc<crate::Node>) {
    {
        let mut d = DOWNLOAD.lock().unwrap();
        if d.running {
            return;
        }
        *d = Download { running: true, error: None };
    }
    node.events.emit("browser", ());
    std::thread::spawn(move || {
        let result = crate::browse::binary().and_then(|cli| {
            let out = std::process::Command::new(cli).arg("install").output().map_err(|e| e.to_string())?;
            if out.status.success() && unbrowse_learn::mint::downloaded_chromium().is_some() {
                return Ok(());
            }
            let said = String::from_utf8_lossy(&out.stderr).lines().rev().find(|l| !l.trim().is_empty()).map(String::from);
            Err(said.unwrap_or_else(|| "the download ended without a browser".into()))
        });
        if let Err(e) = &result {
            eprintln!("browser: downloading Chrome for Testing failed: {e}");
        }
        *DOWNLOAD.lock().unwrap() = Download { running: false, error: result.err() };
        apply();
        node.events.emit("browser", ());
    });
}

/// Why browsing can't start, when the node has no browser.
pub fn missing() -> String {
    if DOWNLOAD.lock().unwrap().running {
        "the node is downloading its browser (Chrome for Testing); try again in a minute".into()
    } else {
        "the node has no browser: install Chrome, or download Chrome for Testing in the Unbrowse app's Settings".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(dir: &Path, name: &str, schemes: &[&str], helper: Option<&str>) -> PathBuf {
        let bundle = dir.join(format!("{name}.app"));
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::write(bundle.join("Contents/MacOS").join(name), "").unwrap();
        let schemes: String = schemes.iter().map(|s| format!("<string>{s}</string>")).collect();
        std::fs::write(
            bundle.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>{name}</string>
<key>CFBundleName</key><string>{name}</string>
<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLSchemes</key><array>{schemes}</array></dict></array>
</dict></plist>"#
            ),
        )
        .unwrap();
        if let Some(h) = helper {
            std::fs::create_dir_all(bundle.join("Contents/Frameworks").join(h)).unwrap();
        }
        bundle
    }

    /// A Chromium browser is told by what the app is, not what it's called: it opens web links and carries
    /// Chromium's renderer. One that only opens links (no DevTools engine) or only carries the renderer (an app
    /// built on Chromium that isn't a browser) is not one.
    #[test]
    fn a_browser_the_node_can_drive_opens_links_and_carries_chromium() {
        let dir = std::env::temp_dir().join(format!("unbrowse-browsers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let nested = "Some Framework.framework/Versions/1.0/Helpers/Some Helper (Renderer).app";
        let browser = app(&dir, "Browser", &["http", "https", "file"], Some(nested));
        let beside = app(&dir, "Beside", &["HTTP", "HTTPS"], Some("Beside Helper (Renderer).app"));
        let links_only = app(&dir, "LinksOnly", &["http", "https"], Some("LinksOnly.framework/Resources"));
        let renderer_only = app(&dir, "Chat", &["chat"], Some("Chat Helper (Renderer).app"));
        let https_only = app(&dir, "Half", &["https"], Some("Half Helper (Renderer).app"));

        let found = chromium_app(&browser).expect("a Chromium browser");
        assert_eq!(found.name, "Browser");
        assert!(found.path.ends_with("Browser.app/Contents/MacOS/Browser"));
        assert!(chromium_app(&beside).is_some());
        assert!(chromium_app(&links_only).is_none());
        assert!(chromium_app(&renderer_only).is_none());
        assert!(chromium_app(&https_only).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
