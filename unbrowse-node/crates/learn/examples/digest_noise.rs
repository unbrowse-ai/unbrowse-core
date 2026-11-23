//! UNB-280 noise probe: over a folder of route files, how many ids the digest names, and how many it would mark
//! `differs` if each route were someone else's, held to the owner's other passed routes on its site.
//! `cargo run -p unbrowse-learn --example digest_noise -- ~/.unbrowse/routes`. Prints names and counts, never values.

use std::collections::BTreeMap;
use unbrowse_learn::digest::{self, Baseline, Kind};
use unbrowse_learn::Graph;

struct R {
    site: String,
    graph: Graph,
    defaults: Vec<(String, String)>,
    own: bool,
}

fn main() {
    let dir = std::env::args().nth(1).expect("a routes folder");
    let mut routes = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Ok(graph) = serde_json::from_value::<Graph>(v["graph"].clone()) else { continue };
        let defaults = v["inputs"].as_array().into_iter().flatten()
            .filter_map(|i| Some((i["name"].as_str()?.to_string(), i["default"].as_str()?.to_string())))
            .collect();
        let passed = v["stats"]["passed"].as_u64().unwrap_or(0) > 0;
        let own = v["yours"].as_bool().unwrap_or(false) && passed;
        routes.push(R { site: v["site"].as_str().unwrap_or("").to_string(), graph, defaults, own });
    }
    let mut flagged_id_on_change = 0;
    let (mut with_ids, mut flagged_id, mut flagged_money, mut compared) = (0, 0, 0, 0);
    let mut names: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (i, r) in routes.iter().enumerate() {
        let mut b = Baseline::default();
        for (j, o) in routes.iter().enumerate() {
            if j != i && o.own && o.site == r.site {
                b.add(&o.graph, o.defaults.iter().map(|(n, v)| (n.as_str(), v.as_str())));
            }
        }
        let d = digest::digest(&r.site, &r.graph, true, &b);
        let ids: Vec<_> = d.money_and_identity.iter().filter(|m| m.kind == Kind::Id).collect();
        if !ids.is_empty() {
            with_ids += 1;
        }
        if b.routes() > 0 {
            compared += 1;
            if ids.iter().any(|m| m.differs) {
                flagged_id += 1;
            }
            let change = |n: usize| d.steps.iter().any(|s| s.n == n && s.does == digest::Does::Change);
            if ids.iter().any(|m| m.differs && change(m.step)) {
                flagged_id_on_change += 1;
                for m in ids.iter().filter(|m| m.differs && change(m.step)) {
                    println!("on a change: {} {} ({:?})", r.site, m.name, m.source);
                }
            }
            if d.money_and_identity.iter().any(|m| m.differs && m.kind == Kind::PayeeOrAccount) {
                flagged_money += 1;
            }
        }
        for m in ids.iter().filter(|m| m.differs) {
            let does = d.steps.iter().find(|s| s.n == m.step).map(|s| (s.does, s.method.clone()));
            println!("marked: {} step {} {:?} {} {:?} differs={} baseline={}", r.site, m.step, does, m.at, m.source, m.differs, b.routes());
        }
        for m in ids {
            let e = names.entry(format!("{} {}", r.site, m.name)).or_default();
            e.0 += 1;
            e.1 += usize::from(m.differs);
        }
    }
    println!("routes {} | naming an id {with_ids} | with a baseline {compared} | flagged by an id {flagged_id} (on a change step {flagged_id_on_change}) | by a payee or account {flagged_money}", routes.len());
    let mut by: Vec<_> = names.into_iter().collect();
    by.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then(b.1 .0.cmp(&a.1 .0)));
    for (name, (n, differs)) in by.iter().take(60) {
        println!("{differs:>4} differs / {n:>4} named  {name}");
    }
}
