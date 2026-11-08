use super::*;

/// A window that went away without giving the page back ends its hold: one click no longer refuses every agent on
/// the site until the node restarts. A window that still shows the page keeps it.
#[test]
fn a_page_goes_back_once_the_owners_window_goes_quiet() {
    let _home = store::scratch_home("held-quiet");
    let long_ago = Instant::now().checked_sub(HELD_QUIET + Duration::from_secs(1)).expect("the clock has run this long");
    HELD.locked().push(("quiet.example".to_string(), long_ago));
    HELD.locked().push(("still.example".to_string(), long_ago));
    touch_held("still.example");
    assert!(busy("still.example").is_some(), "the owner's window is there");
    assert!(busy("quiet.example").is_none());
    assert!(!held("quiet.example"));
    HELD.locked().retain(|(s, _)| s != "still.example");
}

/// The picture stopping before the give-back (the window's screen closed) used to skip the secrets' clean-up, and a
/// later submit put what was typed into the walk record. With no line to read the field, what was typed is taken for
/// a secret at the give-back.
#[test]
fn typing_left_unread_when_the_picture_stopped_is_put_away_at_the_give_back() {
    let home = store::scratch_home("typed-unread");
    let h = home.clone();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
    RUN.locked().push("unread.example", "https://unread.example/code", "typed-Secret-77");
    rt.block_on(give_back("unread.example", Answer::Done, &Events::default())).unwrap();
    assert!(crate::browse::secrets_of("unread.example").iter().any(|(secret, name)| secret == "typed-Secret-77" && name == BY_OWNER));
    assert!(RUN.locked().text.is_empty());
}

fn asked(site: &str, card: Option<&str>) -> Ask {
    let pay = card.map(|c| Pay { card: c.into(), merchant: site.into(), route: None, inputs: Vec::new(), over: None });
    Ask { id: "a".into(), site: site.into(), why: "".into(), agent: "a".into(), asked_at: 0, expires_at: 0, pay, tab: None }
}

/// The owner's plain give-back of a page with a payment still waiting on it approved nothing, and the log says what
/// happened: a done that leaves a payment waiting isn't "Approved the payment". A decline ends it, and one approved does.
#[test]
fn a_plain_give_back_never_reads_as_approving_a_payment() {
    let asks = [asked("pay.example", None), asked("pay.example", Some("visa"))];
    let ends = |how, approved: Option<&Pay>| ends_a_payment(asks.iter(), "pay.example", how, approved);
    assert!(!ends(Answer::Done, None));
    assert!(ends(Answer::Declined, None));
    assert!(ends(Answer::Done, asks[1].pay.as_ref()));
    assert!(!ends_a_payment(asks.iter(), "other.example", Answer::Declined, None));
}

/// Two agents' asks for one page, both past the check before either waits: the second hears the page is taken.
#[tokio::test]
async fn only_one_ask_for_a_page_waits_on_the_owner() {
    let _home = store::scratch_home("one-ask");
    let first = tokio::spawn(async { ask_alone("one.example", None, "first", "a", Duration::from_secs(30), |_| {}).await });
    while !asks().iter().any(|a| a.site == "one.example") {
        tokio::task::yield_now().await;
    }
    assert_eq!(ask_alone("one.example", None, "second", "b", Duration::from_secs(30), |_| {}).await, None);
    assert_eq!(answer("one.example", Answer::Declined), 1, "the one ask");
    assert_eq!(first.await.unwrap(), Some(Answer::Declined));
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_point_on_the_picture_is_the_same_point_on_the_page() {
    // A 1280 × 720 viewport shown at any size: the fractions say where.
    assert_eq!(to_page(0.5, 0.5, 1280.0, 720.0).unwrap(), (640.0, 360.0));
    assert_eq!(to_page(0.0, 0.0, 1280.0, 720.0).unwrap(), (0.0, 0.0));
    assert_eq!(to_page(0.25, 0.75, 1280.0, 720.0).unwrap(), (320.0, 540.0));
    // The far edge is the last pixel, never one past it.
    assert_eq!(to_page(1.0, 1.0, 1280.0, 720.0).unwrap(), (1279.0, 719.0));
    // Off the picture, or before the page's size is known, nothing is clicked.
    assert!(to_page(1.01, 0.5, 1280.0, 720.0).is_err());
    assert!(to_page(-0.1, 0.5, 1280.0, 720.0).is_err());
    assert!(to_page(f64::NAN, 0.5, 1280.0, 720.0).is_err());
    assert!(to_page(0.5, 0.5, 0.0, 0.0).is_err());
}

#[test]
fn keys_that_move_about_a_form_go_by_name() {
    let enter = key_of("Enter").unwrap();
    assert_eq!((enter.vk, enter.text), (13, Some("\r")));
    assert_eq!(key_of("Tab").unwrap().vk, 9);
    assert_eq!(key_of("Backspace").unwrap().vk, 8);
    assert!(key_of("a").is_none(), "letters go as text");
    assert!(key_of("Meta").is_none());
    assert!(ends_typing("Enter") && ends_typing("Tab") && !ends_typing("Backspace"));
}

#[test]
fn an_ask_says_what_it_needs_and_waits_within_bounds() {
    let (why, wait) = parse_ask(&args(&["ask_owner", "sign", "in", "to", "the", "site"])).unwrap();
    assert_eq!((why.as_str(), wait.as_secs()), ("sign in to the site", ASK_WAIT));
    let (_, wait) = parse_ask(&args(&["ask_owner", "pass the check", "--timeout", "600"])).unwrap();
    assert_eq!(wait.as_secs(), 600);
    assert_eq!(parse_ask(&args(&["ask_owner", "x", "--timeout", "1"])).unwrap().1.as_secs(), ASK_LEAST);
    assert_eq!(parse_ask(&args(&["ask_owner", "x", "--timeout", "99999"])).unwrap().1.as_secs(), ASK_MOST);
    assert!(parse_ask(&args(&["ask_owner"])).is_err());
    assert!(parse_ask(&args(&["ask_owner", "x", "--timeout"])).is_err());
    assert!(parse_ask(&args(&["ask_owner", "x", "--timeout", "soon"])).is_err());
}

#[tokio::test]
async fn an_ask_waits_for_the_owner_and_holds_the_page_meanwhile() {
    let told = Arc::new(Mutex::new(None));
    let t = told.clone();
    let waiting = tokio::spawn(async move { ask("wait.example", None, "sign in", "agent", Duration::from_secs(30), None, move |a| *t.locked() = Some(a.clone())).await });
    while told.locked().is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let a = told.locked().clone().unwrap();
    assert_eq!((a.site.as_str(), a.why.as_str()), ("wait.example", "sign in"));
    assert_eq!(a.expires_at - a.asked_at, 30);
    assert!(asks().iter().any(|x| x.id == a.id), "the window lists it");
    assert!(busy("wait.example").is_some(), "another agent's command waits");
    assert!(busy("other.example").is_none());
    assert_eq!(answer("wait.example", Answer::Done), 1);
    assert_eq!(waiting.await.unwrap(), Answer::Done);
    assert!(!asks().iter().any(|x| x.id == a.id), "answered, it's gone");
    assert!(busy("wait.example").is_none());
    assert_eq!(answer("wait.example", Answer::Done), 0, "nothing left to answer");
}

#[tokio::test]
async fn an_ask_nobody_answers_ends_with_no_answer() {
    let started = Instant::now();
    let answer = ask("late.example", None, "pass the check", "agent", Duration::from_millis(150), None, |_| {}).await;
    assert_eq!(answer, Answer::NoAnswer);
    assert!(started.elapsed() >= Duration::from_millis(150), "it waited the whole time");
    assert!(!asks().iter().any(|a| a.site == "late.example"), "a lapsed ask leaves the list");
    assert!(busy("late.example").is_none(), "and the page is the agents' again");
}

/// An ask reaches the owner or says at once that it can't: a window already watching takes it; with none, the
/// window is opened and the ask goes on once it connects; one that can't be opened, or never connects, refuses the
/// ask saying why, instead of a wait nobody can answer.
#[tokio::test]
async fn an_ask_reaches_the_owner_or_says_it_cant() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let opened = AtomicUsize::new(0);
    let open = || {
        opened.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    assert_eq!(reach_owner(|| 1, open, Duration::from_secs(5)).await, Ok(()));
    assert_eq!(opened.load(Ordering::SeqCst), 0, "a window watching: nothing is opened");

    let started = Instant::now();
    let refused = reach_owner(|| 0, || Err("no unbrowse-window here".into()), Duration::from_secs(5)).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(1), "a window that can't open refuses at once, not after the wait");
    assert!(refused.contains("no Unbrowse window is open") && refused.contains("no unbrowse-window here"), "{refused}");
    assert!(refused.contains("Nothing was asked"), "{refused}");

    let watching = Arc::new(AtomicUsize::new(0));
    let w = watching.clone();
    let comes_up = || {
        let w = w.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            w.store(1, Ordering::SeqCst);
        });
        Ok(())
    };
    let seen = watching.clone();
    assert_eq!(reach_owner(move || seen.load(Ordering::SeqCst), comes_up, Duration::from_secs(5)).await, Ok(()), "the window opened and connected");

    let refused = reach_owner(|| 0, || Ok(()), Duration::from_millis(300)).await.unwrap_err();
    assert!(refused.contains("didn't connect"), "{refused}");
    assert!(open_window().is_err(), "a test opens no window");
}

#[tokio::test]
async fn the_owner_can_decline() {
    let waiting = tokio::spawn(ask("no.example", None, "sign in", "agent", Duration::from_secs(30), None, |_| {}));
    while !asks().iter().any(|a| a.site == "no.example") {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    answer("no.example", Answer::Declined);
    assert_eq!(waiting.await.unwrap(), Answer::Declined);
}

/// An agent that stops waiting (its request went away) takes its ask with it: the page is the agents' again. Its
/// site is its own: the list of asks is the process's, and `browse.rs` tests another ask that goes away at once.
#[tokio::test]
async fn an_ask_nobody_waits_for_leaves_the_list() {
    let waiting = tokio::spawn(ask("left-behind.example", None, "sign in", "agent", Duration::from_secs(30), None, |_| {}));
    while !asks().iter().any(|a| a.site == "left-behind.example") {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    waiting.abort();
    let _ = waiting.await;
    assert!(!asks().iter().any(|a| a.site == "left-behind.example"));
    assert!(busy("left-behind.example").is_none());
}

/// A payment ask carries what the owner approves (the card, the site, and for a route what it does and sends),
/// and an ordinary ask carries none of it.
#[tokio::test]
async fn a_payment_ask_shows_the_owner_what_they_approve() {
    let pay = Pay { over: None, card: "visa (card ending 4242)".into(), merchant: "pay.example".into(), route: Some("buy tickets".into()), inputs: vec!["qty: 2".into()] };
    let waiting = tokio::spawn(ask("pay.example", None, "approve paying", "agent", Duration::from_secs(30), Some(pay.clone()), |_| {}));
    while !asks().iter().any(|a| a.site == "pay.example") {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let shown = serde_json::to_value(asks().into_iter().find(|a| a.site == "pay.example").unwrap()).unwrap();
    assert_eq!(shown["pay"], json!({ "card": "visa (card ending 4242)", "merchant": "pay.example", "route": "buy tickets", "inputs": ["qty: 2"] }));
    // A give-back that says done approves only the payment the owner said yes to: with none, or another, the payment
    // waits on (external security review round 4, H5).
    let q = payment_question(&payment_waiting("pay.example").unwrap());
    assert!(q.contains("pay.example") && q.contains("4242") && q.contains("qty: 2"), "{q}");
    let events = Events::default();
    give_back("pay.example", Answer::Done, &events).await.unwrap();
    let other = Pay { card: "visa (card ending 1111)".into(), ..pay.clone() };
    give_back_approving("pay.example", Answer::Done, Some(&other), &events).await.unwrap();
    assert!(payment_waiting("pay.example").is_some(), "not approved by the token alone, nor by a yes to another payment");
    give_back_approving("pay.example", Answer::Done, Some(&pay), &events).await.unwrap();
    assert_eq!(waiting.await.unwrap(), Answer::Done);
    let plain = Ask { id: "a".into(), site: "s.example".into(), why: "sign in".into(), agent: "x".into(), asked_at: 0, expires_at: 1, pay: None, tab: None };
    assert!(serde_json::to_value(plain).unwrap().get("pay").is_none());
}

#[test]
fn the_owners_typing_is_kept_until_it_ends_and_backspace_takes_from_it() {
    let mut r = Run::default();
    r.push("a.example", "https://a.example/login", "hunter");
    r.push("a.example", "https://a.example/login", "23");
    r.backspace();
    assert_eq!(r.text, "hunter2");
    // Typing on another site starts afresh.
    r.push("b.example", "https://b.example/", "x");
    assert_eq!((r.site.as_str(), r.text.as_str()), ("b.example", "x"));
}

#[test]
fn only_a_secret_fields_value_leaves_the_record() {
    // A password field: its whole value, however it got there.
    assert_eq!(secrets_of(&Field::Secret("Zq9-long-pass".into()), "Zq9-long-pass"), vec!["Zq9-long-pass".to_string()]);
    assert_eq!(secrets_of(&Field::Secret("filled-by-manager".into()), ""), vec!["filled-by-manager".to_string()]);
    // A field nobody can read (another site's frame): what was typed is taken as the secret.
    assert_eq!(secrets_of(&Field::Unknown, "pass1234"), vec!["pass1234".to_string()]);
    // An email or a search box keeps what was typed: it is no secret.
    assert!(secrets_of(&Field::Plain, "me@example.com").is_empty());
    assert!(secrets_of(&Field::None, "stray").is_empty());
    assert!(secrets_of(&Field::Secret(String::new()), "").is_empty());
}

#[test]
fn the_focus_is_read_as_the_field_it_is() {
    let v = |r: Value| json!({ "result": { "type": "object", "value": r } });
    assert_eq!(field_of(&v(json!({ "kind": "secret", "value": "pw" }))), Field::Secret("pw".into()));
    assert_eq!(field_of(&v(json!({ "kind": "plain" }))), Field::Plain);
    assert_eq!(field_of(&v(json!({ "kind": "none" }))), Field::None);
    assert_eq!(field_of(&json!({ "exceptionDetails": {} })), Field::Unknown, "a page that won't say is taken as holding a secret");
}

#[test]
fn the_page_shown_is_the_one_being_browsed() {
    let targets = json!({ "targetInfos": [
        { "targetId": "sw", "type": "service_worker", "url": "https://a.example/sw.js", "attached": true },
        { "targetId": "t1", "type": "page", "url": "https://a.example/other", "attached": false },
        { "targetId": "t2", "type": "page", "url": "https://a.example/login", "attached": true },
    ]});
    assert_eq!(pick_page(&targets, None).as_deref(), Some("t2"));
    // The tab of the session that asked for the owner is the one shown, whichever the node attached to.
    assert_eq!(pick_page(&targets, Some("t1")).as_deref(), Some("t1"));
    assert_eq!(pick_page(&targets, Some("sw")).as_deref(), Some("t2"), "only a page is shown");
    assert_eq!(pick_page(&targets, Some("gone")).as_deref(), Some("t2"));
    let none_attached = json!({ "targetInfos": [{ "targetId": "t1", "type": "page", "url": "https://a.example/", "attached": false }] });
    assert_eq!(pick_page(&none_attached, None).as_deref(), Some("t1"));
    assert_eq!(pick_page(&json!({ "targetInfos": [] }), None), None);
}

#[test]
fn only_the_hands_pictures_are_served_as_hands() {
    assert_eq!(walk_of("a.example"), "hands:a.example");
    assert!(frame("w-123").is_none(), "a walk's id isn't one of these");
}

/// A panic while the owner's held pages were locked used to poison the lock, so every later question about any
/// site's page panicked too, until the node restarted.
#[test]
fn a_panic_holding_the_pages_never_takes_the_node_down() {
    let _ = std::thread::spawn(|| {
        let _held = HELD.lock();
        panic!("a request panics while it holds the pages");
    })
    .join();
    assert!(!held("never-held.example"));
    assert!(busy("never-held.example").is_none());
}
