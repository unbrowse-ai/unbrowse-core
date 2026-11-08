//! `unbrowse-node agent-user`: the agents' own OS user, made, run as, checked and removed.

use unbrowse_core::{KeyStore, KeychainStore};

use crate::cli::agents::new_agent_key;
use crate::rootkey::{open_identity, root_store};
use crate::{agent_user, agents, store, tty};

const AGENT_USER_USAGE: &str = "usage: unbrowse-node agent-user install [--agent <index>] [--revoke-found] [--yes]   make the agents' OS user, unbrowse-agent, with a key of its own
       unbrowse-node agent-user run -- <program> [args…]                            run an agent (claude, codex, a script) as that user
       unbrowse-node agent-user status                                             check, as that user, that none of the owner's secrets can be read
       unbrowse-node agent-user remove [--yes]                                     remove the user and its home";

/// `unbrowse-node agent-user …`: agents as an OS user of their own (`agent_user`).
pub(crate) fn agent_user_cli(args: &[String]) -> i32 {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let done = match args.first().map(String::as_str) {
        Some("install") => {
            let index = match args.iter().position(|a| a == "--agent").map(|i| args.get(i + 1).and_then(|v| v.parse::<u32>().ok())) {
                None => Ok(None),
                Some(Some(i)) => Ok(Some(i)),
                Some(None) => Err(AGENT_USER_USAGE.to_string()),
            };
            index.and_then(|i| agent_user_install(i, flag("--revoke-found"), flag("--yes")))
        }
        Some("run") => {
            let program: Vec<String> = args.iter().skip(1).skip_while(|a| *a == "--").cloned().collect();
            if program.is_empty() {
                Err(AGENT_USER_USAGE.to_string())
            } else {
                return agent_user_run(&program);
            }
        }
        Some("status") => agent_user_status(),
        Some("remove") => agent_user_remove(flag("--yes")),
        _ => {
            eprintln!("{AGENT_USER_USAGE}");
            return 2;
        }
    };
    match done {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// The owner's OS user name, as the system has it.
fn owner_user_name() -> Result<String, String> {
    if cfg!(windows) {
        return std::env::var("USERNAME").map_err(|_| "USERNAME isn't set".to_string());
    }
    let out = std::process::Command::new("id").arg("-un").output().map_err(|e| format!("id -un: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Whether the agents' OS user is there already.
fn agent_user_exists() -> bool {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("net");
        c.args(["user", agent_user::NAME]);
        c
    } else {
        let mut c = std::process::Command::new("id");
        c.args(["-u", agent_user::NAME]);
        c
    };
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Runs `steps` in order, each one's stdin fed from its own `stdin`, stopping at the first that fails.
fn run_steps(steps: &[agent_user::Step]) -> Result<(), String> {
    use std::io::Write;
    for s in steps {
        eprintln!("- {}", s.what);
        let mut c = std::process::Command::new(&s.argv[0]);
        c.args(&s.argv[1..]).stdin(if s.stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::inherit() });
        let mut child = c.spawn().map_err(|e| format!("{}: {e}", s.argv[0]))?;
        if let (Some(text), Some(mut pipe)) = (&s.stdin, child.stdin.take()) {
            pipe.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("couldn't {} ({}: {status}): nothing after it was done", s.what, s.argv.join(" ")));
        }
    }
    Ok(())
}

/// Shows `steps` and asks the owner to go ahead, on the terminal, unless `yes`.
fn go_ahead(steps: &[agent_user::Step], yes: bool) -> Result<(), String> {
    let plan: String = steps.iter().map(|s| format!("  - {}\n", s.what)).collect();
    if yes {
        eprint!("{plan}");
        return Ok(());
    }
    let typed = tty::read_line(&format!("This will:\n{plan}Go ahead? [y/N] "))?;
    if matches!(typed.trim(), "y" | "Y" | "yes") { Ok(()) } else { Err("nothing was done".into()) }
}

/// The keystore item that keeps the agent user's Windows password, for `run`: in the owner's Credential Manager, which
/// the agent user can't read.
fn agent_user_password() -> Result<KeychainStore, String> {
    KeychainStore::new("unbrowse-agent-user", agent_user::NAME).map_err(|e| e.to_string())
}

fn agent_user_install(index: Option<u32>, revoke_found: bool, yes: bool) -> Result<String, String> {
    let os = agent_user::this_os();
    let owner = owner_user_name()?;
    let data = store::home();
    // An older node, or a copy, may have left the node's folder open to other users.
    let tightened = agent_user::keep_folder_private(&data)?;
    let keys = root_store()?;
    // A node that has never started makes its key here, as `agent new` does.
    open_identity(keys.as_ref())?;
    let root = unbrowse_core::RootKey::load(keys.as_ref()).map_err(|e| format!("the node's key: {e}"))?;
    let now = store::now();
    let live: Vec<agents::Agent> = agents::list().into_iter().filter(|a| !a.revoked && a.expires > now).collect();
    // Agents set up as the owner's user hold their tokens in the owner's files, where any program of that user reads them.
    let found: Vec<(std::path::PathBuf, agents::Agent)> = {
        let tokens: Vec<String> = live.iter().map(|a| agents::token_of(&root, a)).collect();
        agent_user::token_copies(&unbrowse_files::private::user_home(), &data, &tokens, 3)
            .into_iter()
            .filter_map(|p| {
                let text = std::fs::read_to_string(&p).ok()?;
                let a = live.iter().zip(&tokens).find(|(_, t)| text.contains(t.as_str()))?.0.clone();
                Some((p, a))
            })
            .collect()
    };
    let agent = match index {
        Some(i) => {
            let a = live.iter().find(|a| a.index == i).cloned().ok_or(format!("no live agent key {i}"))?;
            if found.iter().any(|(_, f)| f.index == i) {
                return Err(format!("agent key {i}'s token is in the owner's files already, where the owner's programs read it: give the agent user a new key (leave out --agent)"));
            }
            a
        }
        None => {
            let exposed: Vec<u32> = found.iter().map(|(_, a)| a.index).collect();
            match agent_user::own_key(live.iter().map(|a| (a.index, a.name.as_str())), &exposed).and_then(|i| live.iter().find(|a| a.index == i)) {
                Some(a) => a.clone(),
                None => new_agent_key(keys.as_ref(), &agent_user::key_name(), agents::AUTO_CAP_USDC, 365)?.0,
            }
        }
    };
    let env = agent_user::env_file(store::api_port(), &agents::token_of(&root, &agent));
    let there = agent_user_exists();
    let mac_id = if os == agent_user::Os::Mac {
        let list = |what: &[&str]| std::process::Command::new("dscl").args(what).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        let existing = there.then(|| std::process::Command::new("id").args(["-u", agent_user::NAME]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default());
        agent_user::mac_id(existing.as_deref(), &list(&[".", "-list", "/Users", "UniqueID"]), &list(&[".", "-list", "/Groups", "PrimaryGroupID"]))
    } else {
        None
    };
    let mut steps: Vec<agent_user::Step> = agent_user::install_steps(os, &owner, &env, mac_id)?.into_iter().filter(|s| !(there && s.make)).collect();
    if os == agent_user::Os::Windows && !there {
        let mut raw = [0u8; 24];
        getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
        let password = format!("Ub-{}", hex::encode(raw));
        agent_user_password()?.set(password.as_bytes()).map_err(|e| e.to_string())?;
        if let Some(s) = steps.first_mut() {
            s.stdin = Some(format!("{password}\n"));
        }
    }
    go_ahead(&steps, yes)?;
    run_steps(&steps)?;
    let mut said = vec![format!(
        "{} the OS user {} with agent key {} ({}). Run an agent as it: `unbrowse-node agent-user run -- <program>`. Check it: `unbrowse-node agent-user status`.",
        if there { "Refreshed" } else { "Made" },
        agent_user::NAME,
        agent.index,
        agent.name
    )];
    if !tightened.is_empty() {
        said.push(format!("Made {} paths in {} readable by you alone.", tightened.len(), data.display()));
    }
    if !found.is_empty() {
        said.push("These files of yours hold an agent key's token, which any program running as you can read. Remove the token from them, and set that agent up as the agent user instead:".into());
        for (p, a) in &found {
            said.push(format!("  {} (agent key {}, {})", p.display(), a.index, a.name));
        }
        if revoke_found {
            let mut indexes: Vec<u32> = found.iter().map(|(_, a)| a.index).collect();
            indexes.sort();
            indexes.dedup();
            for i in indexes {
                agents::revoke(i)?;
                said.push(format!("Revoked agent key {i}: its token no longer works."));
            }
        } else {
            said.push("`--revoke-found` revokes those keys once their agents run as the agent user.".into());
        }
    }
    Ok(said.join("\n"))
}

fn agent_user_run(program: &[String]) -> i32 {
    let status = if cfg!(windows) {
        let password = match agent_user_password().and_then(|k| k.get().map_err(|e| e.to_string())?.ok_or_else(|| "no password kept for the agent user: run `unbrowse-node agent-user install` first".to_string())) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        let child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &agent_user::run_windows_script(program)])
            .stdin(std::process::Stdio::piped())
            .spawn();
        child.and_then(|mut c| {
            use std::io::Write;
            if let Some(mut pipe) = c.stdin.take() {
                pipe.write_all(&password)?;
                pipe.write_all(b"\n")?;
            }
            c.wait()
        })
    } else {
        let argv = agent_user::run_argv(program);
        std::process::Command::new(&argv[0]).args(&argv[1..]).status()
    };
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("couldn't run it as {}: {e}", agent_user::NAME);
            1
        }
    }
}

fn agent_user_status() -> Result<String, String> {
    if !agent_user_exists() {
        return Err(format!("there is no OS user {}: `unbrowse-node agent-user install` makes it", agent_user::NAME));
    }
    let data = store::home();
    let paths = agent_user::owner_secrets(&data);
    let readable: Vec<String> = if cfg!(windows) {
        let list = paths.iter().map(|p| format!("'{}'", p.to_string_lossy().replace('\'', "''"))).collect::<Vec<_>>().join(",");
        let probe = format!("foreach ($f in @({list})) {{ try {{ if (Test-Path -PathType Container $f) {{ Get-ChildItem $f -ErrorAction Stop | Out-Null }} else {{ Get-Content $f -TotalCount 1 -ErrorAction Stop | Out-Null }}; Write-Output $f }} catch {{}} }}; Write-Output '{}'", agent_user::PROBED);
        // Written in the agent's own folder, which the owner reads too: the owner's temp folder is closed to it.
        let out = agent_user::home(agent_user::Os::Windows).join("probe.txt");
        let _ = std::fs::remove_file(&out);
        let code = agent_user_run(&["powershell".into(), "-NoProfile".into(), "-Command".into(), format!("& {{ {probe} }} | Out-File -Encoding utf8 '{}'", out.to_string_lossy())]);
        if code != 0 {
            return Err(format!("couldn't run the check as {} (exit {code})", agent_user::NAME));
        }
        let text: String = std::fs::read_to_string(&out).unwrap_or_default().lines().map(|l| format!("{}\n", l.trim_start_matches('\u{feff}').trim())).filter(|l| l.trim() != "").collect();
        agent_user::probed(&text).ok_or_else(|| format!("the check as {} didn't run to the end", agent_user::NAME))?
    } else {
        let argv = agent_user::probe_argv(&paths);
        let out = std::process::Command::new(&argv[0]).args(&argv[1..]).output().map_err(|e| e.to_string())?;
        match agent_user::probed(&String::from_utf8_lossy(&out.stdout)) {
            Some(read) if out.status.success() => read,
            _ => return Err(format!("couldn't run the check as {}: {} (is the sudoers rule there? `agent-user install` writes it)", agent_user::NAME, String::from_utf8_lossy(&out.stderr).trim())),
        }
    };
    if !readable.is_empty() {
        return Err(format!("{} can read these of the owner's:\n  {}\n`unbrowse-node agent-user install` makes them the owner's alone again", agent_user::NAME, readable.join("\n  ")));
    }
    Ok(format!("{} is there, and can read none of the {} paths in {} (the owner's token, keys and secrets)", agent_user::NAME, paths.len(), data.display()))
}

fn agent_user_remove(yes: bool) -> Result<String, String> {
    let steps = agent_user::remove_steps(agent_user::this_os());
    go_ahead(&steps, yes)?;
    run_steps(&steps)?;
    if cfg!(windows) {
        let _ = agent_user_password().and_then(|k| k.delete().map_err(|e| e.to_string()));
    }
    Ok(format!("Removed the OS user {}. Its agent key still works until you revoke it (the window's Money, Agents, or the SDK's agent_revoke).", agent_user::NAME))
}
