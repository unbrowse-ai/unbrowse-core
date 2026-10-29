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

/// Whether `host` is a place on the internet: a public name, or an IP literal whose address is public.
pub fn on_the_internet(host: &str) -> bool {
    match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) => is_public_ip(ip),
        Err(_) => public_name(host),
    }
}

/// Whether a redirect may take a call from `from` to `to`. A call that began on the internet (at a public name, or
/// at a public address) is a call to the internet, and a site's redirect can't turn it into one inside the owner's
/// network: a hop to an address that isn't public, or to a name no public suffix lists (`localhost`, `printer.lan`),
/// is refused. A hop to a public name is let through and checked again when that name resolves. A call addressed
/// plainly to a private place may redirect anywhere, and so may every call when the owner has turned on Reach
/// private networks.
pub fn hop_allowed(from: &str, to: &str) -> bool {
    if ALLOW_PRIVATE.load(Ordering::Relaxed) || !on_the_internet(from) {
        return true;
    }
    on_the_internet(to)
}

/// Redirects a call follows: a browser's limit, and none that leads a call that began on the internet inside.
pub(crate) const MAX_REDIRECTS: usize = 10;

/// The redirect rule for the node's other clients. (The Chrome-shaped client follows its redirects hop by hop,
/// `http::next_hop`, under the same rule.)
pub fn reqwest_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|a| {
        let from = a.previous().first().and_then(|u| u.host_str()).unwrap_or_default().to_string();
        let to = a.url().host_str().unwrap_or_default().to_string();
        if a.previous().len() >= MAX_REDIRECTS {
            a.error("too many redirects")
        } else if !hop_allowed(&from, &to) {
            a.error(format!("{from} redirected to {to}, inside this network: the node doesn't follow a public name in"))
        } else {
            a.follow()
        }
    })
}

async fn resolve(host: String) -> Result<Vec<SocketAddr>, Box<dyn std::error::Error + Send + Sync>> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
    check(&host, &addrs)?;
    Ok(addrs)
}

/// The addresses `host` resolves to for a connection to `port`, with [`check`] on the answer: for a transport that
/// connects by itself (a socket) rather than through one of the guarded clients.
pub async fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((bare, port)).await.map_err(|e| format!("{host}: {e}"))?.collect();
    check(host, &addrs)?;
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

    /// A redirect can't take a call that began on the internet inside the network, by address or by local name;
    /// a call that began inside goes where it is sent.
    #[test]
    fn a_redirect_never_leads_a_public_call_inside() {
        for inside in ["169.254.169.254", "127.0.0.1", "10.0.0.5", "[::1]", "::ffff:127.0.0.1", "localhost", "printer.lan"] {
            assert!(!hop_allowed("shop.example.com", inside), "{inside}");
        }
        assert!(hop_allowed("shop.example.com", "93.184.215.14"));
        assert!(hop_allowed("shop.example.com", "login.example.org"), "a public name is checked when it resolves");
        assert!(hop_allowed("localhost", "127.0.0.1"));
        assert!(hop_allowed("10.0.0.5", "printer.lan"));
        allow_private(true);
        let allowed = hop_allowed("intranet.example.com", "10.0.0.5");
        allow_private(false);
        assert!(allowed);
    }

    /// A call addressed to a public address is a call to the internet as much as one to a public name: a redirect
    /// can't take it inside either.
    #[test]
    fn a_redirect_never_leads_a_call_to_a_public_address_inside() {
        for inside in ["127.0.0.1", "169.254.169.254", "10.0.0.5", "[::1]", "localhost"] {
            assert!(!hop_allowed("93.184.215.14", inside), "{inside}");
            assert!(!hop_allowed("[2606:2800:220:1:248:1893:25c8:1946]", inside), "{inside}");
        }
        assert!(hop_allowed("93.184.215.14", "shop.example.com"));
        assert!(hop_allowed("93.184.215.14", "93.184.215.15"));
        assert!(hop_allowed("192.168.1.1", "127.0.0.1"), "a call that began inside goes where it is sent");
    }

    /// A transport that connects by itself looks its host up through the same check.
    #[test]
    fn a_lookup_lets_a_plainly_addressed_place_through() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(rt.block_on(lookup("127.0.0.1", 9)).is_ok(), "an address asked for plainly");
        assert!(rt.block_on(lookup("localhost", 9)).is_ok(), "a local name");
    }

    /// The node's client, sent to a public name that answers with a redirect to the owner's loopback, refuses the
    /// hop. The name is pinned to a local server, so this needs no DNS.
    #[test]
    fn the_node_s_client_refuses_a_redirect_inside() {
        use std::io::{Read, Write};
        let inside = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (to, at) = (inside.local_addr().unwrap().port(), site.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = site.accept() {
                let _ = s.read(&mut [0u8; 1024]);
                let _ = write!(s, "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{to}/\r\ncontent-length: 0\r\n\r\n");
            }
        });
        let client = crate::tls::blocking().resolve("shop.example.com", at).build().unwrap();
        let err = client.get(format!("http://shop.example.com:{}/", at.port())).send().unwrap_err();
        assert!(format!("{err:?}").contains("inside this network"), "{err:?}");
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
