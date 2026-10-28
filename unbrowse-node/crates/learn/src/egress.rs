//! Where the node's own calls may land. A name the public DNS answers for (one under a listed public suffix) is a
//! place on the internet, and a call to it is a call to the internet: if it resolves to a loopback, private or
//! link-local address, the name has been pointed inside the owner's network, by a rebinding attacker or a poisoned
//! answer, and the call is refused. A call addressed plainly to a private place (an IP literal, `localhost`, a name
//! no public suffix lists) says where it goes, and goes there.
//!
//! An owner whose company gives public names private addresses (split-horizon DNS for an intranet) turns this off in
//! Settings ("Reach private networks"), and the app tells this module with [`allow_private`].
//!
//! The check sits in the resolver, so the addresses checked are the addresses the client connects to: there is no
//! second lookup for an answer to change between.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};

pub use agent_browser_core::intercept::is_public_ip;

static ALLOW_PRIVATE: AtomicBool = AtomicBool::new(false);

/// Whether a public name may resolve to a private address: the owner's setting, set by the app.
pub fn allow_private(on: bool) {
    ALLOW_PRIVATE.store(on, Ordering::Relaxed);
}

/// Whether `host` is a name the public DNS answers for: under a public suffix the list knows, and not the suffix
/// itself. An IP literal is not a name.
pub fn public_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() || host.starts_with('[') {
        return false;
    }
    match psl::suffix(host.as_bytes()) {
        Some(s) if s.is_known() => s.as_bytes().len() < host.len(),
        _ => false,
    }
}

/// Refuses an answer that points a public name inside the owner's network.
pub fn check(host: &str, addrs: &[SocketAddr]) -> Result<(), String> {
    if ALLOW_PRIVATE.load(Ordering::Relaxed) || !public_name(host) {
        return Ok(());
    }
    match addrs.iter().find(|a| !is_public_ip(a.ip())) {
        Some(a) => Err(format!(
            "{host} is a public name that resolved to {}, inside this network: the node doesn't follow a public name in. \
             If {host} is your own network's, turn on Reach private networks in Settings",
            a.ip()
        )),
        None => Ok(()),
    }
}

async fn resolve(host: String) -> Result<Vec<SocketAddr>, Box<dyn std::error::Error + Send + Sync>> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
    check(&host, &addrs)?;
    Ok(addrs)
}

/// The system resolver, with [`check`] on every answer.
#[derive(Clone, Copy, Default)]
pub struct Resolver;

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move { resolve(host).await.map(|a| Box::new(a.into_iter()) as reqwest::dns::Addrs) })
    }
}

impl wreq::dns::Resolve for Resolver {
    fn resolve(&self, name: wreq::dns::Name) -> wreq::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move { resolve(host).await.map(|a| Box::new(a.into_iter()) as wreq::dns::Addrs) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ip: &str) -> Vec<SocketAddr> {
        vec![SocketAddr::new(ip.parse().unwrap(), 443)]
    }

    #[test]
    fn a_public_name_is_one_under_a_listed_suffix() {
        assert!(public_name("shop.example.com"));
        assert!(public_name("a.b.co.uk"));
        assert!(!public_name("co.uk"), "a suffix itself names no one");
        assert!(!public_name("localhost"));
        assert!(!public_name("printer.lan"), "a suffix no list knows is a local name");
        assert!(!public_name("10.0.0.1"));
        assert!(!public_name("::1"));
    }

    /// A public name that answers with an address inside the network is refused; the same address asked for plainly
    /// is not, and the owner's setting lets the name in.
    #[test]
    fn a_public_name_never_leads_inside_the_network() {
        assert!(check("rebind.example.com", &at("127.0.0.1")).is_err());
        assert!(check("rebind.example.com", &at("192.168.1.1")).is_err());
        assert!(check("rebind.example.com", &at("169.254.169.254")).is_err(), "the cloud metadata address");
        assert!(check("rebind.example.com", &at("::1")).is_err());
        assert!(check("rebind.example.com", &[at("93.184.215.14")[0], at("10.0.0.5")[0]]).is_err(), "one inside is enough");
        assert!(check("shop.example.com", &at("93.184.215.14")).is_ok());
        assert!(check("localhost", &at("127.0.0.1")).is_ok());
        assert!(check("127.0.0.1", &at("127.0.0.1")).is_ok());
        allow_private(true);
        let allowed = check("intranet.example.com", &at("10.0.0.5")).is_ok();
        allow_private(false);
        assert!(allowed);
    }

    /// Both transports, against a public name whose DNS answers 127.0.0.1. Needs DNS, so it runs on request.
    #[test]
    #[ignore = "needs DNS"]
    fn the_node_s_clients_refuse_a_name_pointed_inside() {
        let err = crate::tls::blocking().build().unwrap().get("http://localtest.me:9/").send().unwrap_err();
        assert!(format!("{err:?}").contains("inside this network"), "{err:?}");
        let mut chrome = crate::http::ChromeFetch::new().unwrap();
        let req = crate::replay::Request { method: "GET".into(), url: "http://localtest.me:9/".parse().unwrap(), exchange: 0, headers: vec![], body: None };
        let err = crate::replay::Fetch::fetch(&mut chrome, &req).unwrap_err();
        assert!(format!("{err:?}").contains("inside this network"), "{err:?}");
    }
}
