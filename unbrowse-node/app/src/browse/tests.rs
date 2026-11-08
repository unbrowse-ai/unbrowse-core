/// External security review (round 4 follow-up, untangle 2026-11-06): every check of where a script ran fails
/// closed the same way. A holds file that couldn't be read, or a page a scripted tab opened, counts for a tab the
/// node fills a secret into, a tab it hands the owner, and the page the owner's window types into alike.
#[test]
fn every_scope_fails_closed_on_unreadable_holds_and_a_scripted_tabs_popup() {
    let page = |t: &str| (t == "t-1").then(|| "T-1".to_string());
    let none: [String; 0] = [];
    for scope in [Scope::Tab("t-2"), Scope::Page("T-2")] {
        assert!(!may_have_run(false, &none, scope, page), "nothing ran");
        assert!(may_have_run(true, &none, scope, page), "the holds couldn't be read");
        assert!(may_have_run(false, &[OPENED_BY_A_SCRIPT.to_string()], scope, page), "a popup a scripted tab opened is open");
        assert!(!may_have_run(false, &["t-1".to_string()], scope, page), "another tab, on another page");
    }
    assert!(may_have_run(false, &["t-2".to_string()], Scope::Tab("t-2"), page), "this tab");
    assert!(may_have_run(false, &["t-3".to_string()], Scope::Page("T-2"), page), "a scripted tab whose page can't be named");
}

/// A click on a radio or a box changes what the page's controls hold, not its text: read without their refs, the
/// snapshot tells the two apart, and two snapshots of the same state read the same whatever refs they hand out.
#[test]
fn a_control_that_changed_state_is_a_change() {
    let before = "- radio \"Small\" [checked=false, ref=e5]\n- radio \"Large\" [checked=false, ref=e7]";
    let after = "- radio \"Small\" [checked=false, ref=e5]\n- radio \"Large\" [checked=true, ref=e7]";
    let renumbered = "- radio \"Small\" [checked=false, ref=e15]\n- radio \"Large\" [checked=false, ref=e17]";
    assert_ne!(controls_state(before), controls_state(after));
    assert_eq!(controls_state(before), controls_state(renumbered));
}

/// A walled step (a call the site answers 403) runs in the browser by shelling out to the node's browser program:
/// it is named by a file that exists, never by the in-process engine's placeholder, which no machine can run.
#[test]
fn a_walled_step_runs_a_browser_program_that_exists() {
    match binary() {
        Ok(_) => {
            let program = step_program().expect("a program");
            assert!(std::path::Path::new(&program).is_file() && std::path::Path::new(&program).is_absolute(), "{program}");
            assert_ne!(program, "in-process");
        }
        Err(_) => assert!(step_program().is_none()),
    }
}

/// The walk that exposed it: a company's reviews, signed out. Clicking the list's Next left the page as it was
/// (the same address, the same "Viewing 1 - 3 of 52"), and the reply said done; opening page 2's address landed on
/// the sign-in, naming page 2 to come back to. Both need the owner. A click that changed the page, and a page
/// that opened as asked, are done.
#[test]
fn a_click_that_changes_nothing_says_it_needs_the_owner() {
    use super::{came_to, Came, Look};
    let reviews = "https://www.glassdoor.sg/Reviews/Open-Government-Products-Reviews-E2503777.htm?sort.sortType=RD&sort.ascending=false";
    let on = Look { url: reviews.into(), content: 52 };
    assert_eq!(came_to("click", None, Some(&on), Some(&on.clone())), Came::Unchanged);
    assert_eq!(came_to("click", None, Some(&on), Some(&Look { content: 53, ..on.clone() })), Came::Done, "the content changed");
    assert_eq!(came_to("click", None, Some(&on), Some(&Look { url: format!("{reviews}#reviews"), ..on.clone() })), Came::Done, "the address changed");
    assert_eq!(came_to("fill", None, Some(&on), Some(&on.clone())), Came::Done, "typing changes no address");
    assert_eq!(came_to("click", None, None, Some(&on)), Came::Done, "what the browser couldn't say is done, as it said");
    let page2 = "https://www.glassdoor.sg/Reviews/Open-Government-Products-Reviews-E2503777_P2.htm?sort.sortType=RD&sort.ascending=false";
    let login = Look { url: "https://www.glassdoor.com/member/profile/login?reason=bot-detection&postLoginUrl=https%3A%2F%2Fwww.glassdoor.sg%2FReviews%2FOpen-Government-Products-Reviews-E2503777_P2.htm%3Fsort.sortType%3DRD%26sort.ascending%3Dfalse".into(), content: 1 };
    assert_eq!(came_to("open", Some(page2), Some(&on), Some(&login)), Came::Walled { at: login.url.clone() });
    assert_eq!(came_to("click", None, Some(&Look { url: page2.into(), content: 2 }), Some(&login)), Came::Walled { at: login.url.clone() }, "a click that lands on a wall");
    assert_eq!(came_to("open", Some(page2), None, Some(&Look { url: page2.into(), content: 3 })), Came::Done);
}

/// The same rule on another site's walk: a registrar's control panel, opened signed out, landed on its sign-in on
/// another host of the site, which names the panel by its path alone.
#[test]
fn a_page_opened_onto_a_sign_in_that_names_it_needs_the_owner() {
    use super::{came_to, Came, Look};
    let panel = "https://ap.www.namecheap.com/domains/domaincontrolpanel/example.si/domain";
    let signin = Look { url: "https://www.namecheap.com/myaccount/login/?ReturnUrl=%2fdomains%2fdomaincontrolpanel%2fexample.si%2fdomain".into(), content: 7 };
    assert_eq!(came_to("open", Some(panel), None, Some(&signin)), Came::Walled { at: signin.url.clone() });
}

/// Each browsing session has its own tab, named so the browser takes it as a label, and every command of the
/// session names it; a command for no session names none, never one the node was started with.
#[test]
fn each_session_acts_in_its_own_tab() {
    let (a, b) = (super::tab_of("1:mcp:aaa"), super::tab_of("1:mcp:bbb"));
    assert_ne!(a, b);
    assert_ne!(super::tab_of("1:x"), super::tab_of("2:x"), "one name on two keys");
    for t in [&a, &b] {
        assert!(t.starts_with(|c: char| c.is_ascii_alphabetic()) && t.chars().all(|c| c.is_ascii_alphanumeric()), "{t}");
        assert!(!t.contains("mcp"), "a tab's name says nothing of its session");
    }
    let env = |tab: Option<&str>| {
        let mut cmd = std::process::Command::new("agent-browser");
        super::in_tab(&mut cmd, tab);
        cmd.get_envs().find(|(k, _)| *k == "AGENT_BROWSER_TAB").map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    };
    assert_eq!(env(Some(&a)), Some(Some(a.clone())));
    assert_eq!(env(None), Some(None), "removed, not inherited");
}

/// A command that names no site acts on the site its own session browsed last, never the one another session did.
#[test]
fn a_command_naming_no_site_acts_where_its_own_session_was() {
    super::browsed("7:mcp:one", "one.example");
    super::browsed("7:mcp:two", "two.example");
    assert_eq!(super::site_for(&args(&["get", "url"]), None, "7:mcp:one").unwrap().0, "one.example");
    assert_eq!(super::site_for(&args(&["get", "url"]), None, "7:mcp:two").unwrap().0, "two.example");
    assert!(super::site_for(&args(&["get", "url"]), None, "7:mcp:three").is_err(), "a session that browsed nothing opens a page first");
    assert_eq!(super::last_site("7:mcp:one").as_deref(), Some("one.example"));
}

/// A home short enough for a socket under it: a test's usual folder can run past what a socket's path may hold.
fn short_home(name: &str) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = if cfg!(unix) { std::path::PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let dir = root.join(format!("ub-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    store::use_home(&dir);
    dir
}

/// A browser answering at `site`'s door, for as long as what this returns is held.
#[cfg(unix)]
fn browser_at(site: &str) -> std::os::unix::net::UnixListener {
    std::os::unix::net::UnixListener::bind(door(site)).unwrap()
}
#[cfg(windows)]
fn browser_at(site: &str) -> std::net::TcpListener {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(door(site), l.local_addr().unwrap().port().to_string()).unwrap();
    l
}

/// A browser that died leaves its door file behind, and that file is no browser: not to the owner's window, to what
/// a restart holds on to, or to the list of what is running.
#[test]
fn a_door_file_nothing_answers_at_is_no_browser() {
    let home = short_home("dead-door");
    std::fs::create_dir_all(sockets()).unwrap();
    let site = "dead-door.example";
    drop(browser_at(site));
    assert!(door(site).exists(), "the file stays");
    assert!(!running(site));
    OPENED.locked().push(site.to_string());
    assert!(!open_sites().contains(&site.to_string()), "nothing for the owner to take over");
    assert!(!doors().contains(&door_name(site)));
    let browser = browser_at("live-door.example");
    assert!(running("live-door.example") && doors().contains(&door_name("live-door.example")));
    drop(browser);
    OPENED.locked().retain(|s| s != site);
    let _ = std::fs::remove_dir_all(home);
}

/// The node's notes of its browsers are memory; the browsers outlive it. The one still answering comes back to its
/// notice, so its pages can close and the owner can reach it; one that died since doesn't, and neither does a file
/// that names another site's browser.
#[test]
fn a_browser_that_outlived_the_node_is_found_again() {
    let home = short_home("found");
    std::fs::create_dir_all(sockets()).unwrap();
    let (alive, dead) = ("found-alive.example", "found-dead.example");
    runs_in(&sockets(), alive, &store::profile_dir("www.found-alive.example"));
    runs_in(&sockets(), dead, &store::profile_dir(dead));
    let _browser = browser_at(alive);
    drop(browser_at(dead));
    find_browsers();
    assert!(open_sites().contains(&alive.to_string()));
    assert!(!OPENED.locked().contains(&dead.to_string()));
    find_browsers();
    assert_eq!(OPENED.locked().iter().filter(|s| *s == alive).count(), 1, "found once");
    OPENED.locked().retain(|s| s != alive);
    assert_eq!(site_of_files(&spelled("shop.example"), "/p/www.shop.example", spelled).as_deref(), Some("shop.example"));
    assert_eq!(site_of_files(&spelled("shop.example"), "/p/other.example", spelled), None);
    let _ = std::fs::remove_dir_all(home);
}

/// A browser that went by itself leaves nothing behind for the next one to inherit, just as one closed does: no tab
/// the owner's window would show, and no hold on a page that no longer exists.
#[test]
fn what_the_node_held_of_a_browser_goes_with_it_however_it_went() {
    let home = short_home("went");
    std::fs::create_dir_all(sockets()).unwrap();
    let site = "went-away.example";
    runs_in(&sockets(), site, &store::profile_dir(site));
    OPENED.locked().push(site.to_string());
    to_front(site, "1:went");
    set_goal(site, "1:went", "read the page");
    browsed("1:went", site);
    TYPED.locked().push((site.to_string(), "hello".to_string()));
    keep_place(site, "vault:went-away.example:me", "document:W1", "https://went-away.example/a");
    assert!(holds_a_secret(site, "document:W1"));
    sweep_idle();
    assert!(!holds_a_secret(site, "document:W1"), "the page went with it");
    assert_eq!(front_tab(site), None);
    assert!(!OPENED.locked().contains(&site.to_string()));
    assert_eq!(last_site("1:went"), None);
    assert!(!typed_on(site));
    assert!(!profile_file(&sockets(), site).exists(), "the next browser is launched afresh");
    let _ = std::fs::remove_dir_all(home);
}

/// A close that failed on a browser still running changes nothing the node holds of it; a browser that isn't there
/// is gone whatever the close said.
#[test]
fn a_close_counts_when_the_browser_went() {
    assert!(browser_went(true, true), "it said it closed, and its door lingers a moment");
    assert!(browser_went(false, false), "the close failed on a browser that died");
    assert!(!browser_went(false, true), "still running, every hold stands");
}

/// A tab the node closed itself is said to its session, by the command that would otherwise have found a new, empty
/// tab under the same name, until it opens another page.
#[test]
fn a_session_hears_that_the_node_took_its_tab() {
    let home = short_home("taken");
    let (site, session) = ("taken.example", "1:taken");
    let tab = tab_of(session);
    to_front(site, session);
    browsed(session, site);
    tab_taken(site, &tab, false);
    let said = tab_taken_from(&tab, &args(&["snapshot"])).expect("told");
    assert!(said.contains("room") && said.contains("open the page again"), "{said}");
    assert!(act(&args(&["snapshot"]), None, "agent", session).unwrap_err().contains("closed"), "with no last site left, the same");
    assert!(tab_taken_from(&tab, &args(&["get", "url"])).is_some(), "until it moves on");
    assert_eq!(tab_taken_from(&tab, &args(&["open", "https://taken.example/"])), None);
    assert_eq!(tab_taken_from(&tab, &args(&["snapshot"])), None);
    tab_taken(site, &tab, true);
    assert!(tab_taken_from(&tab, &args(&["snapshot"])).unwrap().contains("without a command"));
    let _ = std::fs::remove_dir_all(home);
}

/// A page that shows a vault password before the node filled it (the QA login page's hint) still never shows it
/// to the agent: the reply says the login's name (QA check 5).
#[test]
fn a_vault_password_a_page_shows_before_any_fill_is_hidden() {
    super::know("hint.example", "SuperSecretPassword!", "vault:hint.example:tomsmith");
    assert_eq!(
        super::unsaid("hint.example", "Enter tomsmith for the username and SuperSecretPassword! for the password.".into()),
        "Enter tomsmith for the username and vault:hint.example:tomsmith for the password."
    );
    assert_eq!(super::unsaid("other.example", "SuperSecretPassword!".into()), "SuperSecretPassword!", "only on the login's own site");
    super::know("short.example", "abc", "vault:short.example:me");
    assert_eq!(super::unsaid("short.example", "abc".into()), "abc", "too short to hide everywhere a page says it");
}

/// Two agents on one site share its browser and its log. A route is named to the session whose step sent its
/// call, not to the one whose later command ran the learn (QA check 10: a "sign in" one session drove was named
/// in another's reply to `close`).
#[test]
fn a_learned_route_goes_to_the_session_whose_step_sent_it() {
    let site = "shared.example";
    super::note_acted(site, "10:default", 100.0); // opens the login page, signs in
    super::note_acted(site, "10:qa-b", 200.0); // opens another page, then closes its tab
    super::credit_learned(site, "10:qa-b", "sign-in", 150.0);
    assert_eq!(super::learned(site, "10:default"), ["sign-in"], "the sign-in call went out during the default session's step");
    assert!(super::learned(site, "10:qa-b").is_empty(), "qa-b's close ran the learn but sent nothing");
    super::credit_learned(site, "10:qa-b", "dropdown", 210.0);
    assert_eq!(super::learned(site, "10:qa-b"), ["dropdown"]);
    assert_eq!(super::acting_at(site, 50.0), None, "nobody had acted on the site yet");
    super::credit_learned(site, "10:qa-c", "early", 50.0);
    assert_eq!(super::learned(site, "10:qa-c"), ["early"], "with no session acting yet, the asking session's");
}

/// A browse reply names the routes its own session's browsing learned, never another session's on the same site;
/// one session closing its tab forgets only its own.
#[test]
fn a_route_one_session_learned_is_never_named_to_another() {
    let site = "learned.example";
    super::to_front(site, "8:a");
    super::to_front(site, "8:b");
    super::note_learned(site, "8:a", "read-archive");
    super::note_learned(site, "8:b", "post-listing");
    super::note_learned(site, "8:a", "read-archive");
    assert_eq!(super::learned(site, "8:a"), ["read-archive"]);
    assert_eq!(super::learned(site, "8:b"), ["post-listing"]);
    assert!(super::learned(site, "8:c").is_empty());
    super::TABS.locked().retain(|h| !(h.site == site && h.tab == super::tab_of("8:a")));
    super::forget_learned(site, "8:a");
    assert!(super::learned(site, "8:a").is_empty());
    assert_eq!(super::learned(site, "8:b"), ["post-listing"], "the other session's stays");
}

/// Goals are each session's: one session closing (its goal cleared) leaves another's in place, and a session that
/// gave none has none, whatever another came to do on the site.
#[test]
fn a_goal_is_the_session_s_that_gave_it() {
    let site = "goals.example";
    super::set_goal(site, "9:a", "read archived snapshots");
    super::set_goal(site, "9:b", "post a listing");
    assert_eq!(super::goal_of(site, "9:a").as_deref(), Some("read archived snapshots"));
    assert_eq!(super::goal_of(site, "9:b").as_deref(), Some("post a listing"));
    assert_eq!(super::goal_of(site, "9:c"), None);
    super::set_goal(site, "9:b", "");
    assert_eq!(super::goal_of(site, "9:b"), None);
    assert_eq!(super::goal_of(site, "9:a").as_deref(), Some("read archived snapshots"));
}

/// The owner's window shows the tab of the session that acted on the site last, or asked for the owner.
#[test]
fn the_owner_sees_the_tab_of_the_session_that_asked() {
    let site = "front.example";
    assert_eq!(super::front_tab(site), None);
    super::to_front(site, "10:a");
    super::to_front(site, "10:b");
    assert_eq!(super::front_tab(site), Some(super::tab_of("10:b")));
    super::to_front(site, "10:a");
    assert_eq!(super::front_tab(site), Some(super::tab_of("10:a")));
    assert_eq!(super::others(site, &super::tab_of("10:a")), 1);
}

/// While an agent's ask waits on the owner, the window shows the asking session's tab, though another session's
/// command (one already under way when the ask came) acted on the site since; once the ask is answered, the last
/// to act is shown again.
#[test]
fn while_an_ask_waits_the_owner_sees_the_asking_sessions_tab() {
    let site = "asking.example";
    super::to_front(site, "12:a");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let asking = super::tab_of("12:a");
    let waiting = rt.spawn(async move { crate::hands::ask("asking.example", Some(&asking), "sign in", "agent", std::time::Duration::from_secs(30), None, |_| {}).await });
    while !crate::hands::asks().iter().any(|a| a.site == site) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    super::to_front(site, "12:b");
    assert_eq!(super::shown_tab(site), Some(super::tab_of("12:a")), "the asking session's page, not the last to act");
    crate::hands::answer(site, crate::hands::Answer::Done);
    rt.block_on(waiting).unwrap();
    assert_eq!(super::shown_tab(site), Some(super::tab_of("12:b")));
}

/// `close` from a session closes its own tab while another session has one, and closes nothing when it has no
/// tab there itself: never the browser other sessions' pages are open in. The node's heal tab is nobody's.
#[test]
fn close_never_closes_the_browser_under_another_sessions_tab() {
    use super::Closing;
    let (mine, other, heal) = (super::tab_of("13:a"), super::tab_of("13:b"), super::heal_tab());
    let labels = |l: &[&String]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(super::closing(Some(&labels(&[&mine, &other])), &mine, 0), Closing::Tab);
    assert_eq!(super::closing(Some(&labels(&[&other])), &mine, 0), Closing::Nothing, "no tab of its own: nothing, not the browser");
    assert_eq!(super::closing(Some(&labels(&[&other])), &mine, 1), Closing::Nothing);
    assert_eq!(super::closing(Some(&labels(&[&mine])), &mine, 0), Closing::Browser, "the last session closes the browser");
    assert_eq!(super::closing(Some(&labels(&[&mine, &heal])), &mine, 0), Closing::Browser, "the heal tab keeps nothing open");
    assert_eq!(super::closing(Some(&[]), &mine, 0), Closing::Browser);
    assert_eq!(super::closing(None, &mine, 1), Closing::Nothing, "a browser that can't list its tabs, with others noted, stays");
    assert_eq!(super::closing(None, &mine, 0), Closing::Browser);
    // The heal tab is never another session's.
    let site = "heal.example";
    super::to_front(site, super::HEAL);
    assert_eq!(super::others(site, &mine), 0);
}

/// A page handed to an agent that never came back is the browser's last tab, which a browser won't close: when every
/// tab of a site's browser has gone idle and nothing is about to act, the browser closes, never only its tabs.
#[test]
fn a_browser_whose_every_tab_went_idle_closes_whole() {
    let s = |v: &[&str]| v.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    assert!(super::closes_the_browser(&s(&["t0"]), &s(&["t0"]), None), "the one page nobody came back to");
    assert!(super::closes_the_browser(&s(&["t0", "t1"]), &s(&["t1", "t0"]), None));
    assert!(!super::closes_the_browser(&s(&["t0", "t1"]), &s(&["t1"]), None), "another session's tab keeps it open");
    assert!(!super::closes_the_browser(&s(&["t0", "heal"]), &s(&["t0"]), None), "a heal in progress keeps it open");
    assert!(!super::closes_the_browser(&s(&["t0"]), &s(&["t0"]), Some("t1")), "a tab about to act keeps it open");
    assert!(!super::closes_the_browser(&s(&["t0"]), &s(&[]), None), "nothing idle, nothing closes");
}

/// A session's tab that went unused for a while closes; past the cap, a new session's tab takes the place of the
/// one unused longest. Never the tab acting now, nor the one an ask waiting on the owner is about.
#[test]
fn idle_tabs_close_and_a_site_holds_a_few() {
    use std::time::Duration;
    let idle = super::TAB_IDLE;
    let open = |n: usize, f: &dyn Fn(usize) -> Duration| (0..n).map(|i| (format!("t{i}"), f(i))).collect::<Vec<_>>();
    assert_eq!(super::to_close(&open(3, &|i| if i == 1 { idle } else { Duration::ZERO }), Some("t0"), None), ["t1"]);
    assert!(super::to_close(&open(3, &|_| idle), Some("t0"), Some("t1")).iter().all(|t| t != "t0" && t != "t1"), "acting and asked stay");
    let full = open(super::TABS_PER_SITE, &|i| Duration::from_secs(i as u64));
    assert_eq!(super::to_close(&full, Some("new"), None), [format!("t{}", super::TABS_PER_SITE - 1)], "the one unused longest makes room");
    assert!(super::to_close(&full, Some("t0"), None).is_empty(), "a tab already open needs no room");
    assert!(super::to_close(&open(super::TABS_PER_SITE - 1, &|_| Duration::from_secs(5)), Some("new"), None).is_empty());
    // With nothing about to act, the background pass: only what went idle closes, and a full browser keeps the rest.
    assert_eq!(super::to_close(&open(3, &|i| if i == 1 { idle } else { Duration::ZERO }), None, None), ["t1"], "a page nobody came back to");
    assert!(super::to_close(&open(3, &|_| Duration::from_secs(5)), None, None).is_empty(), "pages in use stay");
    assert!(super::to_close(&full, None, None).is_empty(), "no new tab needs room");
    assert_eq!(super::to_close(&open(2, &|_| idle), None, Some("t0")), ["t1"], "an ask waiting on the owner keeps its tab");
}

/// The node's own housekeeping (a secret the owner typed, taken out of the walk record) never waits its turn
/// behind the agents' commands on the site, and a browser that doesn't take it is said, never passed over.
#[cfg(unix)]
#[test]
fn forgetting_a_secret_never_waits_behind_the_agents_commands() {
    use std::io::{BufRead, BufReader, Write};
    // A short home: a socket's path has to fit in a few dozen bytes.
    let home = std::path::PathBuf::from(format!("/tmp/ubf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    crate::store::use_home(&home);
    let site = "f.example";
    std::fs::create_dir_all(super::sockets()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(super::door(site)).unwrap();
    let heard = std::thread::spawn(move || loop {
        let (mut s, _) = listener.accept().unwrap();
        let mut line = String::new();
        // Asking whether a browser is there sends nothing.
        if BufReader::new(&s).read_line(&mut line).unwrap_or(0) == 0 {
            continue;
        }
        s.write_all(b"{\"success\":true,\"data\":{\"named\":null,\"queued\":true}}\n").unwrap();
        return line;
    });
    // An agent's long command holds the site's turn.
    let gate = super::gate(&format!("site:{site}"));
    let _agents = gate.locked();
    let (tx, rx) = std::sync::mpsc::channel();
    let h = home.clone();
    std::thread::spawn(move || {
        crate::store::use_home(&h);
        let _ = tx.send(super::forget(site, "Owner-Typed-77"));
    });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(Ok(())), "answered without waiting for the agents' turn");
    let sent: serde_json::Value = serde_json::from_str(&heard.join().unwrap()).unwrap();
    assert_eq!((sent["action"].as_str(), sent["value"].as_str(), sent["noLaunch"].as_bool()), (Some("capture_forget"), Some("Owner-Typed-77"), Some(true)));
    // Nothing answers at the browser's socket any more: the secret may still be in the record, and that is said.
    assert!(super::forget(site, "Owner-Typed-77").is_err());
    let _ = std::fs::remove_dir_all(&home);
}

/// What the node notes per session stays bounded however many sessions come and go.
#[test]
fn per_session_notes_stay_bounded() {
    for n in 0..(super::LAST_KEPT + 50) {
        super::browsed(&format!("14:{n}"), "bounded.example");
    }
    assert!(super::LAST.locked().len() <= super::LAST_KEPT);
    assert_eq!(super::last_site(&format!("14:{}", super::LAST_KEPT + 49)).as_deref(), Some("bounded.example"), "the newest stay");
    for n in 0..(super::LEARNED_KEPT + 50) {
        super::note_learned("bounded.example", &format!("14:{n}"), "r");
    }
    assert!(super::LEARNED.locked().len() <= super::LEARNED_KEPT);
    super::to_front("bounded.example", "14:gone");
    super::note_learned("bounded.example", "14:gone", "r2");
    super::set_goal("bounded.example", "14:gone", "read");
    super::forget_session("bounded.example", "14:gone");
    assert!(super::learned("bounded.example", "14:gone").is_empty());
    assert!(!super::TABS.locked().iter().any(|h| h.session == "14:gone"));
}

/// An eval's `--timeout <ms>` goes where the browser reads it, before the script, wherever the agent put it.
#[test]
fn an_evals_timeout_goes_before_its_script() {
    let want = args(&["eval", "--timeout", "60000", "await slow()"]);
    assert_eq!(super::script_timeout_first(&args(&["eval", "await slow()", "--timeout", "60000"])), want);
    assert_eq!(super::script_timeout_first(&want), want);
    assert_eq!(super::script_timeout_first(&args(&["eval", "1"])), args(&["eval", "1"]));
    assert_eq!(super::script_timeout_first(&args(&["wait", "--text", "x", "--timeout", "5"])), args(&["wait", "--text", "x", "--timeout", "5"]));
    assert!(super::site_for(&args(&["eval", "--timeout", "60000", "1"]), Some("a.example"), "").is_ok());
}

/// A browser that wants a profile another holds waits for it to be given back, instead of failing on the
/// profile's lock; one held past the wait goes ahead as it would have.
#[test]
fn a_second_browser_waits_for_the_profile_instead_of_failing_on_its_lock() {
    let profile = std::env::temp_dir().join(format!("unbrowse-profile-hold-{}", std::process::id()));
    let first = super::hold_profile(&profile);
    let (tx, rx) = std::sync::mpsc::channel();
    let p2 = profile.clone();
    let second = std::thread::spawn(move || {
        let held = super::hold_profile(&p2);
        tx.send(held.0.is_some()).unwrap();
    });
    assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "the second waits while the first holds it");
    drop(first);
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(true), "and has it once given back");
    second.join().unwrap();
    let other = super::hold_profile(&profile.join("other"));
    assert!(other.0.is_some(), "another profile is never held up");
}

/// A browser already running in a profile is found by the address it wrote there, and only when the browser
/// answering at that port is the one that wrote it.
#[test]
fn a_browser_running_in_a_profile_is_found_by_the_address_it_wrote() {
    use std::io::{Read, Write};
    let profile = std::env::temp_dir().join(format!("unbrowse-profile-port-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&profile);
    assert_eq!(super::listening_in(&profile), None, "no browser wrote one");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten().take(2) {
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.0 200 OK\r\n\r\n{\"webSocketDebuggerUrl\": \"ws://127.0.0.1/devtools/browser/abc\"}");
        }
    });
    std::fs::write(profile.join("DevToolsActivePort"), format!("{port}\n/devtools/browser/abc\n")).unwrap();
    assert_eq!(super::listening_in(&profile), Some(format!("ws://127.0.0.1:{port}/devtools/browser/abc")));
    std::fs::write(profile.join("DevToolsActivePort"), format!("{port}\n/devtools/browser/other\n")).unwrap();
    assert_eq!(super::listening_in(&profile), None, "another browser took the port");
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn a_request_carrying_what_was_typed_is_one_that_landed() {
    let line = |u: &str, body: &str| format!(r#"{{"type":"exchange","entry":{{"request":{{"url":"{u}","postData":{{"text":{body}}}}}}}}}"#);
    let typed = vec!["rust async".to_string()];
    assert!(super::carries_typed(&line("https://api.search.example/q?query=rust%20async", "\"\""), &typed));
    assert!(super::carries_typed(&line("https://api.search.example/q?query=rust+async", "\"\""), &typed));
    assert!(super::carries_typed(&line("https://api.search.example/q", r#""{\"params\":\"rust async\"}""#), &typed));
    assert!(!super::carries_typed(&line("https://ads.tracker.example/pixel", "\"\""), &typed));
    assert!(!super::carries_typed(&line("https://api.search.example/q?query=rust%20async", "\"\""), &[]));
}

#[test]
fn only_the_sites_own_calls_keep_a_click_waiting() {
    let line = |u: &str| format!(r#"{{"type":"exchange","entry":{{"request":{{"url":"{u}"}}}}}}"#);
    assert!(super::own_exchange(&line("https://www.shop.example/api/send"), "shop.example"));
    assert!(super::own_exchange(&line("https://shop.example/"), "shop.example"));
    assert!(!super::own_exchange(&line("https://ads.tracker.example/pixel"), "shop.example"));
    assert!(!super::own_exchange(&line("https://notshop.example/"), "shop.example"));
    assert!(!super::own_exchange(r#"{"type":"action","kind":"click"}"#, "shop.example"));
}

use super::*;

#[test]
fn every_command_after_a_page_opens_launches_the_browser_the_same() {
    let sockets = std::env::temp_dir().join(format!("unbrowse-launch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sockets);
    let profiles = Path::new("/p");
    runs_in(&sockets, "shop.example", Path::new("/p/www.shop.example"));
    let first = launch(&sockets, profiles, "shop.example");
    assert_eq!(first[..2], ["--profile".to_string(), "/p/www.shop.example".to_string()]);
    // A page of another host of the site opens in the browser that is open, and the next command says the same.
    runs_in(&sockets, "shop.example", Path::new("/p/help.shop.example"));
    assert_eq!(launch(&sockets, profiles, "shop.example"), first);
    let _ = std::fs::remove_dir_all(&sockets);
}

/// 13.16.0 passed the egress proxy's switches as arguments of their own after `--args`, and the browser CLI read the
/// first of them as the command: every browse answered "Unknown command: --proxy-server=…". The launch is flag and
/// value pairs only, and every switch, the proxy's among them, rides in the one comma-separated `--args` value.
#[test]
fn the_browsers_switches_ride_in_one_args_value() {
    let sockets = std::env::temp_dir().join(format!("unbrowse-launch-args-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sockets);
    let l = launch(&sockets, Path::new("/p"), "shop.example");
    assert_eq!(l.len(), 4, "flag and value pairs only, nothing the CLI would read as a command: {l:?}");
    assert_eq!((l[0].as_str(), l[2].as_str()), ("--profile", "--args"), "{l:?}");
    let switches: Vec<&str> = l[3].split(',').collect();
    assert!(switches.iter().all(|s| s.starts_with("--")), "every switch whole, none split by a comma: {switches:?}");
    assert!(switches.contains(&"--disable-blink-features=AutomationControlled"), "{switches:?}");
    if let Some(proxy) = unbrowse_learn::proxy::flags() {
        for f in &proxy {
            assert!(switches.contains(&f.as_str()), "the egress proxy's {f} goes in --args: {switches:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&sockets);
}

/// A command before any page of the site has opened, or after its browser closed, still runs in the site's own
/// profile: a browser launched with none would be the one every profile-less browser on this machine shares.
#[test]
fn a_session_always_runs_in_its_sites_own_profile() {
    let sockets = std::env::temp_dir().join(format!("unbrowse-own-profile-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sockets);
    let profiles = Path::new("/p");
    let own = |site: &str| launch(&sockets, profiles, site)[..2].to_vec();
    assert_eq!(own("shop.example"), ["--profile", "/p/shop.example"]);
    runs_in(&sockets, "shop.example", Path::new("/p/www.shop.example"));
    assert_eq!(own("shop.example"), ["--profile", "/p/www.shop.example"]);
    assert_eq!(own("news.example"), ["--profile", "/p/news.example"], "another site's browser is its own");
    closed(&sockets, "shop.example");
    assert_eq!(own("shop.example"), ["--profile", "/p/shop.example"]);
    let _ = std::fs::remove_dir_all(&sockets);
}

/// A site's socket always fits the 103 bytes a Unix socket's path may hold, however long its host or the node's
/// home: a name that fits stays as it was, a longer one is cut and ends in a hash of the whole, so two long hosts
/// that share their first labels still get two sessions.
#[test]
fn a_long_host_under_a_long_home_still_gets_a_socket() {
    let short = spelled("news.ycombinator.com");
    assert_eq!(fitted(short.clone(), "/Users/a/.unbrowse/browser".len()), short);
    let long_home = "/Users/someone.with.a.long.name/.unbrowse/browser".len();
    let hosts = ["accounts.a-very-long-subdomain.example-company.co.uk", "accounts.a-very-long-subdomain.example-company.co.nz"];
    let names: Vec<String> = hosts.iter().map(|h| fitted(spelled(h), long_home)).collect();
    for name in &names {
        assert!(long_home + 1 + name.len() + ".sock".len() <= SOCKET_PATH_MAX, "{name}");
        assert!(name.starts_with("browse_accounts_a"), "{name}");
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'), "{name}");
    }
    assert_ne!(names[0], names[1]);
    assert_eq!(names[0], fitted(spelled(hosts[0]), long_home), "the same site, the same session");
    // A folder with no room even for a cut name leaves the name whole, for the browser to say why.
    assert_eq!(fitted(spelled(hosts[0]), 100), spelled(hosts[0]));
}

/// Two sites never share a browser: whatever separates their names separates their sessions, and so their
/// profiles, logs and the guards kept for each.
#[test]
fn two_sites_never_share_a_session() {
    let sites = ["shop.co.uk", "shop-co.uk", "shop_co.uk", "shop--co.uk", "shop.co-uk", "foo.github.io", "foo-github.io", "[::1]", "xn--bcher-kva.example"];
    for (n, a) in sites.iter().enumerate() {
        let name = session_of(a);
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'), "{name}");
        for b in &sites[n + 1..] {
            assert_ne!(name, session_of(b), "{a} and {b}");
        }
    }
    // A site's name stays what it was where nothing but dots separates its labels.
    assert_eq!(spelled("shop.co.uk"), "browse_shop_co_uk");
    // A name that holds no site is no session at all.
    assert!(site_for(&args(&["snapshot"]), Some("/"), "").is_err());
}

/// The browser CLI runs on the node's settings alone: no agent-browser variable this process inherited, nor a
/// config file beside it or in the user's home, picks the browser a session attaches to or what it loads.
#[test]
fn the_browser_never_takes_settings_from_around_the_node() {
    let home = std::env::temp_dir().join(format!("unbrowse-own-settings-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("AGENT_BROWSER_CDP_PROBE_FOR_TEST", "9222");
    let mut cmd = Command::new("agent-browser");
    unbrowse_learn::mint::on_its_own(&mut cmd, &home).unwrap();
    let envs: Vec<_> = cmd.get_envs().map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_owned()))).collect();
    assert!(envs.contains(&("AGENT_BROWSER_CDP_PROBE_FOR_TEST".into(), None)), "an inherited agent-browser variable is dropped");
    assert!(envs.iter().any(|(k, v)| k == "AGENT_BROWSER_RUNTIME_DIR" && v.as_deref() == Some(home.join("browser-runtime").as_os_str())));
    assert_eq!(cmd.get_current_dir(), Some(home.as_path()));
    let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let config = home.join("browser-config.json");
    assert_eq!(args, ["--config".to_string(), config.to_string_lossy().into_owned()]);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{}");
    std::env::remove_var("AGENT_BROWSER_CDP_PROBE_FOR_TEST");
    let _ = std::fs::remove_dir_all(&home);
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// What the browser says back never shows a password the node filled from the vault: a field's value or a
/// script's answer says the login's name.
/// A page the node typed a one-time code into runs no script while the agent is on it: the code's field is an
/// ordinary one, so no field count can say the code has gone.
#[test]
fn no_script_runs_where_a_code_was_typed() {
    let page = "https://d.example/two-step";
    FILLED.locked().push(("d.example".into(), "492039".into(), "vault:code:d.example:me".into(), page.into()));
    assert!(holds_a_secret("d.example", page), "no password field, and still the code");
    assert!(!holds_a_secret("d.example", "https://d.example/home"), "another address: the code went with the page");
    assert!(no_script_near_a_login("d.example", "t", &args(&["click", "@e1"])).is_ok(), "only scripts");
    assert!(no_script_near_a_login("d.example", "t", &args(&["wait", "--text", "Welcome"])).is_ok(), "a wait on text runs none");
    assert_eq!(unsaid("d.example", "code: 492039".into()), "code: vault:code:d.example:me");
}

/// External security review round 2, 2026-11-04, item 1. A page's own "show password" button turns the password
/// field into a text field (a click, not a script): the page then has no password field, but the value is still
/// in it. The document the node filled stays held for its whole life, so the agent's script never runs there to
/// read it, and what comes back says the login's name however a script encodes the value.
#[test]
fn a_shown_password_still_holds_its_page() {
    FILLED.locked().push(("show.example".into(), "Sh0w-Me-Pass!".into(), "vault:show.example:me".into(), "document:S1".into()));
    assert!(holds_a_secret("show.example", "document:S1"), "the field became a text field; the password is still in it");
    assert!(!holds_a_secret("show.example", "document:S2"), "a new load took it");
    // A browser that can't name the document: held to the address, whatever the page has done to its fields.
    FILLED.locked().push(("show2.example".into(), "Sh0w-Me-Too".into(), "vault:show2.example:me".into(), "https://show2.example/login".into()));
    assert!(holds_a_secret("show2.example", "https://show2.example/login"));
    assert!(holds_a_secret("show2.example", "https://show2.example/login#shown"));
    assert!(!holds_a_secret("show2.example", "https://show2.example/feed"));
}

/// The second line behind the hold: a password said back as markup, a JSON string, or base64 (whole, or inside
/// a longer encoding at any offset) comes back as its login's name.
#[test]
fn a_password_in_markup_or_base64_still_comes_back_as_its_name() {
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use base64::Engine;
    let pw = "p<a>ss&\"w'd\u{a0}9";
    FILLED.locked().push(("enc.example".into(), pw.into(), "vault:enc.example:me".into(), "document:E1".into()));
    let name = "vault:enc.example:me";
    for said in [
        "p&lt;a&gt;ss&amp;\"w'd&nbsp;9".to_string(),
        "p<a>ss&amp;&quot;w'd&nbsp;9".to_string(),
        "p&lt;a&gt;ss&amp;&quot;w&#39;d&nbsp;9".to_string(),
        "p&lt;a&gt;ss&amp;&quot;w&#x27;d&nbsp;9".to_string(),
        "p&lt;a&gt;ss&amp;&#34;w&#39;d&nbsp;9".to_string(),
        serde_json::to_string(pw).unwrap().trim_matches('"').to_string(),
        STANDARD.encode(pw),
        URL_SAFE_NO_PAD.encode(pw),
    ] {
        let back = unsaid("enc.example", format!("value: {said}"));
        assert_eq!(back, format!("value: {name}"), "{said}");
    }
    // Inside a longer encoding, at each of the three offsets: no run of it that only the password makes is left.
    for prefix in ["", "u=", "pw="] {
        for suffix in ["", "&x", "&ok=1"] {
            let blob = STANDARD.encode(format!("{prefix}{pw}{suffix}"));
            let back = unsaid("enc.example", blob.clone());
            assert!(back.contains(name), "{prefix}|{suffix}: {back}");
            let rest = STANDARD.decode(back.replace(name, "").as_bytes()).unwrap_or_default();
            assert!(!String::from_utf8_lossy(&rest).contains("ss&\"w"), "{prefix}|{suffix}");
        }
    }
}

/// A card sits in an ordinary field, like a code: the checkout page runs no script while the agent is on it, and
/// what comes back says the reference where the page shows the number, whole or in groups of four.
#[test]
fn no_script_runs_where_a_card_was_typed() {
    let page = "https://f.example/checkout";
    for v in ["4242424242424242", "4242 4242 4242 4242"] {
        FILLED.locked().push(("f.example".into(), v.into(), "vault:card:visa:number".into(), page.into()));
    }
    assert!(holds_a_secret("f.example", page));
    assert!(!holds_a_secret("f.example", "https://f.example/thanks"), "the card went with the page");
    assert_eq!(unsaid("f.example", "Card 4242 4242 4242 4242 (4242424242424242)".into()), "Card vault:card:visa:number (vault:card:visa:number)");
}

/// One approval covers one card on one site, in the session whose checkout the owner saw, and runs out.
#[test]
fn a_checkout_approval_is_for_one_card_on_one_site() {
    assert!(!card_granted("g.example", "visa", "1:a"));
    grant_card("g.example", "visa", "1:a");
    assert!(card_granted("g.example", "visa", "1:a"));
    assert!(!card_granted("g.example", "amex", "1:a"), "another card asks again");
    assert!(!card_granted("h.example", "visa", "1:a"), "another site asks again");
    GRANTS.locked().iter_mut().filter(|(s, ..)| s == "g.example").for_each(|g| g.3 = store::now() - 1);
    assert!(!card_granted("g.example", "visa", "1:a"), "a later purchase asks again");
}

/// The owner approves the checkout they were shown: another session's checkout on the same site, with the same
/// card, is in a tab of its own and asks them again, whichever key it runs under.
#[test]
fn a_checkout_approval_never_covers_another_sessions_checkout() {
    grant_card("pay.example", "visa", "1:mcp:shown");
    assert!(card_granted("pay.example", "visa", "1:mcp:shown"));
    assert!(!card_granted("pay.example", "visa", "1:mcp:other"), "another session on the same key asks again");
    assert!(!card_granted("pay.example", "visa", "2:mcp:shown"), "the same session name on another key asks again");
    assert!(!card_granted("pay.example", "visa", "1:"), "a key's unnamed session asks again");
}

/// A card reference goes in only as `fill <target> <ref>`: anywhere else its name would go to the page as text.
/// A stated amount must be on the page, however the page writes it; a number inside another number doesn't count.
#[test]
fn a_stated_amount_has_to_be_on_the_page() {
    for page in ["Total: $12.50", "Total 12.5 SGD", "Summe 12,50 €", "Pay S$12.50.", "(12.50)"] {
        assert!(shows_amount(page, 12.5), "{page}");
    }
    assert!(shows_amount("Total $1,234.50", 1234.5));
    for page in ["Total: $112.50", "Total: $12.51", "Order 1250", "", "no numbers here"] {
        assert!(!shows_amount(page, 12.5), "{page}");
    }
}

#[test]
fn a_card_fill_may_state_what_it_costs() {
    let a = args(&["fill", "@e4", "vault:card:visa:number", "--amount", "12.50"]);
    assert!(card_fill(&a).is_some());
    assert_eq!(card_amount(&a), Some(12.5));
    assert_eq!(card_amount(&args(&["fill", "@e4", "vault:card:visa:number"])), None);
    assert_eq!(card_amount(&args(&["fill", "@e4", "vault:card:visa:number", "--amount", "lots"])), None);
    assert!(card_fill(&args(&["fill", "@e4", "vault:card:visa:number", "--other", "1"])).is_none());
}

#[test]
fn a_card_reference_goes_in_only_by_fill() {
    assert_eq!(card_fill(&args(&["fill", "@e4", "vault:card:visa:number"])).map(|r| r.name()), Some("vault:card:visa:number".into()));
    assert!(card_fill(&args(&["fill", "@e4", "vault:github.com:me"])).is_none());
    assert!(site_for(&args(&["type", "@e4", "vault:card:visa:number"]), Some("f.example"), "").is_err());
}

/// What the owner typed by hand into a secret field (`hands`) never comes back to an agent, and no agent script
/// runs on that page while the agent is on it: like a code, it may sit in a field no count can tell apart.
#[test]
fn what_the_owner_typed_by_hand_never_comes_back() {
    let page = "https://h.example/login";
    owner_typed("h.example", "Owner-Pass-77", page);
    assert_eq!(unsaid("h.example", "value: Owner-Pass-77".into()), format!("value: {}", crate::hands::BY_OWNER));
    assert!(holds_a_secret("h.example", page), "on its page, even once the field has gone");
    assert!(!holds_a_secret("h.example", "https://h.example/feed"), "signed in and moved on: scripts run again");
    // A password the node filled from the vault, still in its field when the owner clicks on, keeps its name.
    FILLED.locked().push(("h.example".into(), "Vault-Pass-12".into(), "vault:h.example:me".into(), page.into()));
    owner_typed("h.example", "Vault-Pass-12", page);
    assert_eq!(unsaid("h.example", "Vault-Pass-12".into()), "vault:h.example:me");
    owner_typed("h.example", "", page);
    assert_eq!(FILLED.locked().iter().filter(|(s, ..)| s == "h.example").count(), 2, "nothing typed, nothing kept");
}

/// While the owner holds a site's page, or an agent's ask waits on them, agents' commands on that site wait.
#[test]
fn an_agent_waits_while_the_owner_has_the_page() {
    let held = tokio::runtime::Runtime::new().unwrap();
    let waiting = held.spawn(crate::hands::ask("busy.example", None, "sign in", "agent", std::time::Duration::from_secs(30), None, |_| {}));
    while !crate::hands::asks().iter().any(|a| a.site == "busy.example") {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let refused = act(&args(&["snapshot", "-i"]), Some("busy.example"), "agent", "1:").unwrap_err();
    assert!(refused.contains("waiting on the owner"), "{refused}");
    crate::hands::answer("busy.example", crate::hands::Answer::Done);
    assert_eq!(held.block_on(waiting).unwrap(), crate::hands::Answer::Done);
}

/// An ask left on a site whose browser has gone doesn't lock the site: opening its page again ends the ask.
#[test]
fn opening_a_closed_site_ends_an_ask_with_no_page() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let waiting = rt.spawn(crate::hands::ask("closed.example", None, "sign in", "agent", std::time::Duration::from_secs(30), None, |_| {}));
    while !crate::hands::asks().iter().any(|a| a.site == "closed.example") {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = act(&args(&["open", "https://closed.example/"]), Some("closed.example"), "agent", "1:");
    assert_eq!(rt.block_on(waiting).unwrap(), crate::hands::Answer::NoAnswer);
    assert!(crate::hands::busy("closed.example").is_none());
}

/// External security review round 3, 2026-11-04 (an older browser types the secret, then the node errors before
/// it holds the page). The page is held before the browser is asked to type: a fill that fails after it typed,
/// or one whose answer never comes, leaves the page held, never open to scripts.
#[test]
fn a_fill_that_fails_after_typing_still_holds_its_page() {
    let failed: Result<(), String> = held_then_typed("late.example", "t-late", "Late-Pass-51", "vault:late.example:me", "document:L1", "https://late.example/login", || Err("the browser didn't say it checked the field".into()));
    assert!(failed.is_err());
    assert!(holds_a_secret("late.example", "document:L1"), "held though the fill failed");
    assert_eq!(unsaid("late.example", "value=Late-Pass-51".into()), "value=vault:late.example:me", "and said as its name");
}

/// A script marked on the tab between a fill's first check and its hold (the two sent at once) stops the fill
/// before anything is typed: the fill reads the marks again once the page is held.
#[test]
fn a_script_sent_with_a_fill_stops_it_before_anything_is_typed() {
    mark_scripted("race.example", "t-race");
    let mut typed = false;
    let r: Result<(), String> = held_then_typed("race.example", "t-race", "Race-Pass-71", "vault:race.example:me", "document:R1", "https://race.example/login", || {
        typed = true;
        Ok(())
    });
    assert!(r.is_err() && !typed, "nothing typed into a tab a script ran in");
    assert!(held_then_typed("race.example", "t-other", "Race-Pass-71", "vault:race.example:me", "document:R2", "https://race.example/login", || Ok(())).is_ok(), "another tab");
    scripts_closed("race.example", None);
}

/// External security review round 3, 2026-11-04 (the hold is tied to the document only). It fails closed: when
/// the browser can't name the page's document, a site with a secret held anywhere holds the page; and a page at
/// the address a held document was at holds too, though it is another document (going back in history can give
/// its fields back what was typed). Another site, or another address, is not held.
#[test]
fn a_hold_survives_a_lost_document_name_and_going_back() {
    hold_secret("back.example", "Back-Pass-61", "vault:back.example:me", "document:K1", "https://back.example/login#step2");
    assert!(holds_at("back.example", None, "https://back.example/feed"), "the browser couldn't name the document");
    assert!(holds_at("back.example", Some("document:K1"), "https://back.example/elsewhere"), "the same document, moved by pushState");
    assert!(holds_at("back.example", Some("document:K9"), "https://back.example/login"), "another document at the held address: back in history");
    assert!(!holds_at("back.example", Some("document:K9"), "https://back.example/feed"), "another page");
    assert!(!holds_at("elsewhere.example", None, "https://elsewhere.example/"), "a site with nothing held");
}

/// External security review round 3, 2026-11-04 (a restart forgets every hold while browsers keep running). The
/// holds and the scripted tabs are kept on disk, never the secrets, and a node that starts again with the site's
/// browser still running holds its pages as before.
#[test]
fn holds_and_scripted_tabs_outlive_a_restart_of_the_node() {
    let home = short_home("holds-restart");
    std::fs::create_dir_all(sockets()).unwrap();
    let _browser = browser_at("restart.example");
    hold_secret("restart.example", "Restart-Pass-71", "vault:restart.example:me", "document:R1", "https://restart.example/login");
    mark_scripted("restart.example", "t-71");
    let kept = std::fs::read_to_string(home.join("secret-holds.json")).unwrap();
    assert!(!kept.contains("Restart-Pass-71"), "no secret on disk");
    // The node restarts: what it held in memory is gone.
    FILLED.locked().retain(|(s, ..)| s != "restart.example");
    PLACES.locked().retain(|p| p.site != "restart.example");
    SCRIPTED.locked().retain(|(s, _)| s != "restart.example");
    assert!(!holds_a_secret("restart.example", "document:R1"));
    restore_holds();
    assert!(holds_a_secret("restart.example", "document:R1"), "held again");
    assert!(no_secret_after_a_script("restart.example", "t-71").is_err(), "the scripted tab is still marked");
    let _ = std::fs::remove_dir_all(home);
}

/// A hold outlives a restart and what it scrubbed with doesn't: a page whose secret the node no longer knows says
/// nothing a field could hold, wherever that secret came from, until it is left.
#[test]
fn a_page_holding_a_secret_the_node_forgot_says_nothing() {
    let place = |name: &str| Place { site: "s.example".into(), name: name.into(), page: "document:P1".into(), at: "https://s.example/pay".into() };
    let nothing = |_: &str| false;
    for read in [&["get", "value", "#card"][..], &["get", "html", "body"], &["get", "text", "#card"], &["get", "attr", "#card", "value"], &["get", "url"], &["snapshot"], &["find", "label", "Card"]] {
        assert!(says_the_page(&args(read)), "{read:?}");
    }
    for quiet in [&["get", "count", "#card"][..], &["get", "box", "#card"], &["click", "#pay"], &["open", "https://s.example/"], &["is", "visible", "#card"]] {
        assert!(!says_the_page(&args(quiet)), "{quiet:?}");
    }
    let card = [place("vault:card:visa:number")];
    assert!(unhidden_at(false, &card, &nothing, Some("document:P1"), "https://s.example/pay"), "the document it went into");
    assert!(unhidden_at(false, &card, &nothing, Some("document:P2"), "https://s.example/pay"), "going back may fill the field again");
    assert!(unhidden_at(false, &card, &nothing, None, "https://s.example/other"), "a page the browser can't name");
    assert!(!unhidden_at(false, &card, &nothing, Some("document:P2"), "https://s.example/done"), "left: another page holds nothing");
    // A vault login the node can read again is said as its name, as it always was.
    let login = [place("vault:s.example:me")];
    assert!(!unhidden_at(false, &login, &|n| n == "vault:s.example:me", Some("document:P1"), "https://s.example/pay"));
    assert!(unhidden_at(true, &[], &nothing, Some("document:P9"), "https://s.example/done"), "a browser in doubt holds every page");
    assert!(!unhidden_at(false, &[], &nothing, Some("document:P1"), "https://s.example/pay"));
}

/// The restart that empties the scrubbing: a page held before it is one no read gets past, and one the owner was
/// still typing into is held though nothing ever read the field.
#[test]
fn a_restart_leaves_a_page_held_with_nothing_to_hide_it() {
    let home = short_home("holds-unheard");
    std::fs::create_dir_all(sockets()).unwrap();
    let _browser = browser_at("unheard.example");
    hold_secret("unheard.example", "Unheard-Pass-61", "vault:card:visa:number", "document:U1", "https://unheard.example/pay");
    owner_typing("unheard.example", "https://unheard.example/code");
    FILLED.locked().retain(|(s, ..)| s != "unheard.example");
    PLACES.locked().retain(|p| p.site != "unheard.example");
    TYPING.locked().retain(|(s, _)| s != "unheard.example");
    restore_holds();
    let places: Vec<Place> = UNHEARD.locked().iter().filter(|p| p.site == "unheard.example").cloned().collect();
    assert!(unhidden_at(false, &places, &|_| false, Some("document:U1"), "https://unheard.example/pay"));
    assert!(unhidden_at(false, &places, &|_| false, Some("document:U2"), "https://unheard.example/code"), "typing a restart cut short");
    assert!(holds_at("unheard.example", Some("document:U2"), "https://unheard.example/code"), "and scripts stay away from it too");
    scripts_closed_with("unheard.example", None, || Some(0));
    assert!(!UNHEARD.locked().iter().any(|p| p.site == "unheard.example"), "a browser closed takes its pages with it");
    let _ = std::fs::remove_dir_all(home);
}

/// A bad file used to be overwritten by the next mark with only that mark, and the next start read a good file: the
/// doubt it raised was gone with the browsers still running. It now stays in the file for as long as they do.
#[test]
fn a_holds_file_that_didnt_read_stays_in_doubt_while_its_browsers_run() {
    let doors = || vec!["a.sock".to_string(), "b.sock".to_string()];
    assert_eq!(still_doubted(None, doors()), doors(), "every browser running");
    let rewritten: Holds = serde_json::from_str(&serde_json::to_string(&Holds { doubted: doors(), ..Holds::default() }).unwrap()).unwrap();
    assert_eq!(still_doubted(Some(&rewritten), doors()), doors(), "the start after it reads a good file that remembers");
    assert_eq!(still_doubted(Some(&rewritten), vec!["b.sock".to_string(), "new.sock".to_string()]), ["b.sock"], "one that has gone, and one started since");
    assert!(still_doubted(Some(&Holds::default()), doors()).is_empty());
    let older: Holds = serde_json::from_str(r#"{"places":[],"scripted":[]}"#).unwrap();
    assert!(older.doubted.is_empty() && older.typing.is_empty(), "a file from before reads");
}

/// External security review round 3, 2026-11-04 (closing a scripted tab clears its mark while popups it opened stay
/// open). A scripted tab that closes while its browser still has a page no session's tab names (a popup it opened)
/// leaves its site marked, so the passkey never comes back to that browser while the popup is open.
#[test]
fn a_scripted_tabs_popups_keep_its_mark_after_it_closes() {
    mark_scripted("popup.example", "t-81");
    scripts_closed_with("popup.example", Some("t-81"), || Some(1));
    assert!(SCRIPTED.locked().iter().any(|(s, t)| s == "popup.example" && t == OPENED_BY_A_SCRIPT), "a popup is still open");
    mark_scripted("nopopup.example", "t-82");
    scripts_closed_with("nopopup.example", Some("t-82"), || Some(0));
    assert!(!SCRIPTED.locked().iter().any(|(s, _)| s == "nopopup.example"), "nothing it opened is left");
    mark_scripted("unsure.example", "t-83");
    scripts_closed_with("unsure.example", Some("t-83"), || None);
    assert!(SCRIPTED.locked().iter().any(|(s, _)| s == "unsure.example"), "a browser that can't say keeps the mark");
    scripts_closed_with("popup.example", None, || Some(1));
    assert!(!SCRIPTED.locked().iter().any(|(s, _)| s == "popup.example"), "the whole browser closed");
}

/// A secret is held by the document it went into, not by the address the page shows: a fragment a link or the
/// page adds is the same document, with the same field still holding it.
#[test]
fn a_fragment_never_lets_scripts_back_onto_a_filled_page() {
    FILLED.locked().push(("frag.example".into(), "Frag-Pass-31".into(), "vault:frag.example:me".into(), "https://frag.example/login".into()));
    assert!(holds_a_secret("frag.example", "https://frag.example/login#done"), "the same page, its field still there");
    assert!(holds_a_secret("frag.example", "https://frag.example/login#"));
    assert!(!holds_a_secret("frag.example", "https://frag.example/home"), "another page");
    // The node's own fills are held to the browser's name for the document, which no fragment or pushState moves.
    FILLED.locked().push(("doc.example".into(), "Doc-Pass-32".into(), "vault:doc.example:me".into(), "document:A1".into()));
    assert!(holds_a_secret("doc.example", "document:A1"));
    assert!(!holds_a_secret("doc.example", "document:B2"), "a new load");
}

/// The redaction of a secret never runs out while other things are filled: filling other logins, here or on
/// other sites, and the owner typing by hand, never push a password out of what the agent is told.
#[test]
fn other_fills_never_push_a_password_out_of_what_comes_back() {
    FILLED.locked().push(("keep.example".into(), "Keep-Pass-41".into(), "vault:keep.example:me".into(), "https://keep.example/login".into()));
    for n in 0..40 {
        owner_typed("keep.example", &format!("owner-typed-{n:02}"), "https://keep.example/login");
        owner_typed(&format!("other{n}.example"), &format!("elsewhere-{n:02}"), "https://other.example/");
    }
    assert_eq!(unsaid("keep.example", "value: Keep-Pass-41".into()), "value: vault:keep.example:me");
    assert_eq!(unsaid("keep.example", "owner-typed-39".into()), crate::hands::BY_OWNER, "the newest of a name stay");
}

/// A password the page says back inside an address (a form sent by GET, a fragment) is said as its login's name
/// too, however the address encodes it.
#[test]
fn a_password_in_an_address_still_comes_back_as_its_name() {
    FILLED.locked().push(("addr.example".into(), "p@ss w0rd!&x".into(), "vault:addr.example:me".into(), "https://addr.example/login".into()));
    assert_eq!(unsaid("addr.example", "https://addr.example/in?pw=p%40ss+w0rd%21%26x".into()), "https://addr.example/in?pw=vault:addr.example:me");
    assert_eq!(unsaid("addr.example", "https://addr.example/in#p%40ss%20w0rd%21%26x".into()), "https://addr.example/in#vault:addr.example:me");
    assert_eq!(unsaid("addr.example", "p@ss w0rd!&x".into()), "vault:addr.example:me");
}

/// A screenshot waits like a script while a page may hold a secret: a picture shows a card or a code as it is,
/// and can't be said back with references.
#[test]
fn no_picture_is_taken_where_a_secret_may_sit() {
    assert!(held_near_a_secret(&args(&["screenshot"])));
    assert!(held_near_a_secret(&args(&["screenshot", "--full"])));
    assert!(held_near_a_secret(&args(&["eval", "1"])));
    assert!(!held_near_a_secret(&args(&["snapshot", "-i"])), "a snapshot is said back with references");
    assert!(!held_near_a_secret(&args(&["click", "@e1"])));
}

/// No vault secret goes into a tab an agent's script ran in since it opened: the script could have left a listener
/// that hears the value the node types. Closing the tab ends it; another tab on the site is unaffected.
#[test]
fn no_secret_goes_into_a_tab_a_script_ran_in() {
    let keys = unbrowse_core::MemoryStore::default();
    store::scratch_home("scripted-tab");
    unbrowse_core::load_or_create(&keys).unwrap();
    let session = "1:scripted";
    let tab = tab_of(session);
    mark_scripted("scripted.example", &tab);
    let refused = fill_from_vault(&args(&["fill", "@e1", "vault:scripted.example:me"]), Some("scripted.example"), "agent", session, &keys).unwrap_err();
    assert!(refused.contains("script ran in this tab"), "{refused}");
    let refused = fill_card(&args(&["fill", "@e1", "vault:card:visa:number"]), Some("scripted.example"), "agent", session, &keys).unwrap_err();
    assert!(refused.contains("script ran in this tab"), "{refused}");
    assert!(no_secret_after_a_script("scripted.example", &tab_of("1:other")).is_ok(), "another session's tab");
    scripts_closed("scripted.example", Some(&tab));
    assert!(no_secret_after_a_script("scripted.example", &tab).is_ok(), "closed, and what it left went with it");
    mark_scripted("scripted.example", &tab);
    scripts_closed("scripted.example", None);
    assert!(no_secret_after_a_script("scripted.example", &tab).is_ok(), "the site's browser closed");
}

/// Nor is a page an agent's script ran in handed to the owner: the window types into the page it attached to, so
/// that page counts as scripted when a scripted tab is it, when the node can't name a scripted tab's page (no
/// browser answers here, as when it has closed or can't say), or when a scripted tab left pages it opened.
#[test]
fn the_owner_is_never_shown_a_page_a_script_ran_in() {
    let site = "owner-scripted.example";
    assert!(!script_may_have_run(site, Scope::Page("T-front")), "no script ran on the site");
    mark_scripted(site, &tab_of("2:a"));
    assert!(script_may_have_run(site, Scope::Page("T-front")), "the scripted tab's page can't be named, so any page of the site counts");
    assert!(!script_may_have_run("other-site.example", Scope::Page("T-front")));
    scripts_closed(site, None);
    SCRIPTED.locked().push((site.to_string(), OPENED_BY_A_SCRIPT.to_string()));
    assert!(script_may_have_run(site, Scope::Page("T-front")), "a page a scripted tab opened");
    SCRIPTED.locked().retain(|(a, _)| a != site);
    assert!(!script_may_have_run(site, Scope::Page("T-front")));
}

/// A fill the browser was asked to check counts only when the browser says it checked the field.
#[test]
fn a_secret_fill_counts_only_when_the_browser_checked_its_field() {
    assert!(checked_field(&serde_json::json!({ "filled": "@e1", "field_checked": true })).is_ok());
    assert!(checked_field(&serde_json::json!({ "filled": "@e1" })).is_err(), "a browser too old to check");
    assert!(checked_field(&serde_json::json!({ "filled": "@e1", "field_checked": false })).is_err());
}

#[test]
fn a_filled_password_never_comes_back() {
    FILLED.locked().push(("b.example".into(), "Zq9-long-pass".into(), "vault:b.example:me".into(), "https://b.example/login".into()));
    assert_eq!(unsaid("b.example", "value: Zq9-long-pass".into()), "value: vault:b.example:me");
    assert_eq!(unsaid("c.example", "Zq9-long-pass".into()), "Zq9-long-pass", "only the site it was filled on");
}

/// Every command that runs the agent's script in the page is a script, whatever its verb: a wait on a script's
/// answer runs it and says it back as eval does.
#[test]
fn every_command_that_runs_page_script_is_held_near_a_login() {
    assert!(runs_script(&args(&["eval", "1"])));
    assert!(runs_script(&args(&["wait", "--fn", "document.title"])));
    assert!(runs_script(&args(&["wait", "--timeout", "500", "--fn", "1"])));
    assert!(!runs_script(&args(&["wait", "--text", "Welcome"])));
    assert!(!runs_script(&args(&["get", "url"])));
}

/// A vault login goes into one field by fill, never as text anywhere else, where the page would get its name.
#[test]
fn a_vault_login_goes_in_only_by_fill() {
    let refused = |a: &[&str]| site_for(&args(a), Some("a.example"), "").is_err();
    assert!(!refused(&["fill", "@e3", "vault:a.example:me"]));
    assert!(vault_fill(&args(&["fill", "@e3", "vault:a.example:me"])).is_some());
    assert!(refused(&["type", "@e3", "vault:a.example:me"]));
    assert!(refused(&["find", "label", "Password", "fill", "vault:a.example:me"]));
    assert!(refused(&["fill", "@e3", "vault:a.example:me", "extra"]));
    assert!(vault_fill(&args(&["fill", "@e3", "hunter22"])).is_none());
}

/// An agent drives pages; the browser, its profile and its session are the node's.
#[test]
fn an_agent_drives_the_page_never_the_browser() {
    let (site, opened) = site_for(&args(&["open", "https://www.shop.co.uk/item/1"]), None, "").unwrap();
    assert_eq!(site, "shop.co.uk");
    assert!(opened.is_some());
    assert_eq!(site_for(&args(&["snapshot", "-i"]), Some("www.shop.co.uk"), "").unwrap().0, "shop.co.uk");
    assert!(site_for(&args(&["open", "https://a.example", "--profile", "/tmp/x"]), None, "").is_err());
    assert!(site_for(&args(&["click", "@e1", "--cdp", "9222"]), Some("a.example"), "").is_err());
    assert!(site_for(&args(&["auth", "login", "x"]), Some("a.example"), "").is_err());
    assert!(site_for(&args(&["open", "file:///etc/passwd"]), None, "").is_err());
    assert!(site_for(&args(&["scroll", "down", "-500"]), Some("a.example"), "").is_ok(), "a negative number is no flag");
    // Every argument is read as the browser reads it: a number hides no flag after it, and a value's place holds none.
    for after in ["--session", "--executable-path", "--profile", "--cdp", "--config"] {
        assert!(site_for(&args(&["scroll", "down", "-1", after, "x"]), Some("a.example"), "").is_err(), "{after}");
        assert!(site_for(&args(&["snapshot", "-s", after, "x"]), Some("a.example"), "").is_err(), "{after}");
    }
    assert!(site_for(&args(&["scroll", "-.", "--session", "x"]), Some("a.example"), "").is_err());
    // A flag is what its own command makes of it: a snapshot's depth is a wait's download path.
    assert!(site_for(&args(&["snapshot", "-d", "3"]), Some("a.example"), "").is_ok());
    assert!(site_for(&args(&["wait", "-d", "/tmp/x"]), Some("a.example"), "").is_err());
    assert!(site_for(&args(&["click", "@e1", "--timeout", "5"]), Some("a.example"), "").is_err());
    assert!(site_for(&args(&["wait", "--text", "Sent", "--timeout", "5000"]), Some("a.example"), "").is_ok());
    assert!(site_for(&args(&["screenshot", "--full", "--annotate"]), Some("a.example"), "").is_ok());
    // Flags that narrow what a command finds act on the page, not the browser.
    assert!(site_for(&args(&["find", "role", "button", "click", "--name", "Submit", "--exact"]), Some("a.example"), "").is_ok());
    // `--state` reads like wait's, but the browser takes it as a saved session to load: it picks the session.
    assert!(site_for(&args(&["wait", "#spinner", "--state", "/tmp/other-session.json"]), Some("a.example"), "").is_err());
}

/// An agent asks the page about itself, never the browser about its own address: that address is the whole
/// browser, every command the node holds back included.
#[test]
fn an_agent_never_learns_where_the_browser_listens() {
    let on = |a: &[&str]| site_for(&args(a), Some("a.example"), "");
    assert!(on(&["get", "cdp-url"]).is_err());
    assert!(on(&["get", "url"]).is_ok() && on(&["get", "text", "@e1"]).is_ok() && on(&["get", "count", "input"]).is_ok());
    assert!(on(&["is", "visible", "@e1"]).is_ok());
    assert!(on(&["find", "role", "button", "click"]).is_ok());
    assert!(on(&["is", "anything", "@e1"]).is_err() && on(&["find", "anything", "x"]).is_err());
}

/// The node's browser browses the web, never this machine: what listens on its own addresses is the node's
/// (its browsers' control servers, its API).
#[test]
fn an_agent_never_opens_this_machines_own_services() {
    for page in ["http://127.0.0.1:9333/", "http://127.8.0.1/", "http://[::1]:80/", "http://0.0.0.0:8080/", "http://localhost:3000/", "http://app.localhost./", "http://[::ffff:127.0.0.1]/"] {
        assert!(site_for(&args(&["open", page]), None, "").is_err(), "{page}");
    }
    assert!(site_for(&args(&["open", "https://shop.example/"]), None, "").is_ok());
    assert!(site_for(&args(&["goto", "http://localhost.shop.example/"]), None, "").is_ok(), "a name that only starts with it is the web's");
}

/// A host the owner excluded excludes its whole site's browser, which goes anywhere on the site.
#[test]
fn an_excluded_host_excludes_its_sites_browser() {
    let settings = store::Settings { excluded: vec!["www.bank.example".into()], ..Default::default() };
    assert!(excluded(&settings, "bank.example").is_err());
    assert!(excluded(&settings, "shop.example").is_ok());
    let settings = store::Settings { excluded: vec!["bank.example".into()], ..Default::default() };
    assert!(excluded(&settings, "bank.example").is_err());
    assert!(excluded(&settings, "notbank.example").is_ok());
}

/// What was typed never reaches the activity log.
#[test]
fn the_log_never_holds_what_was_typed() {
    assert_eq!(described(&args(&["fill", "@e4", "hunter2"])), "Typed into @e4");
    assert_eq!(described(&args(&["eval", "document.cookie"])), "Ran a script on the page");
    assert_eq!(described(&args(&["open", "https://a.example/s?q=secret"])), "Opened https://a.example/s");
}

#[test]
fn a_port_scoped_login_holds_the_field_to_its_whole_origin() {
    let p = crate::vault::Ref::parse("vault:example.org:2083:admin").unwrap();
    assert_eq!(frame_site(&p), "https://example.org:2083");
    let g = crate::vault::Ref::parse("vault:github.com:me").unwrap();
    assert_eq!(frame_site(&g), "github.com");
}
