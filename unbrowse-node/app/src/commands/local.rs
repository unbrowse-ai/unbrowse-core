//! The owner's commands over this node's own state: the sites and sessions its browser holds, its settings, its routes.

use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::node::St;
use crate::rootkey::vault_keep;
use crate::{api, autostake, browse, run, share, store, terms, vault};

fn modified_secs(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// A profile or jar is named for its host; anything else in those folders is a scratch walk.
pub(crate) fn is_host(name: &str) -> bool {
    name.contains('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// A site the node's browser has walked: it keeps a persistent profile per host.
#[derive(Serialize)]
pub(crate) struct SiteView {
    pub(crate) host: String,
    pub(crate) walked: Option<u64>,
}

pub(crate) fn sites() -> Vec<SiteView> {
    let Ok(dir) = std::fs::read_dir(store::profiles_dir()) else { return Vec::new() };
    let mut out: Vec<SiteView> = dir
        .flatten()
        .filter_map(|e| {
            let host = e.file_name().into_string().ok()?;
            is_host(&host).then(|| SiteView { walked: modified_secs(&e.path()), host })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.walked));
    out
}

/// A live session the node holds for a site. Only the count of cookies crosses into the window,
/// never a value: agents and the UI see references, the jar stays in the core.
#[derive(Serialize)]
pub(crate) struct SessionView {
    pub(crate) host: String,
    pub(crate) cookies: usize,
    pub(crate) updated: Option<u64>,
}

pub(crate) fn sessions() -> Vec<SessionView> {
    let Ok(dir) = std::fs::read_dir(store::jars_dir()) else { return Vec::new() };
    let mut out: Vec<SessionView> = dir
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let host = file.strip_suffix(".json")?.to_string();
            if !is_host(&host) {
                return None;
            }
            let jar: serde_json::Map<String, serde_json::Value> = store::read_json_opt(&e.path(), &unbrowse_files::JAR)?;
            Some(SessionView { host, cookies: jar.len(), updated: modified_secs(&e.path()) })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.updated));
    out
}

/// Signs the node out of a site by dropping its jar and the host's browser profile; the next call to that site walks it
/// again. The profile holds the same session: left behind, the next walk would mint it straight back into the jar. A
/// browser open on the site holds it too, so it has to be closed first.
pub(crate) fn forget_session(host: String) -> Result<(), String> {
    if !is_host(&host) {
        return Err(format!("not a host: {host}"));
    }
    if browse::profile_in_use(&host).is_some() {
        return Err(format!("{host}'s browser is open and holds the session: close it first, then sign out"));
    }
    std::fs::remove_file(store::jar_path(&host)).map_err(|e| e.to_string())?;
    // What was forgotten is forgotten whole: how far the jar's cookies went goes with them.
    let _ = std::fs::remove_file(store::jar_scope_path(&host));
    match std::fs::remove_dir_all(store::profile_dir(&host)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("the session is gone from calls, but {host}'s browser profile stays: {e}")),
        _ => Ok(()),
    }
}

// ---- settings ----

pub(crate) fn settings() -> store::Settings {
    store::load_settings()
}

pub(crate) fn save_settings(mut settings: store::Settings) -> Result<store::Settings, String> {
    let _held = store::settings_held();
    // A window saves the whole object from its last read, which can predate an acknowledgement made from a shell.
    settings.terms_accepted = store::load_settings().terms_accepted;
    store::check_max_fetch(settings.max_fetch_usdc)?;
    store::check_auto_stake(settings.auto_stake_unb)?;
    store::check_max_fetch(settings.check_budget_usdc).map_err(|_| "the check budget is a sum of USDC, zero or more".to_string())?;
    for (what, v) in [("the deposit to keep", settings.deposit_floor_usdc), ("the gas to keep", settings.gas_reserve_usdc)] {
        if !(v.is_finite() && v >= 0.0) {
            return Err(format!("{what} is a sum of USDC, zero or more"));
        }
    }
    store::check_claim_gas_share(settings.claim_gas_share)?;
    store::save_settings(&settings)?;
    unbrowse_learn::egress::allow_private(settings.private_network);
    Ok(settings)
}

/// The owner answers the first-run screen. Only here and in `unbrowse-node terms accept` is an acknowledgement made.
pub(crate) fn accept_terms(keep_off: bool) -> Result<store::Settings, String> {
    let _held = store::settings_held();
    let s = terms::acknowledged(store::load_settings(), keep_off);
    store::save_settings(&s)?;
    Ok(s)
}

// ---- routes ----

pub(crate) fn routes() -> Vec<store::Route> {
    store::load_routes()
}

/// Deletes a route of the owner's. One live on the network goes through delisting first: its entry names this record,
/// peers pay for it, and with the record gone nothing here could delist it, so the entry would stay on the chain for good.
pub(crate) fn delete_route(id: String) -> Result<(), String> {
    if store::load_route(&id).is_some_and(|r| r.listing.is_some_and(|l| l.live)) {
        return Err("this route is live on the network: delist it first (Manage in My routes, the `delist_route` command, or `unbrowse-node share delist` for every route), then delete it".into());
    }
    store::delete_route(&id)
}

pub(crate) async fn call_route(node: St<'_>, id: String, inputs: HashMap<String, String>) -> Result<run::CallResult, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // The owner runs a kept copy of another contributor's route only while it is still listed, as agents do.
    share::still_listed(node, &route).await.map_err(|n| n.why())?;
    // And only while its body keeps the owner's session on the route's own site, the check every agent call makes.
    share::bound(&route)?;
    share::may_run_kept(node, &route)?;
    crate::browse::know_vault(&unbrowse_learn::identity::site_of(&route.site), node.key()?)?;
    let inputs = vault::fill_inputs(&vault_keep(node.key().map(|k| k as &dyn KeyStore))?, node.key()?, &route, &inputs, false)?;
    let started = run::CallEvent::start(&route, "You", None);
    node.events.emit("call", &started);
    let frames = api::heal_frames(node, &id);
    let kept = route.clone();
    let opener = node.clone();
    let r = tokio::task::spawn_blocking(move || run::call_watched(route, &inputs, "You", Some(frames), &[unbrowse_learn::fields::ALL.to_string()], Some(opener))).await.map_err(|e| e.to_string());
    let r = r.and_then(|r| r);
    node.events.emit("call", match &r {
        Ok(res) => started.end(res, None),
        Err(_) => started.failed(),
    });
    // Another contributor's route the rule refused was never sent: its body is set aside and the kept copy let go, as
    // for an agent's call (`api::call`), so the owner isn't handed it again either (R2.28).
    if let (Ok(res), Some(f)) = (&r, &kept.fetched) {
        match &res.refused {
            Some(why) if share::refused_for_what_it_says(&kept) => {
                node.share.set_aside(&f.content_id, why);
                share::drop_cached(node, &kept).await;
            }
            Some(why) => node.share.rest(&f.content_id, why),
            None => {}
        }
    }
    node.events.emit("activity", ());
    r
}

pub(crate) fn activity(limit: Option<usize>) -> Vec<store::Activity> {
    store::read_activity(limit.unwrap_or(200))
}

// ---- agents ----

/// What "Earn from routes I use" asks for when it is turned on with no budget (spec §76.1 item 3): the budget is the
/// owner's UNB the node puts on routes (R6.35), so it starts at 0 and the node never picks one.
pub const NEEDS_BUDGET: &str = "Earn from routes I use needs a budget: the most of your UNB the node may stake on the routes your agents use (budget_unb, above 0). It starts at 0, and the node never picks one, because the stake is your UNB, held on those routes until it comes off.";

#[derive(Serialize)]
pub(crate) struct Earning {
    /// The most UNB the node stakes by its agents' use or pick; 0 is off.
    pub(crate) budget_unb: f64,
    /// What the stake risks, said whenever it is turned on.
    pub(crate) risk: &'static str,
}

/// "Earn from routes I use" (spec §74, §75.3, §76.1 item 3): on with the budget the owner gives, or off. On with no
/// budget, or with 0, is refused with `NEEDS_BUDGET`: the node never picks a budget for the owner. Off sets it to 0, and
/// stake by use comes off at the next epoch close, and cools.
pub(crate) fn earn_from_use(on: bool, budget_unb: Option<f64>) -> Result<Earning, String> {
    let budget = match (on, budget_unb) {
        (false, _) => 0.0,
        (true, Some(b)) if b.is_finite() && b > 0.0 => b,
        (true, _) => return Err(NEEDS_BUDGET.into()),
    };
    let _held = store::settings_held();
    let mut s = store::load_settings();
    let was = s.auto_stake();
    s.auto_stake_unb = budget;
    store::save_settings(&s)?;
    if was != budget {
        store::log_activity(&store::Activity {
            at: store::now(),
            who: "You".into(),
            site: String::new(),
            what: if budget > 0.0 { "Turned on Earn from routes I use".into() } else { "Turned off Earn from routes I use".into() },
            kind: "wallet".into(),
            result: "done".into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(if budget > 0.0 { format!("A budget of {budget} UNB, from the next epoch close. {}", autostake::RISK) } else { "Stake by use comes off at the next epoch close, and cools".into() }),
        });
    }
    Ok(Earning { budget_unb: budget, risk: autostake::RISK })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terms::network_on;
    use crate::learn;

    /// A live route's record is what its entry names, so deleting it would strand the entry on the chain. It delists first.
    #[test]
    fn a_route_live_on_the_network_is_never_deleted_from_under_its_entry() {
        let _home = store::scratch_home("delete-live");
        let route = |id: &str, live: Option<bool>| -> store::Route {
            let mut r: store::Route = serde_json::from_value(serde_json::json!({
                "id": id, "site": "shop.example", "what": "list items", "method": "GET", "path": "/items", "root": "https://shop.example/", "inputs": [],
                "steps": 0, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
            }))
            .unwrap();
            r.listing = live.map(|live| store::Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live });
            r
        };
        store::save_route(&route("live", Some(true))).unwrap();
        store::save_route(&route("ended", Some(false))).unwrap();
        store::save_route(&route("plain", None)).unwrap();
        assert!(delete_route("live".into()).unwrap_err().contains("delist"));
        assert!(store::load_route("live").is_some());
        delete_route("ended".into()).unwrap();
        delete_route("plain".into()).unwrap();
    }

    /// Signing out of a site leaves nothing a walk could mint back: the jar and the host's browser profile go together.
    #[test]
    fn signing_out_leaves_no_session_for_the_next_walk_to_bring_back() {
        let _home = store::scratch_home("sign-out");
        let host = "shop.example";
        std::fs::create_dir_all(store::jar_path(host).parent().unwrap()).unwrap();
        store::write_json(&store::jar_path(host), &unbrowse_files::JAR, &std::collections::BTreeMap::from([("sid", "abc")])).unwrap();
        std::fs::create_dir_all(store::profile_dir(host).join("Default")).unwrap();
        std::fs::write(store::profile_dir(host).join("Default").join("Cookies"), "the session").unwrap();
        forget_session(host.into()).unwrap();
        assert!(!store::jar_path(host).exists());
        assert!(!store::profile_dir(host).exists());
    }

    #[test]
    fn a_settings_save_from_a_window_never_changes_the_acknowledgement() {
        store::scratch_home("terms-kept");
        accept_terms(false).unwrap();
        let kept = store::load_settings().terms_accepted;
        assert_eq!(kept.as_deref(), Some(terms::TERMS_VERSION));
        // A window's last read, from before the owner acknowledged in a shell.
        save_settings(store::Settings { terms_accepted: None, paused: true, ..store::load_settings() }).unwrap();
        assert_eq!(store::load_settings().terms_accepted, kept, "the save can't take it back");
        assert!(store::load_settings().paused, "and the rest of it is kept");
        // Nor can it make one: only the owner's answer does.
        store::scratch_home("terms-not-made");
        let saved = save_settings(store::Settings { terms_accepted: Some(terms::TERMS_VERSION.into()), ..store::Settings::default() }).unwrap();
        assert_eq!(saved.terms_accepted, None);
        assert!(!network_on());
    }

    #[test]
    fn hosts_only() {
        assert!(is_host("www.carousell.sg"));
        assert!(is_host("queue.sistic.com.sg"));
        assert!(!is_host("hook-door"));
        assert!(!is_host("../jars"));
        assert!(!is_host("a/b.com"));
        assert!(forget_session("../../etc/passwd".into()).is_err());
        assert!(store::load_route("../x").is_none());
    }

    /// "Earn from routes I use" starts at 0 and turning it on without a budget is refused by name (spec §76.1 item 3);
    /// on takes exactly the budget given, and off sets it back to 0.
    #[test]
    fn earning_from_routes_i_use_needs_a_budget_the_node_never_picks() {
        let _home = store::scratch_home("earn-budget");
        assert_eq!(store::load_settings().auto_stake(), 0.0, "off by default");
        for no in [None, Some(0.0), Some(-5.0), Some(f64::NAN)] {
            let e = earn_from_use(true, no).err().unwrap();
            assert!(e.contains("needs a budget") && e.contains("budget_unb"), "{e}");
        }
        assert_eq!(store::load_settings().auto_stake(), 0.0, "a refused switch stakes nothing");
        assert_eq!(earn_from_use(true, Some(2500.0)).unwrap().budget_unb, 2500.0);
        assert_eq!(store::load_settings().auto_stake(), 2500.0);
        assert_eq!(earn_from_use(false, Some(9.0)).unwrap().budget_unb, 0.0);
        assert_eq!(store::load_settings().auto_stake(), 0.0);
    }

    /// Reads this machine's real profiles and jars; prints what the window would get.
    #[test]
    fn reads_the_node_state() {
        let sites = sites();
        let sessions = sessions();
        println!("{} sites walked: {:?}", sites.len(), sites.iter().map(|s| &s.host).collect::<Vec<_>>());
        println!("{} live sessions: {:?}", sessions.len(), sessions.iter().map(|s| (&s.host, s.cookies)).collect::<Vec<_>>());
        assert!(sites.iter().all(|s| is_host(&s.host)));
    }

    /// End to end on a real site: walk HN search in the node's browser, keep its API call, call it browserless
    /// with a new query. Needs network and Chrome: `cargo test -p unbrowse-node-app -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn learns_and_calls_a_real_route() {
        let walks = learn::Walks::default();
        let view = learn::walk(&walks, "https://hn.algolia.com/?q=rust").expect("walk");
        println!("walked: {} exchanges, {} candidates", view.exchanges, view.candidates.len());
        for c in &view.candidates {
            println!("  #{} {} {}{} {} {}b {:?}", c.index, c.method, c.host, c.path, c.status, c.bytes, c.keys);
        }
        let pick = view.candidates.iter().find(|c| c.keys.iter().any(|k| k == "hits" || k == "results")).expect("the search call");
        let route = learn::keep(&walks, &view.walk, pick.index, "Search stories", &[]).expect("keep");
        println!("route {} {} {} inputs {:?}", route.id, route.method, route.path, route.inputs.iter().map(|i| (&i.name, &i.default)).collect::<Vec<_>>());
        let mut inputs = HashMap::new();
        if let Some(q) = route.inputs.iter().find(|i| i.default.as_deref() == Some("rust")) {
            inputs.insert(q.name.clone(), "tauri".to_string());
        }
        let r = run::call(&route.id, &inputs, "test").expect("call");
        println!("call ok={} {}ms error={:?}", r.ok, r.ms, r.error);
        assert!(r.ok);
        assert_eq!(route.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["q"], "the page's query is the input");
        let hits = r.data.as_ref().and_then(|d| d.get("hits")).and_then(|h| h.as_array()).expect("hits");
        let first = hits.first().and_then(|h| h.get("title")).and_then(|t| t.as_str()).unwrap_or_default().to_string();
        println!("first hit for \"tauri\": {first}");
        assert!(hits.iter().any(|h| h.to_string().to_lowercase().contains("tauri")), "the new query was used");
        store::delete_route(&route.id).unwrap();
    }

    /// The agent's path, no human choosing: walk a page with a goal, the node picks the call, keeps it, calls it.
    #[test]
    #[ignore]
    fn learns_the_goal_without_a_human() {
        let walks = learn::Walks::default();
        let (route, by) = learn::learn_goal(&walks, "https://hn.algolia.com/?q=rust", "search Hacker News stories").expect("learn");
        println!("hn: picked {} {} {} by {by}", route.method, route.site, route.path);
        assert!(route.site.contains("algolia.net") && route.inputs.iter().any(|i| i.name == "q"));
        let r = run::call(&route.id, &HashMap::from([("q".to_string(), "tauri".to_string())]), "test").unwrap();
        assert!(r.ok);
        store::delete_route(&route.id).unwrap();

        let (route, by) = learn::learn_goal(&walks, "https://unbrowse.ai", "list the sites unbrowse supports").expect("learn");
        println!("unbrowse.ai: picked {} {} {} by {by}", route.method, route.site, route.path);
        assert!(route.path.starts_with("/api/v1/sites"), "picked {}", route.path);
        store::delete_route(&route.id).unwrap();
    }
}
