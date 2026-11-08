use super::*;

/// On every OS the agent user has no password (no one logs in as it), no admin rights and no group the owner's
/// files are shared with, a home only it reads, and settings only it reads, written from stdin: the token is never
/// an argument `ps` shows.
#[test]
fn the_agent_user_has_no_password_no_admin_and_a_private_home() {
    let env = env_file(7788, "tok-secret");
    for os in [Os::Linux, Os::Mac, Os::Windows] {
        let steps = install_steps(os, "lewis", &env, Some(450)).unwrap();
        let all: Vec<String> = steps.iter().flat_map(|s| s.argv.clone()).collect();
        assert!(all.iter().all(|a| !a.contains("tok-secret")), "{os:?}: the token is never an argument");
        assert!(steps.iter().any(|s| s.stdin.as_deref() == Some(env.as_str())), "{os:?}: the settings go in on stdin");
        let joined = all.join(" ");
        for admin in ["wheel", "admin", "sudo ALL", "Administrators", "staff", "-G ", "--groups"] {
            assert!(!joined.contains(admin), "{os:?} puts the agent user in {admin}: {joined}");
        }
        match os {
            Os::Linux => {
                assert!(joined.contains("useradd --system --user-group"));
                assert!(joined.contains("chmod 0700 /var/lib/unbrowse-agent"));
                assert!(!joined.contains("--password"));
            }
            Os::Mac => {
                assert!(joined.contains("Password *"), "no password");
                assert!(joined.contains("PrimaryGroupID 450"), "its own group");
                assert!(joined.contains("chmod 0700 /Users/unbrowse-agent"));
            }
            Os::Windows => {
                assert!(joined.contains("S-1-5-32-545"), "a standard user");
                assert!(joined.contains("/inheritance:r"), "its folder keeps no inherited access");
            }
        }
    }
    assert!(install_steps(Os::Mac, "lewis", &env, None).is_err(), "no free id: nothing is made");
    assert!(install_steps(Os::Linux, NAME, &env, None).is_err(), "run as the owner, never as the agent user");
}

/// The sudoers rule lets the owner run programs as the agent user and gives nobody anything else; a name that
/// could change what the line means is refused before anything is written.
#[test]
fn the_sudoers_rule_names_the_owner_and_grants_only_the_agent_user() {
    let rule = sudoers_rule("lewis").unwrap();
    let lines: Vec<&str> = rule.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(lines, ["Defaults>unbrowse-agent use_pty", "lewis ALL=(unbrowse-agent) NOPASSWD: ALL"]);
    for bad in ["lewis ALL=(ALL)", "a,b", "-x", "", "x\nroot ALL=(ALL) ALL", "%admin"] {
        assert!(sudoers_rule(bad).is_err(), "{bad:?}");
    }
}

/// An install cut short leaves a user that exists and steps that never ran. Only what truly can't run twice is
/// skipped the next time, so a Mac user with a password field still unset, or a home still open, gets finished.
#[test]
fn an_install_cut_short_is_finished_by_the_next() {
    let rerun = |os: Os| -> String {
        let steps = install_steps(os, "lewis", "", Some(450)).unwrap();
        steps.iter().filter(|s| !s.make).map(|s| s.argv.join(" ")).collect::<Vec<_>>().join("\n")
    };
    let linux = rerun(Os::Linux);
    assert!(linux.contains("chmod 0700") && !linux.contains("useradd"), "{linux}");
    let mac = rerun(Os::Mac);
    for needed in ["Password *", "IsHidden 1", "NFSHomeDirectory", "mkdir -p", "chown 450:450", "chmod 0700"] {
        assert!(mac.contains(needed), "{needed} in {mac}");
    }
    let windows = rerun(Os::Windows);
    assert!(windows.contains("icacls") && !windows.contains("New-LocalUser"), "{windows}");
}

/// Run again on a user that exists, every Mac step carries that user's id, never the next free one: a new id would
/// move the user off the home it owns.
#[test]
fn a_mac_user_that_exists_keeps_its_id() {
    let (users, groups) = ("root 0\nunbrowse-agent 401\n", "wheel 0\nunbrowse-agent 401\n");
    assert_eq!(mac_id(Some("401\n"), users, groups), Some(401));
    assert_eq!(mac_id(None, users, groups), Some(402), "a new user takes a free one");
    assert_eq!(mac_id(Some("no such user"), users, groups), None, "and nothing is guessed");
}

/// Each try of an install used to leave another live key. The agent user's own key is used again, unless its token
/// is in the owner's files.
#[test]
fn an_install_run_again_uses_the_key_it_made() {
    let name = key_name();
    let live = || [(1, "my laptop"), (4, name.as_str()), (7, name.as_str())].into_iter();
    assert_eq!(own_key(live(), &[]), Some(4));
    assert_eq!(own_key(live(), &[4]), Some(7), "not one the owner's programs can read");
    assert_eq!(own_key(live(), &[4, 7]), None);
    assert_eq!(own_key([(1, "my laptop")].into_iter(), &[]), None);
}

/// External security review round 3, 2026-11-04. The agent user has no login shell (an install from before this
/// takes it away too), and what it runs gets a terminal of sudo's own, never the owner's, where it could push keys
/// in that the owner's shell runs after it exits.
#[test]
fn the_agent_user_has_no_login_shell_and_no_terminal_of_the_owners() {
    for (os, no_shell) in [(Os::Linux, NO_SHELL_LINUX), (Os::Mac, NO_SHELL_MAC)] {
        let steps = install_steps(os, "lewis", "", Some(450)).unwrap();
        let joined = steps.iter().map(|s| s.argv.join(" ")).collect::<Vec<_>>().join("\n");
        assert!(!joined.contains("/bin/sh ") && !joined.contains("/bin/zsh"), "{os:?}: no login shell: {joined}");
        assert!(steps.iter().any(|s| !s.make && s.argv.iter().any(|a| a == no_shell)), "{os:?}: taken away on every install, an older user's too");
    }
    let rule = sudoers_rule("lewis").unwrap();
    assert!(rule.lines().any(|l| l == "Defaults>unbrowse-agent use_pty"), "{rule}");
}

/// External security review round 3, 2026-11-04. The Windows folder is never a value of the environment that could
/// mean something in the Administrator shell's script, and every path the script carries is quoted.
#[test]
fn no_environment_value_is_read_as_script_in_the_admin_shell() {
    let sly = r"C:\ProgramData'; Remove-Item -Recurse -Force C:\Users; '";
    let default = windows_home(None);
    assert!(default.starts_with(r"C:\ProgramData"));
    assert_eq!(windows_home(Some(sly)), default, "a value with a quote and a ; is never used");
    assert_eq!(windows_home(Some("$(evil)")), default);
    assert!(windows_home(Some(r"D:\Data")).starts_with(r"D:\Data"), "a plain path is");
    assert_eq!(ps_quote("it's"), "'it''s'");
    let scripts: Vec<String> = install_steps(Os::Windows, "lewis", "", None).unwrap().into_iter().chain(remove_steps(Os::Windows)).map(|s| s.argv.join(" ")).collect();
    let home = home(Os::Windows).to_string_lossy().to_string();
    for s in scripts.iter().filter(|s| s.contains(&home)) {
        assert!(s.match_indices(&home).all(|(i, _)| s[..i].ends_with('\'')), "the folder only ever starts a quoted string: {s}");
    }
}

#[test]
fn a_mac_id_is_free_in_both_lists_and_hidden() {
    let users = "_www 70\nlewis 501\n_unbrowse 401\n";
    let groups = "staff 20\nsomething 402\n";
    assert_eq!(free_mac_id(users, groups), Some(403));
    let full: String = (401..500).map(|i| format!("u{i} {i}\n")).collect();
    assert_eq!(free_mac_id(&full, ""), None);
}

/// `run` reads the agent's settings as the agent user and runs the program with its arguments as they are, never
/// through a shell that would read them again.
#[test]
fn run_passes_the_program_and_its_arguments_as_they_are() {
    let argv = run_argv(&["claude".into(), "--print".into(), "a; rm -rf ~".into()]);
    assert_eq!(&argv[..4], ["sudo", "-u", NAME, "-H"]);
    assert_eq!(argv.last().unwrap(), "a; rm -rf ~", "one argument, never read as script");
    let win = run_windows_script(&["claude".into(), "it's".into()]);
    assert!(win.contains("$i.UserName = 'unbrowse-agent'") && win.contains("-EncodedCommand"), "{win}");
    assert!(win.starts_with("$ErrorActionPreference = 'Stop'"), "a program that never started fails the run: {win}");
    assert!(!win.contains("it's") && !win.contains("claude"), "the program goes encoded, never as script text: {win}");
    let encoded = win.split("-EncodedCommand ").nth(1).unwrap().split('\'').next().unwrap();
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    let inner = String::from_utf16(&bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).unwrap();
    assert!(inner.contains("& 'claude' 'it''s'"), "{inner}");
}

/// The probe runs to the end whatever it can't read, and lists only what it could: a last path it can't read
/// (the answer hoped for) is never taken for the probe failing. Run here as this user, without the `sudo -u`.
#[cfg(unix)]
#[test]
fn the_probe_lists_what_it_could_read_and_runs_to_the_end() {
    let dir = std::env::temp_dir().join(format!("unbrowse-agent-user-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("open"), "x").unwrap();
    let paths = [dir.clone(), dir.join("open"), dir.join("not-there")];
    let argv = probe_argv(&paths);
    assert_eq!(&argv[..4], ["sudo", "-n", "-u", NAME]);
    let out = std::process::Command::new(&argv[4]).args(&argv[5..]).output().unwrap();
    assert!(out.status.success(), "the probe ran to the end: {out:?}");
    let read = probed(&String::from_utf8_lossy(&out.stdout)).expect("its last line");
    assert_eq!(read, [dir.to_string_lossy().to_string(), dir.join("open").to_string_lossy().to_string()]);
    assert_eq!(probed("half a probe\n"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The migration finds every file in the owner's home that holds a live agent key's token (an agent set up as the
/// owner's user), and nothing in the node's own folder.
#[test]
fn the_migration_finds_each_copy_of_an_agent_token_in_the_owners_files() {
    let home = std::env::temp_dir().join(format!("unbrowse-agent-user-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let data = home.join(".unbrowse");
    std::fs::create_dir_all(home.join(".config/agent")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(home.join("node_modules/x")).unwrap();
    std::fs::write(home.join(".zshrc"), "export UNBROWSE_AGENT_TOKEN=tok-one\n").unwrap();
    std::fs::write(home.join(".config/agent/settings.json"), "{\"bearer\": \"tok-two\"}").unwrap();
    std::fs::write(home.join(".config/agent/other.json"), "{}").unwrap();
    std::fs::write(data.join("agents.json"), "tok-one").unwrap();
    std::fs::write(home.join("node_modules/x/a.js"), "tok-one").unwrap();
    let found = token_copies(&home, &data, &["tok-one".into(), "tok-two".into()], 3);
    assert_eq!(found, [home.join(".config/agent/settings.json"), home.join(".zshrc")]);
    assert!(token_copies(&home, &data, &[], 3).is_empty());
    let _ = std::fs::remove_dir_all(&home);
}

/// The node's folder and everything directly in it become the owner's alone, whatever an older install left them
/// as, so the agent user can neither list nor read them.
#[cfg(unix)]
#[test]
fn the_nodes_folder_becomes_the_owners_alone() {
    use std::os::unix::fs::PermissionsExt;
    let data = std::env::temp_dir().join(format!("unbrowse-agent-user-perms-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(data.join("routes")).unwrap();
    for f in ["owner.token", "root.key", "vault.sealed.json"] {
        std::fs::write(data.join(f), "x").unwrap();
        std::fs::set_permissions(data.join(f), std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(data.join("routes"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let changed = keep_folder_private(&data).unwrap();
    assert_eq!(changed.len(), 5, "{changed:?}");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&data.join("routes")), 0o700);
    assert_eq!(mode(&data.join("owner.token")), 0o600);
    assert!(keep_folder_private(&data).unwrap().is_empty(), "nothing left to change");
    let _ = std::fs::remove_dir_all(&data);
}
