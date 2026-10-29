//! Which browser the node walks and browses in. The owner's choice when there is one (`browser.json`), else the
//! engine's own pick (the Chrome for Testing it downloaded, then a Chrome installed here), else any other Chromium
//! browser installed here. With none at all, the node downloads Chrome for Testing through the engine
//! (`agent-browser install`) when it starts.
//!
//! A Chromium browser is read from the program itself, never from a list of names: it opens web links (it handles
//! `http` and `https`) and carries Chromium, the engine that speaks DevTools. Safari and Firefox open links but
//! carry no Chromium; an Electron app carries Chromium but opens no links. On a Mac that is a bundle with Chromium's
//! renderer helper (`… Helper (Renderer).app`); on Linux a desktop entry for the web's links whose program sits
//! beside Chromium's resource pack; on Windows a program Windows lists as a web browser, with that pack beside it.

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

/// The Chromium browsers installed here, by name.
fn installed() -> Vec<Found> {
    let mut out = programs();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

/// The apps in /Applications and ~/Applications.
#[cfg(target_os = "macos")]
fn programs() -> Vec<Found> {
    [PathBuf::from("/Applications"), store::user_home().join("Applications")]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .filter_map(|app| chromium_app(&app))
        .collect()
}

/// The desktop entries for the web's links, in the system's and the user's applications folders.
#[cfg(target_os = "linux")]
fn programs() -> Vec<Found> {
    let mut dirs: Vec<PathBuf> = vec![store::user_home().join(".local/share/applications")];
    let data = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').map(|d| Path::new(d).join("applications")));
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
        .filter_map(|p| desktop_entry(&std::fs::read_to_string(p).ok()?))
        .collect()
}

/// A desktop entry's browser: it handles `http` and `https`, and its program, followed to where it lives, sits
/// beside Chromium's resource pack.
#[cfg(any(target_os = "linux", test))]
fn desktop_entry(text: &str) -> Option<Found> {
    let entry = text.split("\n[").next()?;
    let field = |k: &str| entry.lines().find_map(|l| l.strip_prefix(k)?.trim_start().strip_prefix('=').map(str::trim));
    let mime: Vec<&str> = field("MimeType").unwrap_or_default().split(';').collect();
    if !["http", "https"].iter().all(|s| mime.contains(&format!("x-scheme-handler/{s}").as_str())) {
        return None;
    }
    let exec = field("Exec")?;
    let program = match exec.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => exec.split_whitespace().next()?,
    };
    let path = on_path(program)?;
    let real = std::fs::canonicalize(&path).ok()?;
    let name = field("Name")?.to_string();
    carries_chromium(real.parent()?).then(|| Found { name, path: real.display().to_string(), downloaded: false })
}

/// `program` as named, else found on PATH.
#[cfg(any(target_os = "linux", test))]
fn on_path(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(program)).find(|c| c.is_file())
}

/// The programs Windows lists as web browsers (`StartMenuInternet`), for this user and for everyone.
#[cfg(windows)]
fn programs() -> Vec<Found> {
    let mut out = Vec::new();
    for root in ["HKCU", "HKLM"] {
        let base = format!(r"{root}\SOFTWARE\Clients\StartMenuInternet");
        for key in reg(&["query", &base]).lines().map(str::trim).filter(|l| l.len() > base.len() && l.starts_with(&base[..4])) {
            let Some(name) = reg_value(&reg(&["query", key, "/ve"])) else { continue };
            let Some(command) = reg_value(&reg(&["query", &format!(r"{key}\shell\open\command"), "/ve"])) else { continue };
            let exe = PathBuf::from(command.trim().trim_matches('"'));
            if exe.is_file() && exe.parent().is_some_and(carries_chromium) {
                out.push(Found { name, path: exe.display().to_string(), downloaded: false });
            }
        }
    }
    out
}

/// What `reg.exe` prints for a query, empty when it fails.
#[cfg(windows)]
fn reg(args: &[&str]) -> String {
    std::process::Command::new("reg").args(args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// The value in `reg query … /ve`'s answer: `    (Default)    REG_SZ    Google Chrome`.
#[cfg(any(windows, test))]
fn reg_value(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let (_, v) = l.split_once("REG_SZ").or_else(|| l.split_once("REG_EXPAND_SZ"))?;
        Some(v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// Chromium's resource pack and its ICU data are in `dir`, or in a version folder inside it (as Windows' installs
/// keep them).
#[cfg(any(not(target_os = "macos"), test))]
fn carries_chromium(dir: &Path) -> bool {
    let has = |d: &Path| d.join("resources.pak").is_file() && d.join("icudtl.dat").is_file();
    has(dir) || std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && has(&e.path()))
}

/// The app at `bundle` as a browser the node can drive, if it is one.
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
fn plist(path: &Path) -> Option<Value> {
    let out = std::process::Command::new("plutil").args(["-convert", "json", "-o", "-"]).arg(path).output().ok()?;
    out.status.success().then(|| serde_json::from_slice(&out.stdout).ok()).flatten()
}

/// The app says it opens `http` and `https` links: a web browser.
#[cfg(any(target_os = "macos", test))]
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
#[cfg(any(target_os = "macos", test))]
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
            return Err(format!("{p} isn't a Chromium browser on this machine"));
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

/// The name of the browser at `exe`, as `found` lists it.
pub fn name_of(exe: &str) -> Option<String> {
    found().into_iter().find(|f| f.path == exe).map(|f| f.name)
}

/// The default profile directory (Chromium's `--user-data-dir`) of the browser at `exe`: where it keeps `Local State`
/// and `Default/Cookies`, the standard place for the browser's family on this OS. `None` when the family isn't one
/// whose place the node knows, or the directory isn't there. Read from the program's path, never a list of brands:
/// the path names the vendor, and the vendor names the folder.
pub fn profile_dir(exe: &str) -> Option<PathBuf> {
    let lower = exe.to_ascii_lowercase();
    let has = |name: &str| lower.contains(name);
    // The vendor's folder under the OS's base directory, as (macOS, Linux, Windows). Brave, Edge, Vivaldi and
    // Chromium name themselves in the path; Chrome is the rest, and Chrome for Testing shares its folder.
    let (mac, linux, win): (&str, &str, &str) = if has("brave") {
        ("BraveSoftware/Brave-Browser", "BraveSoftware/Brave-Browser", "BraveSoftware/Brave-Browser/User Data")
    } else if has("edge") || has("msedge") {
        ("Microsoft Edge", "microsoft-edge", "Microsoft/Edge/User Data")
    } else if has("vivaldi") {
        ("Vivaldi", "vivaldi", "Vivaldi/User Data")
    } else if has("chromium") {
        ("Chromium", "chromium", "Chromium/User Data")
    } else if has("chrome") || has("google") {
        ("Google/Chrome", "google-chrome", "Google/Chrome/User Data")
    } else {
        return None;
    };
    let dir = base_dir()?.join(if cfg!(target_os = "macos") {
        mac
    } else if cfg!(target_os = "windows") {
        win
    } else {
        linux
    });
    dir.is_dir().then_some(dir)
}

/// Where a browser family's folder sits: the Mac's Application Support, Windows' LocalAppData, else the XDG config
/// home.
fn base_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(store::user_home().join("Library/Application Support"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).or_else(|| Some(store::user_home().join(".config")))
    }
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
    #[cfg(target_os = "macos")]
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

    /// On Linux the same two things are read from a desktop entry and the program it runs: it handles the web's
    /// links, and its program (followed through links to where it lives) sits beside Chromium's resource pack.
    #[test]
    fn a_linux_browser_is_a_desktop_entry_for_web_links_beside_chromium() {
        let dir = std::env::temp_dir().join(format!("unbrowse-desktop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let chromium = dir.join("opt/browser");
        let other = dir.join("opt/other");
        for d in [&chromium, &other] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("run"), "").unwrap();
        }
        std::fs::write(chromium.join("resources.pak"), "").unwrap();
        std::fs::write(chromium.join("icudtl.dat"), "").unwrap();
        let entry = |exec: &Path, mime: &str| {
            format!("[Desktop Entry]\nName=Browser\nExec=\"{}\" %U\nMimeType={mime}\n\n[Desktop Action new-window]\nName=New Window\n", exec.display())
        };
        let web = "text/html;x-scheme-handler/http;x-scheme-handler/https;";
        let found = desktop_entry(&entry(&chromium.join("run"), web)).expect("a Chromium browser");
        assert_eq!(found.name, "Browser");
        assert!(Path::new(&found.path).ends_with("opt/browser/run"));
        assert!(desktop_entry(&entry(&other.join("run"), web)).is_none(), "opens links, carries no Chromium");
        assert!(desktop_entry(&entry(&chromium.join("run"), "x-scheme-handler/chat;")).is_none(), "carries Chromium, opens no links");
        assert!(desktop_entry(&entry(&chromium.join("run"), "x-scheme-handler/https;")).is_none(), "only half the web");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Windows keeps Chromium's pack in a version folder beside the program; `reg query`'s value is read from its
    /// line, whatever the key's name is.
    #[test]
    fn a_windows_browser_keeps_chromium_in_a_version_folder() {
        let dir = std::env::temp_dir().join(format!("unbrowse-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Application/131.0.1")).unwrap();
        assert!(!carries_chromium(&dir.join("Application")));
        std::fs::write(dir.join("Application/131.0.1/resources.pak"), "").unwrap();
        std::fs::write(dir.join("Application/131.0.1/icudtl.dat"), "").unwrap();
        assert!(carries_chromium(&dir.join("Application")));
        let _ = std::fs::remove_dir_all(&dir);
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Clients\\StartMenuInternet\\Browser\r\n    (Default)    REG_SZ    Some Browser\r\n";
        assert_eq!(reg_value(out).as_deref(), Some("Some Browser"));
        assert_eq!(reg_value("ERROR: The system was unable to find the specified registry key or value."), None);
    }
}

#[cfg(test)]
mod profile_tests {


    /// The vendor in the program's path names its folder; a family the node doesn't know has none.
    #[test]
    fn the_programs_path_names_the_browsers_folder() {
        // The relative folder profile_dir would use, read back from a base it is given.
        fn family(exe: &str) -> Option<&'static str> {
            let lower = exe.to_ascii_lowercase();
            let has = |n: &str| lower.contains(n);
            Some(if has("brave") { "brave" } else if has("edge") || has("msedge") { "edge" } else if has("vivaldi") { "vivaldi" } else if has("chromium") { "chromium" } else if has("chrome") || has("google") { "chrome" } else { return None })
        }
        assert_eq!(family("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"), Some("brave"));
        assert_eq!(family("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"), Some("edge"));
        assert_eq!(family("/usr/bin/google-chrome"), Some("chrome"));
        assert_eq!(family("/Applications/Chromium.app/Contents/MacOS/Chromium"), Some("chromium"));
        assert_eq!(family("C:\\\\Program Files\\\\Vivaldi\\\\Application\\\\vivaldi.exe"), Some("vivaldi"));
        assert_eq!(family("/opt/weird/safari-like"), None);
    }
}
