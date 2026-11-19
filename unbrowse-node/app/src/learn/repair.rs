//! A route repaired behind the answer (`docs/REBUILD.md` §7 and "Next, in order" item 8).
//!
//! A route whose call finds its site drifted is never edited. Where the ask that called it walks the page next anyway
//! (an ask with a page to walk, the browser not shut), the route is not learned again inside the call either: the call
//! fails as the site answered, the repair is marked on the route ([`begin`]), and the walk that answers the caller is
//! the sighting the route is learned again from. When that walk has learned a route, the one that drifted is retired
//! for it ([`end`]); when it learned none, the repair ends and the route stands as it was. The repair asks the site
//! nothing the caller's own ask did not: the own-ask families (`own_asks`) stay as they are set.
//!
//! A repair is idempotent. It is written on the route record (a whole file written beside and renamed into place, as
//! every route is) before the walk, so a node stopped in the middle finds it at the route's next call and ends it
//! there ([`settle`]): finished where a route learned since for the same goal on the same site stands, else let go
//! once it has been open [`OPEN_FOR`], the route standing as it was.

use std::sync::{Arc, Mutex};

use crate::store::{self, Life, Route, Turn};
use crate::sync::Locked;

/// How long a begun repair waits for the walk that ends it before a call lets it go: longer than a walk and its learn.
pub(crate) const OPEN_FOR: u64 = 15 * 60;

/// The repairs an ask began, by route id: the ask's walk ends them.
pub(crate) type Begun = Arc<Mutex<Vec<String>>>;

thread_local! {
    /// Set while this thread's calls answer an ask whose own walk of the page comes after a call that fails.
    static BEHIND: std::cell::RefCell<Option<Begun>> = const { std::cell::RefCell::new(None) };
}

/// `f`, with this thread's calls repairing behind the ask's walk where `begun` is given: a drifted route is marked and
/// its id kept in `begun`, and not learned again inside the call.
pub(crate) fn with_the_walk_behind<T>(begun: Option<Begun>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Begun>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BEHIND.with(|b| *b.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(BEHIND.with(|b| b.replace(begun)));
    f()
}

/// Whether this thread's calls repair behind the ask's walk.
pub(crate) fn walk_behind() -> bool {
    BEHIND.with(|b| b.borrow().is_some())
}

/// What a begun repair came to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ended {
    /// A route learned from the walk took its place (`by`; the same id where the walk learned the same call again).
    Kept { by: String },
    /// The walk learned no route, or the route may not be retired: it stands as it was, and why.
    Reverted(String),
    /// The repair was left open past [`OPEN_FOR`] with nothing to finish it: let go, the route as it was.
    Discarded(String),
}

/// One row of the repair log, `repairs.jsonl` beside `made.jsonl` (`unbrowse_files::REPAIRS`): a repair decision the
/// node made by itself, what it rests on and what it came to.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Row {
    /// When (seconds).
    pub at: u64,
    /// The route the decision is about: the old one, for a route learned again.
    pub route: String,
    pub site: String,
    /// The route's goal.
    pub what: String,
    /// What the site answered that says it drifted.
    pub cause: String,
    /// `relearn_behind`, `relearn_in_call`, `mark_drifted` or `settle`.
    pub action: String,
    /// `begun`, `kept`, `reverted`, `discarded` or `drifted`.
    pub result: String,
    /// What the decision rests on, in words.
    pub evidence: String,
    /// The route that took its place, where it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The route's life after the decision (`store::Life::name`).
    pub life: String,
}

/// Where the repair log is kept.
pub(crate) fn log_path() -> std::path::PathBuf {
    store::home().join("repairs.jsonl")
}

/// The site, goal and drift cause of route `id`, read before a decision changes it.
fn about(id: &str) -> (String, String, String) {
    let cause = |r: &Route| match r.life() {
        Life::Drifted { cause, .. } | Life::Relearning { cause, .. } => cause,
        _ => String::new(),
    };
    store::load_route(id).map(|r| (r.site.clone(), r.what.clone(), cause(&r))).unwrap_or_default()
}

/// Appends one row for route `id` (`site`, `what`, `cause` as they were before the decision) to the repair log.
fn log(id: &str, (site, what, cause): (String, String, String), action: &str, result: &str, evidence: String, by: Option<String>) {
    use std::io::Write;
    let life = store::life_of(id).map_or("gone", |l| l.name()).to_string();
    let row = Row { at: store::now(), route: id.to_string(), site, what, cause, action: action.into(), result: result.into(), evidence, by, life };
    let dir = store::home();
    let _ = unbrowse_files::private::dir_at(&dir);
    if let (Ok(mut f), Ok(line)) = (unbrowse_files::private::open(&log_path(), true), unbrowse_files::REPAIRS.to_vec(&row)) {
        let _ = writeln!(f, "{}", String::from_utf8_lossy(&line));
    }
}

/// The repair log's rows that read, oldest first.
#[cfg(test)]
pub(crate) fn logged() -> Vec<Row> {
    std::fs::read_to_string(log_path()).unwrap_or_default().lines().filter_map(|l| unbrowse_files::REPAIRS.read(l.as_bytes()).ok()).collect()
}

/// Marks `route`'s repair begun for `cause`, where this thread's calls repair behind the ask's walk. Whether it was.
pub(crate) fn begin(route: &Route, cause: &str) -> bool {
    let Some(begun) = BEHIND.with(|b| b.borrow().clone()) else { return false };
    let marked = store::update_route(&route.id, |r| r.turn = Some(Turn::Relearning { cause: cause.to_string(), since: store::now() }));
    if !matches!(marked, Ok(Some(_))) {
        return false;
    }
    begun.locked().push(route.id.clone());
    eprintln!("   [repair] {}: the site drifted ({cause}); the route is learned again from the walk that answers the ask", route.id);
    log(&route.id, about(&route.id), "relearn_behind", "begun", "the call failed as the site answered, and the ask walks its page next".into(), None);
    true
}

/// Ends the repairs `begun` holds, by what the ask's walk learned: `Ok` the route that stands after it, `Err` why it
/// learned none. Each id is taken out of `begun`. What each came to.
pub(crate) fn end(begun: &Begun, learned: Result<&Route, String>) -> Vec<(String, Ended)> {
    let ids: Vec<String> = std::mem::take(&mut *begun.locked());
    ids.into_iter()
        .map(|id| {
            let was = about(&id);
            let ended = match &learned {
                // The walk learned the very call again: it answers as learned.
                Ok(new) if new.id == id => {
                    let _ = store::update_route(&id, |r| r.turn = None);
                    Ended::Kept { by: id.clone() }
                }
                Ok(new) => retired_for(&id, new),
                Err(why) => {
                    let _ = store::update_route(&id, ended_at_its_turn);
                    Ended::Reverted(format!("the walk learned no route: {why}"))
                }
            };
            said(&id, &ended);
            logged_as(&id, was, "relearn_behind", &ended);
            (id, ended)
        })
        .collect()
}

/// A route's repair ended with nothing learned in its place: it stands as it was, drifted (what its call found).
fn ended_at_its_turn(r: &mut Route) {
    r.turn = match r.turn.take() {
        Some(Turn::Relearning { cause, since }) => Some(Turn::Drifted { cause, since }),
        other => other,
    };
}

/// Marks `route` drifted for `cause`, where its call found the site drifted and nothing learns it again: no walk came
/// after (`browser: never`), or learning it again inside the call failed (`evidence` says which). A repair already
/// under way is left be.
pub(crate) fn drifted(route: &Route, cause: &str, evidence: &str) {
    let mut marked = false;
    let _ = store::update_route(&route.id, |r| {
        if !matches!(r.turn, Some(Turn::Relearning { .. })) {
            r.turn = Some(Turn::Drifted { cause: cause.to_string(), since: store::now() });
            marked = true;
        }
    });
    if marked {
        log(&route.id, (route.site.clone(), route.what.clone(), cause.to_string()), "mark_drifted", "drifted", evidence.to_string(), None);
    }
}

/// Logs a route its own call learned again from its plan, inside the call (no walk came after it): `again` took its place.
pub(crate) fn learned_inside(route: &Route, cause: &str, again: &str) {
    log(&route.id, (route.site.clone(), route.what.clone(), cause.to_string()), "relearn_in_call", "kept", format!("learned again from its plan inside the call, as {again}"), Some(again.to_string()));
}

/// Logs what a repair came to.
fn logged_as(id: &str, was: (String, String, String), action: &str, ended: &Ended) {
    let (result, evidence, by) = match ended {
        Ended::Kept { by } if by == id => ("kept", "the walk learned the very same call again".to_string(), Some(by.clone())),
        Ended::Kept { by } => ("kept", format!("the walk that answered the ask learned {by}"), Some(by.clone())),
        Ended::Reverted(why) => ("reverted", why.clone(), None),
        Ended::Discarded(why) => ("discarded", why.clone(), None),
    };
    log(id, was, action, result, evidence, by);
}

/// Ends the repairs `begun` still holds once its ask is answered: its walk never learned (the ask ended before one).
pub(crate) fn end_unended(begun: &Begun) -> Vec<(String, Ended)> {
    end(begun, Err("the ask ended before a walk of its page learned one".into()))
}

/// `id` retired for `new`, its repair ended either way.
fn retired_for(id: &str, new: &Route) -> Ended {
    // Already gone from the store (the learn that answered retired it for what it learned): kept, by what took its place.
    match store::life_of(id) {
        Some(Life::Retired { by }) => return Ended::Kept { by: by.unwrap_or_else(|| new.id.clone()) },
        None => return Ended::Kept { by: new.id.clone() },
        Some(_) => {}
    }
    match store::retire_route_for(id, &new.id) {
        Ok(true) => Ended::Kept { by: new.id.clone() },
        Ok(false) => {
            let _ = store::update_route(id, ended_at_its_turn);
            Ended::Reverted(format!("it is the owner's own or listed, and stands beside {}", new.id))
        }
        Err(e) => {
            let _ = store::update_route(id, ended_at_its_turn);
            Ended::Reverted(format!("it could not be retired for {}: {e}", new.id))
        }
    }
}

fn said(id: &str, ended: &Ended) {
    let life = store::life_of(id).map_or("gone", |l| l.name());
    match ended {
        Ended::Kept { by } if by == id => eprintln!("   [repair] {id}: kept, the walk learned the same call again (now {life})"),
        Ended::Kept { by } => eprintln!("   [repair] {id}: kept, retired for {by}, learned from the walk that answered the ask (now {life})"),
        Ended::Reverted(why) => eprintln!("   [repair] {id}: reverted, the route stands as it was (now {life}): {why}"),
        Ended::Discarded(why) => eprintln!("   [repair] {id}: discarded, the route stands as it was (now {life}): {why}"),
    }
}

/// At a call of `route`: a repair left open by a node stopped mid-walk is ended. Finished where a route learned since it
/// began, for the same goal on the same site, stands (the old one is retired for it, and that route is handed back to
/// be called); let go once open past [`OPEN_FOR`]. A repair still within its time is left to its walk.
pub(crate) fn settle(route: &Route) -> Option<(Ended, Option<Route>)> {
    let Life::Relearning { cause, since } = route.life() else { return None };
    let was = (route.site.clone(), route.what.clone(), cause.clone());
    let learned_since = store::load_routes()
        .into_iter()
        .filter(|r| r.id != route.id && r.site == route.site && r.what == route.what && r.learned_at >= since && !matches!(r.life(), Life::Relearning { .. }))
        .max_by_key(|r| r.learned_at);
    let ended = match learned_since {
        Some(new) => {
            let ended = retired_for(&route.id, &new);
            let by = matches!(ended, Ended::Kept { .. }).then_some(new);
            (ended, by)
        }
        None if store::now().saturating_sub(since) >= OPEN_FOR => {
            let _ = store::update_route(&route.id, ended_at_its_turn);
            (Ended::Discarded(format!("begun {}s ago for '{}', and no walk ended it", store::now().saturating_sub(since), cause)), None)
        }
        None => return None,
    };
    said(&route.id, &ended.0);
    logged_as(&route.id, was, "settle", &ended.0);
    Some(ended)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn a_route(id: &str, what: &str) -> Route {
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({"steps": [{
            "exchange": 0, "method": "GET", "status": 200, "needs_browser": false, "url": format!("https://www.shop.example/{id}?q={{q}}"),
            "fields": [{"loc": {"in": "query", "key": "q"}, "class": "input", "name": "q", "default": "lamps", "secret": false}]
        }], "provisional": false}))
        .unwrap();
        let mut route = Route::from_graph(id.into(), what.into(), format!("https://www.shop.example/search?q=lamps&{id}"), graph).unwrap();
        route.id = id.into();
        route
    }

    /// A route's life is one typed state (`store::Life`), read whole: learned; confirmed by use on two days; drifted
    /// where a call found the site drifted and nothing learns it again; relearning behind an answer, which a later
    /// drift leaves be; retired for the route that took its place.
    #[test]
    fn a_routes_life_is_one_state_from_learned_to_retired() {
        store::scratch_home("repair-life");
        let mut old = a_route("old", "search the shop");
        store::save_route(&old).unwrap();
        assert_eq!(store::life_of("old"), Some(Life::Learned));
        old.stats.passed_at(86_400 * 3);
        old.stats.passed_at(86_400 * 4);
        store::save_route(&old).unwrap();
        assert_eq!(store::life_of("old"), Some(Life::Confirmed));
        drifted(&old, "410 at /api/search", "test");
        assert!(matches!(store::life_of("old"), Some(Life::Drifted { cause, .. }) if cause == "410 at /api/search"));
        let begun = Begun::default();
        assert!(with_the_walk_behind(Some(begun.clone()), || begin(&old, "410 again")));
        drifted(&old, "404", "test");
        assert!(matches!(store::life_of("old"), Some(Life::Relearning { cause, .. }) if cause == "410 again"), "a repair under way is left be");
        let new = a_route("new", "search the shop");
        store::save_route(&new).unwrap();
        end(&begun, Ok(&new));
        assert_eq!(store::life_of("old"), Some(Life::Retired { by: Some("new".into()) }));
        assert_eq!(store::life_of("new").map(|l| l.name()), Some("learned"));
        assert_eq!(store::life_of("never"), None);
    }

    /// Outside an ask whose walk comes after, nothing is marked: the call learns again inside itself, as before.
    #[test]
    fn no_repair_is_begun_where_no_walk_comes_after() {
        store::scratch_home("repair-no-walk");
        let old = a_route("old", "search the shop");
        store::save_route(&old).unwrap();
        assert!(!begin(&old, "410 at /api/search"));
        assert_eq!(store::life_of("old"), Some(Life::Learned));
    }

    /// The walk that answered the ask learned a route: the drifted one is retired for it, as it was learned, its repair
    /// ended; the id handed out is answered by the new route.
    #[test]
    fn a_begun_repair_is_kept_by_the_route_the_walk_learned_and_the_old_is_retired_not_edited() {
        store::scratch_home("repair-kept");
        let old = a_route("old", "search the shop");
        store::save_route(&old).unwrap();
        let begun = Begun::default();
        assert!(with_the_walk_behind(Some(begun.clone()), || begin(&old, "410 at /api/search")));
        assert!(matches!(store::life_of("old"), Some(Life::Relearning { cause, .. }) if cause == "410 at /api/search"));
        let new = a_route("new", "search the shop");
        store::save_route(&new).unwrap();
        let ended = end(&begun, Ok(&new));
        assert_eq!(ended, vec![("old".to_string(), Ended::Kept { by: "new".into() })]);
        assert!(store::load_route("old").is_none(), "the old route no longer stands");
        assert_eq!(store::took_the_place_of("old").map(|r| r.id), Some("new".into()));
        assert_eq!(serde_json::to_value(&store::load_retired("old").unwrap().graph).unwrap(), serde_json::to_value(&old.graph).unwrap(), "retired as it was learned");
        assert!(begun.locked().is_empty(), "each repair is ended once");
        assert!(end(&begun, Ok(&new)).is_empty(), "ending again changes nothing");
    }

    /// A walk that learned nothing leaves the route standing as it was, its repair ended.
    #[test]
    fn a_walk_that_learns_nothing_reverts_the_repair() {
        store::scratch_home("repair-reverted");
        let old = a_route("old", "search the shop");
        store::save_route(&old).unwrap();
        let begun = Begun::default();
        with_the_walk_behind(Some(begun.clone()), || begin(&old, "410"));
        let ended = end_unended(&begun);
        assert!(matches!(&ended[..], [(id, Ended::Reverted(_))] if id == "old"), "{ended:?}");
        let stands = store::load_route("old").unwrap();
        assert!(matches!(stands.life(), Life::Drifted { cause, .. } if cause == "410"), "it stands as it was, drifted");
        assert_eq!(serde_json::to_value(&stands.graph).unwrap(), serde_json::to_value(&old.graph).unwrap());
    }

    /// A node stopped mid-repair: the next call finds the repair on the route. A route learned since for the same goal
    /// finishes it; with none, a repair still within its time is left to its walk, and one past it is let go.
    #[test]
    fn a_repair_left_open_by_a_stopped_node_is_finished_or_let_go_at_the_next_call() {
        store::scratch_home("repair-settle");
        let mut old = a_route("old", "search the shop");
        old.turn = Some(Turn::Relearning { cause: "410".into(), since: store::now() });
        store::save_route(&old).unwrap();
        assert!(settle(&old).is_none(), "within its time, the walk may still end it");
        old.turn = Some(Turn::Relearning { cause: "410".into(), since: store::now() - OPEN_FOR - 1 });
        store::save_route(&old).unwrap();
        assert!(matches!(settle(&old), Some((Ended::Discarded(_), None))));
        assert!(matches!(store::life_of("old"), Some(Life::Drifted { .. })), "let go, the route as it was, drifted");

        old.turn = Some(Turn::Relearning { cause: "410".into(), since: store::now() - 5 });
        store::save_route(&old).unwrap();
        let mut other_goal = a_route("other", "list the shop's offers");
        other_goal.learned_at = store::now();
        store::save_route(&other_goal).unwrap();
        assert!(settle(&old).is_none(), "a route for another goal finishes nothing");
        let mut new = a_route("new", "search the shop");
        new.learned_at = store::now();
        store::save_route(&new).unwrap();
        match settle(&old) {
            Some((Ended::Kept { by }, Some(standing))) => assert_eq!((by.as_str(), standing.id.as_str()), ("new", "new")),
            other => panic!("finished by the route learned since: {other:?}"),
        }
        assert!(store::load_route("old").is_none());
        let _ = HashMap::<String, String>::new();
    }
}
