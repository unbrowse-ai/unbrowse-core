//! `unbrowse-node earnings` from a shell, beside the earnings it prints.

use crate::{money, owner_client};

/// `unbrowse-node earnings`: what the wallet earned, by where it came from (`earnings::of`): its coin stakes, the fetch's
/// fallback as a contributor, and the route share its entries sent to their coins; each claimed and still to take.
pub(crate) fn run() -> i32 {
    match owner_client::call("earnings", serde_json::json!({})) {
        Ok(v) => {
            let row = |name: &str, l: &serde_json::Value| {
                let n = |k: &str| l[k].as_f64().unwrap_or(0.0);
                println!("{name:<18} earned {:>10.6}  taken {:>10.6}  to take {:>10.6}", n("earned"), n("claimed"), n("to_claim"));
            };
            row("from staking", &v["staking"]);
            row("as contributor", &v["contributor"]);
            let n = |k: &str| v[k].as_f64().unwrap_or(0.0);
            println!("your entries' lines sent {} USDC to their coins, which pays whoever stakes them", money::usdc(n("routes_paid")));
            println!("in all: ${} to take to your account (collect_earnings, or the Money screen's Cash out)", money::usdc(n("to_claim")));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
