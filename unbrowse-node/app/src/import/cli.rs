//! `unbrowse-node session …` from a shell: importing a site's session and saying what was kept.

use crate::{forget_session, import, read_input, sessions};

fn say_session(k: &import::Kept) {
    let host = &k.host;
    match &k.profile_error {
        None => println!("kept {} cookies for {host}: calls send them, and the node's browser opens the site signed in ({} profile{})", k.cookies, k.profiles, if k.profiles == 1 { "" } else { "s" }),
        Some(e) => println!("kept {} cookies for {host}: calls send them. The node's browser didn't take them ({e}); it signs in from the session the first time a call needs it", k.cookies),
    }
}

/// The node's browser sessions from a shell: the same one-site import the window offers, for scripts and headless
/// machines. Only the one host's cookies are kept, from the owner's browser (opened headless, so it decrypts them) or
/// from a cookie file, as the session calls send and in the node's browser profile for the host (`import.rs`).
///
///   unbrowse-node session list                  the sites the node holds a session for, and how many cookies each
///   unbrowse-node session import <host>         keep this browser's session for <host> as the node's
///   unbrowse-node session import <host> --from <file | ->
///                                               the same from a cookie file you exported (a cookie extension's JSON,
///                                               cookies.txt, a Playwright storage state, a Cookie header)
///   unbrowse-node session forget <host>         drop the node's session for <host>; the next call walks it again
pub(crate) fn session(args: &[String]) -> i32 {
    let a = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    let done = match (a(0), args.len()) {
        ("list", 1) => {
            for s in sessions() {
                println!("{}\t{} cookies", s.host, s.cookies);
            }
            Ok(())
        }
        ("import", 2) => import::session(a(1)).map(|k| say_session(&k)),
        ("import", 4) if a(2) == "--from" => read_input(a(3)).and_then(|text| import::session_from(a(1), &text)).map(|k| {
            say_session(&k);
            if a(3) != "-" {
                println!("the cookie file signs in as you: delete {} now", a(3));
            }
        }),
        ("forget", 2) => forget_session(a(1).to_string()).map(|_| println!("dropped the node's session for {}", a(1))),
        _ => {
            eprintln!("usage: unbrowse-node session list | import <host> [--from <cookie file | ->] | forget <host>");
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
