//! The route's session jar on disk: read when a client is made, and written back after a call with what the call
//! changed, beside the record of how far each cookie goes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::RouteClient;
use crate::graph::Graph;

impl RouteClient {
    pub(super) fn load_jar(&mut self) {
        if let (Some(dir), Some(host)) = (&self.store, self.host()) {
            let path = dir.join(format!("{host}.json"));
            if let Ok(Some(jar)) = unbrowse_files::JAR.read_at(&path) {
                self.loaded = Some(jar);
                self.jar = self.loaded.clone().unwrap_or_default();
            }
            // How far each cookie goes is kept beside the jar, in its own file: what the walk recorded before it
            // was written, and what later calls kept. An entry for a name the jar doesn't hold says nothing about
            // anything sent, so it goes.
            let file: Option<HashMap<String, String>> = unbrowse_files::JAR.read_at(&scope_path(dir, &host)).ok().flatten();
            if let Some(mut scope) = file {
                scope.retain(|k, _| self.jar.contains_key(k));
                self.jar_domains = scope.clone();
                self.loaded_scope = Some(scope);
            }
        }
    }

    /// Writes what this run changed onto the jar as it stands now ([`jar_after`]): calls and sign-outs run beside each
    /// other, and one that read the jar earlier never puts back what another took out. The reach of each cookie goes
    /// beside the jar the same way — with the same measure, and never at all when the session itself was dropped.
    pub(super) fn save_jar(&mut self) {
        let (Some(dir), Some(host)) = (self.store.clone(), self.host()) else { return };
        // A jar a newer node saved is never written over.
        let path = dir.join(format!("{host}.json"));
        let _held = JAR_WRITES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if unbrowse_files::JAR.writable(&path).is_err() {
            return;
        }
        let Ok(on_disk) = unbrowse_files::JAR.read_at(&path) else { return };
        let Some(jar) = jar_after(on_disk.clone(), self.loaded.as_ref(), &self.jar) else {
            eprintln!("   [call] the session for {host} was dropped during the call; it stays dropped");
            self.jar.clear();
            self.loaded = None;
            self.jar_domains.clear();
            self.loaded_scope = None;
            return;
        };
        // A jar that didn't reach the disk is still this client's, but not what it read: the file keeps what it held,
        // so the next save measures against that and writes the change again, instead of taking the missing file for
        // a sign-out.
        let saved = write_jar(&path, &jar);
        if let Err(e) = unbrowse_files::private::narrow(&dir) {
            eprintln!("   [call] the jar folder for {host} was not narrowed to the owner: {e}");
        }
        self.jar = jar.clone();
        match saved {
            Ok(()) => self.loaded = Some(jar),
            Err(e) => {
                eprintln!("   [call] the session for {host} was not saved: {e}");
                self.loaded = on_disk;
            }
        }
        let scope_file = scope_path(&dir, &host);
        let on_scope: Option<HashMap<String, String>> = unbrowse_files::JAR.read_at(&scope_file).ok().flatten();
        let had_file = on_scope.is_some();
        if let Some(scope) = jar_after(on_scope.clone(), self.loaded_scope.as_ref(), &self.jar_domains) {
            // No scope file and nothing to put in it is no file to make; anything else is written the way the jar is
            // (the folder was narrowed with it).
            let mut saved = Ok(());
            if (had_file || !scope.is_empty()) && unbrowse_files::JAR.writable(&scope_file).is_ok() {
                saved = write_jar(&scope_file, &scope);
            }
            self.jar_domains = scope.clone();
            match saved {
                Ok(()) => self.loaded_scope = Some(scope),
                Err(e) => {
                    eprintln!("   [call] how far {host}'s cookies go was not saved: {e}");
                    self.loaded_scope = on_scope;
                }
            }
        } else {
            // The scope file went while this ran, as a sign-out takes both: its reach stays gone too.
            self.jar_domains.clear();
            self.loaded_scope = None;
        }
    }
}

/// A heal's fresh session in the jar. Its tokens are the route's; its cookies are the ones the browser sends to the
/// walked root's host, so they are this jar's only when the root is the jar's own host: another host's cookies never
/// enter it, and so are never sent where the jar's are. The cookies' recorded reach (`domains`) is part of the
/// session and joins with the cookies it describes, never without them.
///
/// The walk's cookies are all the browser holds for the host, so a cookie it no longer holds leaves the jar, as
/// `mint::jar_with` has it: the route's own tokens (`not_cookies`) aren't cookies and stay. A walk that reports no
/// cookie at all says nothing either way.
pub(super) fn merge_sighting(
    jar: &mut HashMap<String, String>,
    jar_host: Option<&str>,
    root: &str,
    session: crate::mint::MintedSession,
    not_cookies: &HashSet<String>,
    domains: &mut HashMap<String, String>,
) {
    let root_host = url::Url::parse(root).ok().and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()));
    if root_host.is_some() && root_host.as_deref() == jar_host && !session.cookies.is_empty() {
        jar.retain(|k, _| not_cookies.contains(k) || session.tokens.contains_key(k) || k.ends_with("-response"));
        jar.extend(session.cookies);
        // A cookie that left the jar leaves the record of how far it went, and the walk's own records stand.
        domains.retain(|k, _| jar.contains_key(k));
        domains.extend(session.domains);
    }
    jar.extend(session.tokens);
}

/// Writes a jar, or the reach of its cookies, as the owner's private file.
pub(super) fn write_jar(path: &std::path::Path, jar: &HashMap<String, String>) -> std::io::Result<()> {
    let json = unbrowse_files::JAR.to_vec_pretty(jar).map_err(std::io::Error::other)?;
    unbrowse_files::private::write(path, &json)
}

/// One save at a time, process-wide: a save reads the jar, changes it and writes it back.
pub(super) static JAR_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The jar to write when a client that read `loaded` holds `now` and the file holds `on_disk`: what the client changed
/// since it read, on top of the file. A session someone dropped since then (the file gone that was there) stays
/// dropped: None, nothing is written.
pub(super) fn jar_after(on_disk: Option<HashMap<String, String>>, loaded: Option<&HashMap<String, String>>, now: &HashMap<String, String>) -> Option<HashMap<String, String>> {
    if loaded.is_some() && on_disk.is_none() {
        return None;
    }
    let mut jar = on_disk.unwrap_or_default();
    let was = |k: &String| loaded.and_then(|l| l.get(k));
    jar.extend(now.iter().filter(|(k, v)| was(k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())));
    if let Some(l) = loaded {
        jar.retain(|k, _| now.contains_key(k) || !l.contains_key(k));
    }
    Some(jar)
}

/// Where the reach of a jar's cookies is kept, beside the jar itself: one file per jar, holding each cookie's
/// `Domain` when the site set it for more than one host. The suffix keeps it out of the jar's own name, so nothing
/// that reads `jars/<host>.json` ever reads this by mistake.
pub fn scope_path(dir: &std::path::Path, jar_name: &str) -> PathBuf {
    dir.join(format!("{jar_name}.json.scope"))
}

/// The name a route's session jar is kept under: its target's host (and port, when it names one).
pub fn jar_name(graph: &Graph) -> Option<String> {
    graph.steps.last().map(|s| s.url.split('/').nth(2).unwrap_or("site").to_string())
}
