//! Where the engine keeps its browser: the cache directory and the Chrome in it.

use std::fs;
use std::path::PathBuf;

pub fn get_browsers_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".agent-browser")
        .join("browsers")
}

/// The newest Chrome in the cache, if one is installed: the engines's own
/// downloaded build (`chrome-*` version directories).
pub fn find_installed_chrome() -> Option<PathBuf> {
    let browsers_dir = get_browsers_dir();
    if !browsers_dir.exists() {
        return None;
    }
    let mut versions: Vec<_> = fs::read_dir(&browsers_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("chrome-"))
        })
        .collect();
    versions.sort_by_key(|e| e.file_name());
    versions.reverse();
    for entry in versions {
        let base = entry.path();
        let candidate = if cfg!(target_os = "macos") {
            base.join("Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing")
        } else if cfg!(target_os = "windows") {
            base.join("chrome.exe")
        } else {
            base.join("chrome")
        };
        if candidate.exists() {
            return Some(candidate);
        }
        // Fall back to any executable named like Chrome inside the version dir.
        if let Ok(inner) = fs::read_dir(&base) {
            for f in inner.filter_map(|e| e.ok()) {
                let p = f.path();
                let name = f.file_name().to_string_lossy().to_string();
                if name.contains("hrome") && p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}
