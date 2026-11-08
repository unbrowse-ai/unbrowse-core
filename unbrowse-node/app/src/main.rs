#[macro_use]
mod antithesis;
mod agents;
mod agent_user;
mod api;
mod apischema;
mod applinks;
mod arc;
mod autobounty;
mod autolist;
mod autostake;
mod browse;
mod browsers;
mod build_config;
mod chain;
mod commands;
mod bounty;
mod erc8004;
#[cfg(test)]
mod formats;
mod frames;
mod hands;
mod health;
mod import;
mod inflight;
mod leak;
mod learn;
mod listing;
mod link;
mod money;
mod network;
mod owner_dialog;
mod tty;
mod owner_nodes;
mod earnings;
mod passkey;
mod peers;
mod rank;
mod recipe;
mod report;
mod reserve;
mod routelink;
mod rpc;
mod run;
mod setups;
mod share;
mod socket;
mod store;
mod telemetry;
mod terms;
#[cfg(test)]
mod testchain;
mod update;
mod vault;
mod watchtower;
mod witness;
mod sitepolicy;
mod sync;
mod boot;
mod cli;
mod node;
mod rekey;
mod rootkey;

/// Dev builds keep their key under a separate Keychain item, so testing never touches a
/// real identity.
const DEV: bool = cfg!(debug_assertions);

// Links the Antithesis coverage runtime, which the sanitizer-coverage rustflags of antithesis/Dockerfile call into.
#[cfg(feature = "antithesis-coverage")]
use antithesis_instrumentation as _;

/// The node runs on its own, with no window: agents reach it on 127.0.0.1, and the owner's window (a separate,
/// native app) watches it over the same port with the owner's token. Closing the window leaves the node working.
/// Started with words, it runs the shell command they name instead (`cli`).
fn main() {
    // Registers the harness's assertion catalog before anything can reach an assertion.
    #[cfg(feature = "antithesis")]
    antithesis_sdk::antithesis_init();
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = cli::run(&args[1..]) {
        std::process::exit(code);
    }
    boot::run();
}
