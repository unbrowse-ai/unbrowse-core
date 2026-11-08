use super::*;

fn owners_record() -> Record {
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    Record::new_with(&RootKey::load(&keys).unwrap(), "the owner's own words", 10).unwrap()
}

/// The count of wrong passphrases is what the lock stands on, so taking it away must not open the door: a program
/// guessing could delete it after every guess. A passphrase once set always has one.
#[test]
fn deleting_the_count_of_wrong_passphrases_never_lifts_the_lock() {
    let _home = store::scratch_home("tries-gone");
    let record = owners_record();
    keep_passphrase(&record).unwrap();
    for _ in 0..TRIES_BEFORE_LOCK {
        assert_eq!(check(&record, "a guess at them"), Ok(false));
    }
    assert!(check(&record, "the owner's own words").unwrap_err().contains("too many wrong"));
    std::fs::remove_file(tries_file()).unwrap();
    assert!(check(&record, "the owner's own words").unwrap_err().contains("too many wrong"), "the file went, and the lock stays");
}

/// Setting a passphrase again keeps the count as it is, so a lock running stays running.
#[test]
fn setting_a_passphrase_starts_a_count_and_keeps_one_already_there() {
    let _home = store::scratch_home("tries-set");
    let record = owners_record();
    keep_passphrase(&record).unwrap();
    assert_eq!(check(&record, "the owner's own words"), Ok(true), "a passphrase just set takes its owner's words");
    for _ in 0..TRIES_BEFORE_LOCK {
        assert_eq!(check(&record, "a guess at them"), Ok(false));
    }
    keep_passphrase(&record).unwrap();
    assert!(check(&record, "the owner's own words").is_err());
}

/// A lock read from a file that doesn't read is written down, so it runs out. Left unwritten it would restart at
/// every check, and the one way out would be to delete the file.
#[test]
fn a_spoiled_count_locks_for_a_while_not_for_good() {
    let _home = store::scratch_home("tries-spoiled");
    let record = owners_record();
    keep_passphrase(&record).unwrap();
    std::fs::write(tries_file(), "not a count").unwrap();
    assert!(check(&record, "the owner's own words").unwrap_err().contains("too many wrong"));
    let kept: Tries = serde_json::from_slice(&std::fs::read(tries_file()).unwrap()).expect("written whole again");
    assert!(kept.locked_until > store::now());
    std::fs::write(tries_file(), serde_json::to_string(&Tries { wrong: 0, locked_until: store::now() - 1 }).unwrap()).unwrap();
    assert_eq!(check(&record, "the owner's own words"), Ok(true), "and it ran out");
}

/// The passphrase can be right and the question gone: its wait ran out as the answer came. The owner is told what
/// happened, never that something was allowed that no one heard.
#[test]
fn a_yes_no_one_waits_for_is_never_called_allowed() {
    let home = store::scratch_home("confirm-gone");
    let record = owners_record();
    keep_passphrase(&record).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    drop(rx);
    waiting().push(Waiting { id: "no-one-left".into(), question: "a question".into(), until: store::now() + 60, record, wrong: 0, answer: Some(tx) });
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().on_thread_start(move || store::use_home(&home)).build().unwrap();
    let said = rt.block_on(confirm("no-one-left".into(), Some("the owner's own words".into())));
    waiting().retain(|w| w.id != "no-one-left");
    assert!(said.is_err(), "{said:?}");
}

/// External security review round 3, 2026-11-04. A dialog program that was started and then killed, crashed or
/// ended in a way it never does for a real answer is the owner's no, never "couldn't show one": that would fall
/// back on the owner passphrase, which a program that kills the dialog may know or have set.
#[test]
fn a_dialog_that_was_killed_or_failed_is_a_no_never_a_fallback() {
    for p in [Program::Osascript, Program::PowerShell, Program::Zenity, Program::Kdialog] {
        for (code, out, err) in [(None, "", ""), (Some(-1), "", ""), (Some(70), "", "connection invalid"), (Some(255), "", "")] {
            assert!(matches!(judged(p, code, out, err), Shown::Answered(Err(_))), "{p:?} ended {code:?}: a no, never a fallback");
        }
    }
    assert!(matches!(judged(Program::Zenity, Some(0), "", ""), Shown::Answered(Ok(()))));
    assert!(matches!(judged(Program::Osascript, Some(0), "button returned:Allow, gave up:false", ""), Shown::Answered(Ok(()))));
    assert!(matches!(judged(Program::Osascript, Some(0), "button returned:Allow, gave up:true", ""), Shown::Answered(Err(_))), "the wait ran out");
    assert!(answer_of(Program::Osascript, Some(1), "", "execution error: User canceled. (-128)").unwrap_err().contains("said no"));
    assert!(matches!(judged(Program::PowerShell, Some(0), "OK\r\n", ""), Shown::Answered(Ok(()))));
    assert!(matches!(judged(Program::PowerShell, Some(0), "Cancel", ""), Shown::Answered(Err(_))));
    assert!(answer_of(Program::Zenity, None, "", "").unwrap_err().contains("killed"));
}

/// External security review round 3, 2026-11-04. The node runs each dialog program from the system's own folders,
/// never one found on PATH, where this user's programs can put a fake that answers yes.
#[test]
fn dialog_programs_come_from_the_systems_folders_never_from_path() {
    let system = std::path::Path::new(r"C:\Windows\System32");
    for os in ["macos", "windows", "linux", "freebsd"] {
        let found = places(os, system);
        assert!(!found.is_empty(), "{os}");
        for (_, path) in &found {
            let shown = path.to_string_lossy().replace('\\', "/");
            assert!(shown.starts_with('/') || shown.starts_with("C:/"), "{os}: {shown} is a full path");
            assert!(!shown.contains("/usr/local/") && !shown.contains("/home/") && !shown.contains("/Users/"), "{os}: {shown} is the system's");
        }
    }
    assert_eq!(places("macos", system)[0].1, std::path::Path::new("/usr/bin/osascript"));
}

/// External security review round 3, 2026-11-04. A question shows what it says: control characters and
/// right-to-left or invisible formatting in a site's or an agent's words are dropped; and each question carries its
/// own request id, so two that read alike still look different.
#[test]
fn a_question_is_plain_text_and_two_alike_still_differ() {
    crate::owner_dialog::answer_in_test(Some(false));
    let sly = "Show the password for me\u{202E}moc.elpmaxe\u{202C} on a.example?\r\x1b[2K\u{200B}\u{2066}x\u{2069}";
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for _ in 0..2 {
        assert!(rt.block_on(ask(None, sly.into())).is_err());
    }
    let asked = asked_in_test();
    assert_eq!(asked.len(), 2);
    for q in &asked {
        assert!(q.chars().all(|c| c == '\n' || !(c.is_control() || hidden(c))), "{q:?}");
        assert!(q.contains("moc.elpmaxe on a.example?"), "{q:?}");
        assert!(q.contains("Request "), "{q:?}");
    }
    assert_ne!(asked[0], asked[1], "the same question twice shows two ids");
    assert_eq!(plain("a\tb\nc\u{7f}\u{feff}"), "a b\nc");
}
