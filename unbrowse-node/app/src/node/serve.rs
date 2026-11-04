//! Starting the node: the checks before it starts, the node itself, the tasks it runs on its own, and serving the
//! agent API and the window on 127.0.0.1 until the owner or the system asks it to stop.

use std::sync::Arc;

use crate::node::background::{claim_loop, join_peers, start_chain};
use crate::node::{host_name, open_identity, root_store, DEV, Node, NodeInfo};
use crate::sync::Shared;
use crate::{agents, api, autolist, browsers, chain, learn, link, web::passkey, peers, report, share, store, sync, telemetry, update};

/// Runs the node: it serves agents on 127.0.0.1, and the owner's window (a separate, native app) watches it over the
/// same port with the owner's token. Closing the window leaves the node working.
pub(crate) fn run() {
    // A newer release unpacked here runs instead of this one.
    update::run_newest();
    // Settings a newer node wrote stop this one from starting: run on the defaults instead, it could turn back on
    // what the owner turned off there.
    if let Err(e) = store::settings_readable() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    passkey::announce();
    autolist::announce();
    unbrowse_learn::egress::allow_private(store::load_settings().private_network);
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        let keys = match root_store() {
            Ok(k) => k,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        let port = store::api_port();
        let owner_token = match api::owner_token() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("making the owner's token: {e}");
                std::process::exit(1);
            }
        };
        let node = Arc::new(Node {
            keys,
            identity: std::sync::RwLock::new(None),
            info: NodeInfo { name: host_name(), version: env!("CARGO_PKG_VERSION").into(), api_port: port, dev: DEV },
            walks: learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: share::Share::kept(&store::home()),
        });
        // The browser walks and browsing launch, when there is one. None is fetched here: the browser is an add-on,
        // fetched the first time something needs it (`browsers::ensure`) or by `unbrowse browser install`, and the
        // node serves everything else without it.
        browsers::apply();
        update::run(node.clone());
        // The first Keychain read can wait on a macOS dialog for as long as the owner takes, so it runs on its own
        // thread and nothing else holds for it.
        let n = node.clone();
        std::thread::spawn(move || {
            let id = root_store().and_then(|k| open_identity(k.as_ref()));
            *n.identity.writing() = Some(id);
            n.events.emit("identity", ());
        });
        // Once the key is readable, the node says it started: signed by that key, and naming its owner if linked.
        let n = node.clone();
        tokio::spawn(async move {
            while n.identity.reading().is_none() {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            if n.unlocked() {
                link::send_event(&n, "node_started");
                // The first agent key, made by the node itself so agents connect with no key for the owner to make
                // (`unb connect`); local, no chain write. Then its grants kept current, hourly.
                if let Ok(keys) = n.key() {
                    match agents::ensure_first(keys, n.info.api_port) {
                        Ok(Some(a)) => eprintln!("agents: made the first agent key, {} (`unbrowse connect` registers it with Claude Code)", a.name),
                        Ok(None) => {}
                        Err(e) => eprintln!("agents: couldn't make the first agent key: {e}"),
                    }
                }
                sync::keep_running("agents", move || {
                    let n = n.clone();
                    async move {
                        loop {
                            agents::keep_granted(&n).await;
                            tokio::select! {
                                _ = tokio::time::sleep(std::time::Duration::from_secs(3_600)) => {}
                                _ = link::SIGNED_IN.notified() => {}
                            }
                        }
                    }
                })
                .await;
            }
        });
        // The chain: start it, then claim what agents paid for, once a minute (FR-6b: claimed automatically,
        // batched, always inside the payer's window). Each step that can fail at boot is tried again until it
        // works, so a node that booted while its chain didn't answer comes all the way up once it does.
        let n = node.clone();
        tokio::spawn(async move {
            start_chain(&n).await;
            let peers = n.clone();
            tokio::spawn(sync::keep_running("peers", move || join_peers(peers.clone(), port)));
            sync::keep_running("claims", move || {
                let n = n.clone();
                async move { claim_loop(&n).await }
            })
            .await;
        });
        eprintln!("unbrowse-node: agents and the window reach this node at 127.0.0.1:{port}");
        telemetry::start(&node.info.version, DEV);
        report::start(&node.info.version, DEV, &node.info.name);
        // A stop the owner or the system asks for (SIGTERM from a service stop or a logout, SIGINT from the terminal,
        // SIGHUP when it closes) is a clean one: the node tells its peers it is leaving before it goes, so it drops
        // out of every lookup at once rather than when its records lapse. A crash says nothing; the records' short
        // life covers it.
        tokio::select! {
            served = api::serve(node.clone(), port, owner_token) => {
                if let Err(e) = served {
                    eprintln!("agent API: {e}");
                    peers::leave(&node).await;
                    std::process::exit(1);
                }
            }
            why = stop_asked() => {
                eprintln!("unbrowse-node: {why}: leaving the peer network and stopping");
                peers::leave(&node).await;
                std::process::exit(0);
            }
        }
    });
}

/// Resolves when the owner or the system asks the node to stop, naming how.
async fn stop_asked() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup())) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = term.recv() => "asked to stop (SIGTERM)",
            _ = int.recv() => "interrupted (SIGINT)",
            _ = hup.recv() => "its terminal closed (SIGHUP)",
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let (Ok(mut c), Ok(mut close), Ok(mut shutdown)) = (windows::ctrl_c(), windows::ctrl_close(), windows::ctrl_shutdown()) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = c.recv() => "interrupted (Ctrl-C)",
            _ = close.recv() => "its console closed",
            _ = shutdown.recv() => "the system is shutting down",
        }
    }
}
