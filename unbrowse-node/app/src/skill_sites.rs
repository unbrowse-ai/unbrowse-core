//! The node's route tools as site files nested in each installed copy of the Unbrowse skill (`tools.skill-sites`).
//!
//! A skill's description sits in the agent's context and its other files load only when the agent reads them, so a
//! site's tools cost nothing until a task needs that site. Inside each copy an Unbrowse install wrote and nobody changed
//! (`install::copies`), the node keeps `sites/`: `INDEX.md`, a line per site, and one file per site naming each of its
//! tools, their inputs, and the MCP name, `unb` line and `unbrowse_run` call that reach each. A `.gitignore` beside them
//! names `sites/`: they name the owner's sites and goals, and a skills folder may be a git checkout that syncs. They are
//! rewritten when a route is written, retired or deleted, at most once per [`SETTLE`], and only where they changed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

/// How long the node waits after a route changed before it rewrites the site files, so a burst is one write.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

// What `.gitignore` says, and the list of what the node wrote under `sites/`: `install` keeps both.
use crate::install::SITES_IGNORE as IGNORE;

static DIRTY: AtomicBool = AtomicBool::new(false);

/// A route was written, retired or deleted: the site files are rewritten soon.
pub fn changed() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// Starts the pass that keeps the site files in step with the routes, on this machine's agents' skills folders.
pub fn start(m: crate::legacy::Machine) {
    changed();
    std::thread::spawn(move || loop {
        std::thread::sleep(SETTLE);
        if DIRTY.swap(false, Ordering::Relaxed) {
            for (dir, r) in refresh(&crate::install::copies(&m)) {
                if let Err(e) = r {
                    eprintln!("skill: the site files in {} weren't written: {e}", dir.display());
                }
            }
        }
    });
}

/// Writes the site files into each of `copies` from the node's route tools now; for each, whether anything changed.
pub fn refresh(copies: &[PathBuf]) -> Vec<(PathBuf, Result<bool, String>)> {
    if copies.is_empty() {
        return Vec::new();
    }
    let files = files_of(&crate::api::route_tool_entries());
    copies.iter().map(|d| (d.clone(), write_into(d, &files))).collect()
}

/// A site's file name: its host, as a name every file system takes.
fn file_of(site: &str) -> String {
    let name: String = site.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("{}.md", name.trim_matches('.'))
}

/// The site files for `entries` (`api::route_tool_entries`), by name: `INDEX.md` and one per site, sites in name order.
pub fn files_of(entries: &[Value]) -> Vec<(String, String)> {
    let mut sites: std::collections::BTreeMap<String, Vec<&Value>> = std::collections::BTreeMap::new();
    for e in entries {
        sites.entry(e["site"].as_str().unwrap_or_default().to_string()).or_default().push(e);
    }
    let mut index = String::from("# Sites this node has tools for\n\nWritten by the Unbrowse node from the routes it keeps, and rewritten as it learns. Read a site's file when a task needs\nthat site: each tool there is one call the site answers.\n\n");
    let mut out = Vec::new();
    for (site, tools) in &sites {
        let file = file_of(site);
        let what: Vec<&str> = tools.iter().filter_map(|t| t["what"].as_str()).take(3).collect();
        index.push_str(&format!("- [{site}]({file}): {} tool{}: {}\n", tools.len(), if tools.len() == 1 { "" } else { "s" }, what.join("; ")));
        let mut page = format!("# {site}\n\nEach tool is one call {site} answers. Call it as an MCP tool by its name once it is among your tools; before that,\nwith `unbrowse_call` and the name as its `route_id` (inputs by name in `inputs`). From a shell, `unb <name> input=value`; from\ncode, `await unbrowse.<name>({{ ... }})` in `unbrowse_run`. `unbrowse_tools` with the name says it again as the node holds it now.\n");
        for t in tools {
            let name = t["name"].as_str().unwrap_or_default();
            let what = t["what"].as_str().unwrap_or_default().trim();
            let stop = if what.ends_with(['.', '?', '!']) { "" } else { "." };
            page.push_str(&format!("\n## {name}\n\n{what}{stop}"));
            let also: Vec<&str> = t["also_asked"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if !also.is_empty() {
                page.push_str(&format!(" Also asked as: {}.", also.join("; ")));
            }
            page.push_str(&format!("\n\n- `{} {}`{}\n", t["method"].as_str().unwrap_or_default(), t["path"].as_str().unwrap_or_default(), if t["writes"] == Value::Bool(true) { ", changes the site" } else { "" }));
            let inputs: Vec<String> = t["inputs"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|i| {
                            let n = i["name"].as_str().unwrap_or_default();
                            match i["walked"].as_str() {
                                Some(w) => format!("`{n}` (walked as {w})"),
                                None if i["optional"] == Value::Bool(true) => format!("`{n}` (optional)"),
                                None => format!("`{n}`"),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !inputs.is_empty() {
                page.push_str(&format!("- inputs: {}\n", inputs.join(", ")));
            }
            let first = t["inputs"].as_array().and_then(|a| a.first()).and_then(|i| i["name"].as_str());
            let example = first.map(|n| format!(" {n}=...")).unwrap_or_default();
            page.push_str(&format!("- `unb {name}{example}`; route `{}`\n", t["route"]["id"].as_str().unwrap_or_default()));
        }
        out.push((file, page));
    }
    if sites.is_empty() {
        index.push_str("None yet: the node lists a site here once one of its routes has answered.\n");
    }
    out.push(("INDEX.md".into(), index));
    out
}

use crate::install::SITES_WRITTEN as WRITTEN;

/// Whether `path` is a link (followed by nothing here) rather than a file or folder of its own.
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// Writes `files` into `dir/sites` and the `.gitignore` beside them, removing a site file no route stands for now;
/// whether anything changed. A file already as it should be is not written again. Only what the node wrote is its
/// own: `sites/.written` records those names, and a file it doesn't name (the owner's own notes, a file of the same
/// name made by hand) is never replaced or removed. A `.gitignore` the node didn't write is left as it is, and a link
/// at `sites`, `.gitignore` or any file the node would write is refused, never written through.
pub fn write_into(dir: &Path, files: &[(String, String)]) -> Result<bool, String> {
    let sites = dir.join("sites");
    let ignore = dir.join(".gitignore");
    for p in [&sites, &ignore] {
        if is_link(p) {
            return Err(format!("{} is a link: the node writes only into a folder of its own", p.display()));
        }
    }
    std::fs::create_dir_all(&sites).map_err(|e| format!("{}: {e}", sites.display()))?;
    let record = sites.join(WRITTEN);
    if is_link(&record) {
        return Err(format!("{} is a link: the node writes only into a folder of its own", record.display()));
    }
    let before: Vec<String> = std::fs::read_to_string(&record).unwrap_or_default().lines().map(str::to_string).filter(|n| !n.is_empty()).collect();
    let mut changed = false;
    let mut put = |path: &Path, text: &str| -> Result<(), String> {
        if is_link(path) {
            return Err(format!("{} is a link: the node writes only into a folder of its own", path.display()));
        }
        if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
            std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            changed = true;
        }
        Ok(())
    };
    match std::fs::read_to_string(&ignore) {
        Ok(text) if text != IGNORE => {}
        _ => put(&ignore, IGNORE)?,
    }
    let (mut written, mut removed) = (Vec::new(), false);
    for (name, text) in files {
        let path = sites.join(name);
        if path.exists() && !before.contains(name) {
            continue;
        }
        put(&path, text)?;
        written.push(name.clone());
    }
    for name in &before {
        if !written.contains(name) && name.ends_with(".md") && !name.contains(['/', '\\']) {
            let path = sites.join(name);
            if !is_link(&path) && path.is_file() {
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                removed = true;
            }
        }
    }
    let list: String = written.iter().map(|n| format!("{n}\n")).collect();
    put(&record, &list)?;
    Ok(changed || removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, site: &str, what: &str, inputs: Value) -> Value {
        serde_json::json!({ "name": name, "site": site, "what": what, "also_asked": ["another wording"], "method": "GET", "path": "/api/search?q={q}", "inputs": inputs, "writes": false, "route": { "id": "r" } })
    }

    /// Each site the node has tools for is a file of its own, with every tool's name, call, inputs and `unb` line, and
    /// the index names each site once with how many tools it has.
    #[test]
    fn each_site_is_a_file_with_its_tools_and_the_index_names_it() {
        let files = files_of(&[
            entry("shop_example__api_search_aaaaaa", "shop.example", "search the shop", serde_json::json!([{ "name": "q", "optional": true, "walked": "lamp" }])),
            entry("shop_example__api_item_bbbbbb", "shop.example", "an item", serde_json::json!([])),
            entry("news_example__api_top_cccccc", "news.example", "top stories", serde_json::json!([])),
        ]);
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["news.example.md", "shop.example.md", "INDEX.md"]);
        let shop = &files[1].1;
        assert!(shop.contains("## shop_example__api_search_aaaaaa") && shop.contains("`q` (walked as lamp)") && shop.contains("`unb shop_example__api_search_aaaaaa q=...`") && shop.contains("Also asked as: another wording"), "{shop}");
        let index = &files[2].1;
        assert!(index.contains("- [shop.example](shop.example.md): 2 tools: search the shop; an item") && index.contains("- [news.example](news.example.md): 1 tool: top stories"), "{index}");
    }

    /// The files go under `sites/` with a `.gitignore` naming it; a site no route stands for any more leaves, a write
    /// that changes nothing says so, and nothing else in the folder is touched.
    #[test]
    fn the_site_files_are_kept_in_step_and_out_of_git() {
        let dir = std::env::temp_dir().join(format!("skill-sites-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "the skill").unwrap();
        let both = files_of(&[entry("a_example__x_aaaaaa", "a.example", "a", serde_json::json!([])), entry("b_example__x_bbbbbb", "b.example", "b", serde_json::json!([]))]);
        assert_eq!(write_into(&dir, &both), Ok(true));
        assert!(dir.join("sites/a.example.md").is_file() && dir.join("sites/b.example.md").is_file());
        assert!(std::fs::read_to_string(dir.join(".gitignore")).unwrap().lines().any(|l| l == "sites/"));
        assert_eq!(write_into(&dir, &both), Ok(false), "nothing changed, nothing written");
        let one = files_of(&[entry("a_example__x_aaaaaa", "a.example", "a", serde_json::json!([]))]);
        assert_eq!(write_into(&dir, &one), Ok(true));
        assert!(!dir.join("sites/b.example.md").exists(), "a site no route stands for leaves");
        assert_eq!(std::fs::read_to_string(dir.join("SKILL.md")).unwrap(), "the skill");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the owner keeps in the skill's folder is theirs: a `.gitignore` of their own and a note under `sites/`
    /// survive every rewrite, a file the node never wrote is not written over, and a link where the node would write
    /// is refused, not followed.
    #[test]
    fn the_owners_own_files_and_links_are_never_written_or_removed() {
        let dir = std::env::temp_dir().join(format!("skill-sites-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sites")).unwrap();
        std::fs::write(dir.join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(dir.join("sites/my-notes.md"), "mine").unwrap();
        std::fs::write(dir.join("sites/a.example.md"), "my own a.example notes").unwrap();
        let both = files_of(&[entry("a_example__x_aaaaaa", "a.example", "a", serde_json::json!([])), entry("b_example__x_bbbbbb", "b.example", "b", serde_json::json!([]))]);
        assert_eq!(write_into(&dir, &both), Ok(true));
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), "node_modules/\n", "the owner's ignore file is theirs");
        assert_eq!(std::fs::read_to_string(dir.join("sites/a.example.md")).unwrap(), "my own a.example notes", "a file the node didn't write isn't written over");
        assert!(dir.join("sites/b.example.md").is_file() && dir.join("sites/INDEX.md").is_file());
        assert_eq!(write_into(&dir, &files_of(&[])), Ok(true));
        assert!(!dir.join("sites/b.example.md").exists(), "a file the node wrote leaves when no route stands for it");
        assert_eq!(std::fs::read_to_string(dir.join("sites/my-notes.md")).unwrap(), "mine", "the owner's note stays");
        assert!(dir.join("sites/a.example.md").is_file(), "the owner's same-named file stays");
        #[cfg(unix)]
        {
            let elsewhere = dir.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            let linked = dir.join("linked");
            std::fs::create_dir_all(&linked).unwrap();
            std::os::unix::fs::symlink(&elsewhere, linked.join("sites")).unwrap();
            assert!(write_into(&linked, &both).is_err(), "a linked sites folder is refused");
            assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing was written through the link");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
