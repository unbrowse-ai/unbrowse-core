//! Plays the agent: browses with the Unbrowse fork of agent-browser while the node's passive
//! capture is on. It never starts or stops a recording; the node reads the session log.

use std::path::PathBuf;
use std::process::Command;

/// The fork's binary: `UNBROWSE_BROWSER`, else the default checkout location.
pub fn browser() -> Option<PathBuf> {
    let path = std::env::var_os("UNBROWSE_BROWSER").map(PathBuf::from).or_else(|| {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("unbrowse-browser/cli/target/debug/agent-browser"))
    })?;
    path.exists().then_some(path)
}

pub struct Agent {
    bin: PathBuf,
    session: String,
    capture_dir: PathBuf,
}

impl Agent {
    pub fn new(session: &str) -> Self {
        let session = format!("{session}-{}", std::process::id());
        let capture_dir = std::env::temp_dir().join(format!("unbrowse-capture-{}", std::process::id()));
        let _ = std::fs::remove_file(capture_dir.join(format!("{session}.jsonl")));
        Self { bin: browser().unwrap(), session, capture_dir }
    }

    pub fn run(&self, args: &[&str]) -> String {
        let out = Command::new(&self.bin)
            .env("UNBROWSE_CAPTURE_DIR", &self.capture_dir)
            .arg("--session")
            .arg(&self.session)
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "agent-browser {args:?} failed: {text}{}", String::from_utf8_lossy(&out.stderr));
        text
    }

    /// Ends the session and returns the capture log the node would read.
    pub fn finish(self) -> String {
        self.run(&["close"]);
        std::fs::read_to_string(self.capture_dir.join(format!("{}.jsonl", self.session))).unwrap()
    }
}
