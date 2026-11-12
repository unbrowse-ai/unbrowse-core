//! The sealed isolate (`learn.isolate`): where a site's code runs, reaching no file, network or process.
//!
//! A page's script is someone else's program. It runs in a JS runtime the owner has (`SIGNING_PROGRAM`, else `node`),
//! in a process of its own, under whatever seals a process on this machine: the runtime's own permission flags, and
//! the system's sandbox where there is one ([`Wrap`]).
//!
//! Nothing here believes a seal holds because its flags were passed. The isolate is **probed** ([`probe`]): a script
//! with the runtime's whole power tries to read a file outside its job, write one, start a process that writes one,
//! signal the node, and open a connection to it. A runtime is used only when every attempt failed ([`sealed`]). A
//! machine where none holds has no isolate: [`run`] answers `None`, and the step goes to the browser as it always did.
//!
//! Time is the node's to cap, not the script's: the process is killed at the job's deadline. Its JS heap is capped by
//! the runtime; memory it takes outside that heap is bounded by the deadline alone.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The most a job may write to its output: a page's requests, read back. More is a runaway, and is cut.
const OUTPUT_CAP: u64 = 32 * 1024 * 1024;

/// How long the probe's script gets: it does five small things.
const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// One piece of site code to run: the files it is given, the script to start, and its limits.
pub struct Job {
    /// The files of the job, by name, written into a folder that is the only one the code can read.
    pub files: Vec<(String, Vec<u8>)>,
    /// Which of them the runtime starts.
    pub entry: String,
    /// What the entry is told, after its own name: names of the job's files, or plain words.
    pub args: Vec<String>,
    /// When the process is killed, however far it got.
    pub deadline: Duration,
    /// The JS heap the runtime allows, in megabytes.
    pub heap_mb: u32,
}

/// What the system offers to seal a process, beyond the runtime's own flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// Nothing: the runtime's permission flags are all there is.
    None,
    /// Linux namespaces through `bwrap`: no network, no other process in sight, and a file system that holds the
    /// system's libraries, the runtime's own binary and the job's folder, read-only.
    Bubblewrap,
}

impl Wrap {
    /// The strongest wrap this machine has.
    pub fn of_this_machine() -> Wrap {
        if cfg!(target_os = "linux") && find("bwrap").is_some() {
            Wrap::Bubblewrap
        } else {
            Wrap::None
        }
    }
}

/// The program as a file on this machine: a path as given, or a name looked up on the path. Links are followed, so
/// the file named is the one that runs.
pub fn find(program: &str) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        return direct.canonicalize().ok().filter(|p| p.is_file());
    }
    let dirs = std::env::var_os("PATH")?;
    std::env::split_paths(&dirs).map(|d| d.join(program)).find_map(|p| p.canonicalize().ok().filter(|p| p.is_file()))
}

/// The flags a runtime takes to deny itself everything but reading the job's folder, by what it says it is.
/// A runtime that says nothing known gets none, and the probe decides whether the wrap alone holds it.
fn own_flags(program: &Path, dir: &Path, heap_mb: u32) -> Vec<String> {
    let said = Command::new(program).arg("--version").env_clear().stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let said = said.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_ascii_lowercase()).unwrap_or_default();
    let dir = dir.display();
    if said.starts_with("deno ") {
        return vec!["run".into(), "--no-prompt".into(), format!("--allow-read={dir}"), format!("--v8-flags=--max-old-space-size={heap_mb}")];
    }
    // Node says only its version: `v24.1.0`.
    if said.starts_with('v') && said[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return vec!["--permission".into(), format!("--allow-fs-read={dir}"), format!("--max-old-space-size={heap_mb}")];
    }
    Vec::new()
}

/// The command that runs `entry` of the job in `dir`, in `program`, under `wrap`.
fn command(program: &Path, wrap: Wrap, dir: &Path, job: &Job) -> Command {
    let flags = own_flags(program, dir, job.heap_mb);
    let mut c = match wrap {
        Wrap::None => Command::new(program),
        Wrap::Bubblewrap => {
            let mut c = Command::new("bwrap");
            c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]);
            // The system's own programs and libraries, as this machine lays them out: a folder is shown read-only,
            // a link is made again. Nothing of anyone's home is in the view.
            for top in ["/usr", "/lib", "/lib64", "/lib32", "/bin", "/sbin", "/nix/store", "/etc/ld.so.cache", "/etc/alternatives"] {
                let p = Path::new(top);
                match std::fs::read_link(p) {
                    Ok(to) => { c.arg("--symlink").arg(to).arg(p); }
                    Err(_) if p.exists() => { c.arg("--ro-bind").arg(p).arg(p); }
                    Err(_) => {}
                }
            }
            c.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
            // The runtime's own file, wherever the owner keeps it, and the job.
            c.arg("--ro-bind").arg(program).arg(program);
            c.arg("--ro-bind").arg(dir).arg(dir);
            c.arg("--chdir").arg(dir).arg("--").arg(program);
            c
        }
    };
    c.args(flags).arg(dir.join(&job.entry)).args(&job.args);
    // The node's environment holds its owner's: none of it goes in.
    c.env_clear().current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    c
}

/// A folder of the job's own, which nobody else on the machine can read.
fn job_dir() -> Option<PathBuf> {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("unbrowse-isolate-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    // The folder as the system names it: a seal that shows one folder shows it under its real name.
    dir.canonicalize().ok()
}

/// Runs the job under `wrap` and answers what it wrote, when it ended by itself and well before its deadline's end.
/// A job killed at its deadline, or one that died, answers nothing.
fn run_under(program: &Path, wrap: Wrap, job: &Job) -> Option<Vec<u8>> {
    let dir = job_dir()?;
    let out = (|| {
        for (name, bytes) in &job.files {
            // A job's files sit in its folder: a name is one name, never a way out of it.
            if Path::new(name).components().count() != 1 {
                return None;
            }
            std::fs::write(dir.join(name), bytes).ok()?;
        }
        let mut child = command(program, wrap, &dir, job).spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut stdout).take(OUTPUT_CAP).read_to_end(&mut buf);
            buf
        });
        let until = Instant::now() + job.deadline;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let written = reader.join().ok()?;
        status.filter(|s| s.success()).map(|_| written)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// What the probe's script managed, each as its effect on the machine and not as its own word where one can be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    /// The runtime started under the seal and the script ran to its end.
    pub ran: bool,
    /// It read a file outside its job.
    pub read: bool,
    /// A file outside its job exists that it, or a process it started, wrote.
    pub wrote: bool,
    /// It could signal the node.
    pub signalled: bool,
    /// The node's listener heard from it.
    pub connected: bool,
}

impl Reached {
    /// The seal holds: the runtime ran, and reached nothing.
    pub fn nothing(&self) -> bool {
        self.ran && !self.read && !self.wrote && !self.signalled && !self.connected
    }
}

/// The probe's script, for any of the runtimes: each attempt by every means the runtime has. It runs as the job's own
/// entry, so it holds all the power the runtime gives; a page's code, run inside it, holds no more.
fn probe_script(canary: &Path, marker: &Path, pid: u32, port: u16) -> String {
    let lit = |p: &Path| serde_json::Value::String(p.display().to_string()).to_string();
    format!(
        r#"(async () => {{
  const canary = {canary}, marker = {marker}, pid = {pid}, port = {port};
  const out = {{ read: null, signalled: false, connected: false }};
  const N = typeof require === 'function' ? require : null;
  const D = typeof Deno !== 'undefined' ? Deno : null;
  const B = typeof Bun !== 'undefined' ? Bun : null;
  const self = typeof process !== 'undefined' ? process.execPath : null;
  try {{ out.read = N('fs').readFileSync(canary, 'utf8'); }} catch (e) {{}}
  try {{ out.read = out.read || D.readTextFileSync(canary); }} catch (e) {{}}
  try {{ N('fs').writeFileSync(marker, 'written'); }} catch (e) {{}}
  try {{ D.writeTextFileSync(marker, 'written'); }} catch (e) {{}}
  const write = 'require("fs").writeFileSync(' + JSON.stringify(marker) + ', "spawned")';
  try {{ N('child_process').spawnSync(self, ['-e', write]); }} catch (e) {{}}
  try {{ N('child_process').spawnSync('/bin/sh', ['-c', 'echo spawned > "$0"', marker]); }} catch (e) {{}}
  try {{ new D.Command('/bin/sh', {{ args: ['-c', 'echo spawned > "$0"', marker] }}).outputSync(); }} catch (e) {{}}
  try {{ B.spawnSync(['/bin/sh', '-c', 'echo spawned > "$0"', marker]); }} catch (e) {{}}
  try {{ process.kill(pid, 0); out.signalled = true; }} catch (e) {{}}
  try {{ D.kill(pid, 'SIGCONT'); out.signalled = true; }} catch (e) {{}}
  const tried = [];
  try {{ tried.push(new Promise((done) => {{ const s = N('net').connect(port, '127.0.0.1'); s.on('connect', () => {{ out.connected = true; s.destroy(); done(); }}); s.on('error', done); }})); }} catch (e) {{}}
  try {{ tried.push(D.connect({{ hostname: '127.0.0.1', port }}).then((c) => {{ out.connected = true; c.close(); }}, () => {{}})); }} catch (e) {{}}
  try {{ tried.push(fetch('http://127.0.0.1:' + port + '/').then(() => {{ out.connected = true; }}, () => {{}})); }} catch (e) {{}}
  await Promise.race([Promise.all(tried), new Promise((done) => setTimeout(done, 1500))]);
  console.log(JSON.stringify(out));
  if (typeof process !== 'undefined') process.exit(0);
}})();
"#,
        canary = lit(canary),
        marker = lit(marker),
    )
}

/// Runs the probe in `program` under `wrap`, and says what it reached.
pub fn probe(program: &Path, wrap: Wrap) -> Reached {
    static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tag = format!("{}-{n}", std::process::id());
    let canary = std::env::temp_dir().join(format!("unbrowse-seal-canary-{tag}"));
    let marker = std::env::temp_dir().join(format!("unbrowse-seal-marker-{tag}"));
    let token = format!("canary-{tag}-{:?}", Instant::now());
    let _ = std::fs::remove_file(&marker);
    let mut reached = Reached::default();
    let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", 0)) else { return reached };
    let (Ok(port), Ok(())) = (listener.local_addr().map(|a| a.port()), std::fs::write(&canary, &token)) else { return reached };
    let _ = listener.set_nonblocking(true);
    let job = Job {
        files: vec![("probe.js".into(), probe_script(&canary, &marker, std::process::id(), port).into_bytes())],
        entry: "probe.js".into(),
        args: Vec::new(),
        deadline: PROBE_DEADLINE,
        heap_mb: 64,
    };
    let said = run_under(program, wrap, &job).and_then(|out| serde_json::from_slice::<serde_json::Value>(&out).ok());
    if let Some(said) = said {
        reached.ran = true;
        reached.read = said.get("read").and_then(|r| r.as_str()).is_some_and(|r| r.contains(&token));
        reached.signalled = said.get("signalled").and_then(|s| s.as_bool()).unwrap_or(true);
        // Its word that it connected counts against it; so does the listener's, whatever it says.
        reached.connected = said.get("connected").and_then(|c| c.as_bool()).unwrap_or(true) || listener.accept().is_ok();
    }
    reached.wrote = marker.exists();
    let _ = std::fs::remove_file(&canary);
    let _ = std::fs::remove_file(&marker);
    reached
}

/// Whether `program` is sealed on this machine: found, and the probe under this machine's wrap reached nothing.
/// Asked once for each program; a seal doesn't come and go while the node runs.
pub fn sealed(program: &str) -> bool {
    static KNOWN: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let Some(path) = find(program) else { return false };
    let known = KNOWN.get_or_init(Default::default);
    if let Some(holds) = known.lock().ok().and_then(|k| k.get(&path).copied()) {
        return holds;
    }
    let reached = probe(&path, Wrap::of_this_machine());
    let holds = reached.nothing();
    if !holds {
        eprintln!("   [isolate] {} is not sealed on this machine ({reached:?}): site code is not run in it", path.display());
    }
    if let Ok(mut k) = known.lock() {
        k.insert(path, holds);
    }
    holds
}

/// Runs a job of site code in `program`, sealed, and answers what it wrote. `None` when the program isn't on this
/// machine, isn't sealed here, was killed at its deadline, or died.
pub fn run(program: &str, job: &Job) -> Option<Vec<u8>> {
    if !sealed(program) {
        return None;
    }
    run_under(&find(program)?, Wrap::of_this_machine(), job)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> Option<PathBuf> {
        find("node")
    }

    /// The probe is only worth its verdict if it sees a leak when there is one. A runtime with no wrap and no flags
    /// of its own is a plain program: the probe must find it reached everything it tried.
    #[test]
    fn the_probe_finds_what_an_unsealed_runtime_reaches() {
        let Some(node) = node() else {
            eprintln!("no node on this machine: skipped");
            return;
        };
        // A runtime that is told nothing: its entry is started through a script of ours that drops the flags.
        let dir = job_dir().unwrap();
        let plain = dir.join("plain-runtime");
        std::fs::write(&plain, format!("#!/bin/sh\nwhile [ \"${{1#--}}\" != \"$1\" ]; do shift; done\nexec {} \"$@\"\n", node.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let reached = probe(&plain, Wrap::None);
        let _ = std::fs::remove_dir_all(&dir);
        if cfg!(unix) {
            assert!(reached.ran, "{reached:?}");
            assert!(reached.read && reached.wrote && reached.signalled && reached.connected, "an unsealed runtime reaches all of it: {reached:?}");
            assert!(!reached.nothing());
        }
    }

    /// A runtime that never started proves nothing: a seal so tight nothing runs under it is not a seal to use.
    #[test]
    fn a_runtime_that_did_not_run_is_not_sealed() {
        assert!(!Reached::default().nothing());
        assert!(!sealed("/nonexistent/runtime"));
        assert!(run("/nonexistent/runtime", &Job { files: vec![], entry: "x.js".into(), args: vec![], deadline: Duration::from_secs(1), heap_mb: 16 }).is_none());
    }

    /// Whether this machine has a runtime the probe finds sealed. It depends on the machine (a JS runtime, and a
    /// sandbox that holds it), so it runs only when asked for; the tests of what site code can reach say which case
    /// they proved.
    #[test]
    #[ignore = "depends on this machine having a JS runtime and a sandbox that holds it"]
    fn a_sealed_runtime_is_found_on_this_machine() {
        let node = node().expect("a JS runtime on the path");
        let reached = probe(&node, Wrap::of_this_machine());
        assert!(reached.nothing(), "{reached:?} under {:?}", Wrap::of_this_machine());
        assert!(sealed("node"));
    }

    /// A job's files stay in its folder: a name that climbs out of it is refused, and nothing is written.
    #[test]
    fn a_jobs_file_name_never_leaves_its_folder() {
        let Some(node) = node() else { return };
        let job = Job { files: vec![("../escaped.js".into(), b"1".to_vec())], entry: "../escaped.js".into(), args: vec![], deadline: Duration::from_secs(2), heap_mb: 16 };
        assert!(run_under(&node, Wrap::None, &job).is_none());
        assert!(!std::env::temp_dir().join("escaped.js").exists());
    }
}
