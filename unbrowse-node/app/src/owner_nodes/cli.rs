//! `unbrowse-node nodes …` from a shell, beside the owner's nodes it lists and changes.

use crate::{chain, owner_client};

/// `unbrowse-node nodes [grant]`: one wallet owning several nodes (spec §76.1 item 1.7).
/// - `nodes`: the owner's wallet, its deposit, and every key it granted, this node's marked;
/// - `nodes grant`: the calls the owner's wallet sends so this node's agents pay from its deposit, each as a `cast send`
///   line for a wallet of one's own. The node can't send them: a grant is the wallet's own.
pub(crate) fn run(args: &[String]) -> i32 {
    let done = (|| -> Result<(), String> {
        match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [] => {
                let n = owner_client::call("owner_nodes", serde_json::json!({}))?;
                println!("your wallet {}: {} USDC in its deposit", n["wallet"].as_str().unwrap_or_default(), n["deposit_usdc"]);
                if let Some(by) = n["renew_by"].as_u64() {
                    println!("its grant to this node's agents runs out at {by} (unix time): `unbrowse-node nodes renew` renews it in one step");
                }
                let keys = n["keys"].as_array().cloned().unwrap_or_default();
                if keys.is_empty() {
                    println!("it has granted no node's key yet: `unbrowse-node nodes grant` says what to send");
                }
                println!("a key the wallet grants only pays, up to its cap: each node signs its listings with its own wallet's key");
                for k in keys {
                    let whose = if k["this_node"] == true { format!("this node, {}", k["name"].as_str().unwrap_or_default()) } else { "another node".into() };
                    let state = if k["revoked"] == true { "revoked".to_string() } else { format!("{} of {} USDC this epoch", k["spent_usdc"], k["cap_usdc"]) };
                    println!("  {} ({whose}): {state}", k["agent"].as_str().unwrap_or_default());
                }
            }
            ["grant"] => {
                let g = owner_client::call("wallet_grant", serde_json::json!({}))?;
                let calls = g["calls"].as_array().cloned().unwrap_or_default();
                if calls.is_empty() {
                    println!("your wallet {} grants every key on this node; they pay from its deposit ({} USDC)", g["wallet"].as_str().unwrap_or_default(), g["deposit_usdc"]);
                    return Ok(());
                }
                println!("send these from your wallet {} (the node can't: a grant is the wallet's own):", g["wallet"].as_str().unwrap_or_default());
                for c in calls {
                    println!("\n# {}\ncast send {} {} --rpc-url {}", c["what"].as_str().unwrap_or_default(), c["to"].as_str().unwrap_or_default(), c["data"].as_str().unwrap_or_default(), chain::url());
                }
                println!("\nthen fund the wallet's deposit (Settlement's deposit, from the wallet). The node takes the grants at its next pass, within the hour, or at once when you run `unbrowse-node nodes`; a key already paying this epoch moves at the next.");
            }
            ["renew"] => {
                let r = owner_client::call("wallet_renew", serde_json::json!({}))?;
                match r["url"].as_str() {
                    None => println!("your wallet's grants to this node's keys are current: nothing to renew"),
                    Some(url) => {
                        println!("renew in one step at {url}{}", if r["opened"] == true { " (opened in your browser)" } else { "" });
                        println!("or, from a wallet of your own:");
                        for c in r["calls"].as_array().cloned().unwrap_or_default() {
                            println!("cast send {} {} --rpc-url {}", c["to"].as_str().unwrap_or_default(), c["data"].as_str().unwrap_or_default(), chain::url());
                        }
                    }
                }
            }
            _ => return Err("usage: unbrowse-node nodes [grant | renew]".into()),
        }
        Ok(())
    })();
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
