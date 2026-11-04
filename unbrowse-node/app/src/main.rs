//! `unbrowse-node`: with no words it runs the node (`node::serve`); with words, one of the shell's commands (`cli`).
#[macro_use]
mod antithesis;
mod agents;
mod api;
mod apischema;
mod applinks;
mod arc;
mod autolist;
mod autostake;
mod browse;
mod browsers;
mod build_config;
mod chain;
mod cli;
mod bounty;
mod erc8004;
#[cfg(test)]
mod formats;
mod frames;
mod hands;
mod health;
mod import;
mod leak;
mod learn;
mod listing;
mod link;
mod money;
mod network;
mod node;
mod owner;
mod owner_nodes;
mod earnings;
mod passkey;
mod peers;
mod rank;
mod recipe;
mod report;
mod reserve;
mod rpc;
mod run;
mod share;
mod socket;
mod store;
mod telemetry;
#[cfg(test)]
mod testchain;
mod update;
mod vault;
mod watchtower;
mod witness;
mod sitepolicy;
mod sync;

// Links the Antithesis coverage runtime, which the sanitizer-coverage rustflags of antithesis/Dockerfile call into.
#[cfg(feature = "antithesis-coverage")]
use antithesis_instrumentation as _;

fn main() {
    // Registers the harness's assertion catalog before anything can reach an assertion.
    #[cfg(feature = "antithesis")]
    antithesis_sdk::antithesis_init();
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    node::serve::run();
}
