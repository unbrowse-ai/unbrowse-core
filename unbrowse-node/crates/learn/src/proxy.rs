//! The resolver the node's own browser uses: a SOCKS5 proxy that resolves every name itself, checks the answer
//! against the node's egress rule, and only then opens the connection.
//!
//! Chrome connects to it and hands it a hostname; this resolves that name through [`crate::egress`], which refuses a
//! public name that answers with an address inside the owner's network, and pins the address it checked. So a page the
//! browser loads can no longer resolve a public name to the owner's loopback, intranet or the cloud metadata address:
//! that was the gap `SECURITY.md` recorded — "pages the node's browser loads resolve in the browser".
//!
//! Why a proxy and not the engine's fetch interception: interception answers each request from Rust, so the site is
//! handed Rust's TLS handshake instead of the browser's, and the handshake is exactly what the door reads. A SOCKS5
//! tunnel carries the browser's own bytes untouched — Chrome's ClientHello and HTTP/2 settings arrive as they are —
//! while the name is resolved here. The tunnel is opaque: nothing is learned from the traffic and nothing rewritten.
//!
//! The rule is the node's own (`Egress::Own`): a public name must resolve to a public address, and a place addressed
//! plainly (an IP literal, or a name no public suffix lists) goes where it says, so an intranet the owner browses still
//! works and "Reach private networks" still applies.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// How long the proxy waits for a client that connected and says nothing, and for a target to accept.
const HELLO: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(10);

/// The proxy's port for this process, started on first ask. `None` when it couldn't start, and then the browser is
/// launched without it, as before.
static SOCKS: OnceLock<Option<u16>> = OnceLock::new();

/// Which sites leave through which upstream: a registrable site (or `*`) to a `socks5://user:pass@host:port`. A site
/// with one sends its browser and its browserless calls through the same public address, so the client that earned a
/// credential and the calls that spend it are the same client to the site. Empty: direct, as before.
static PINS: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// Sets the pins from the owner's settings: keys lowercased, blank entries dropped. A site's own entry wins over `*`.
pub fn pin_all(pins: BTreeMap<String, String>) {
    let mut held = PINS.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    *held = pins
        .into_iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect();
}

/// The upstream `host` leaves through, if one is pinned: its own site's, else `*`.
pub fn pinned(host: &str) -> Option<String> {
    let held = PINS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    let site = crate::identity::site_of(host);
    held.get(&host.to_ascii_lowercase())
        .or_else(|| held.get(&site.to_ascii_lowercase()))
        .or_else(|| held.get("*"))
        .cloned()
}

/// The local proxy's address, when it is up: a client whose site is pinned goes through it, so the pin applies to the
/// browserless side exactly as it does to the browser's.
pub fn local_url() -> Option<String> {
    let port = (*SOCKS.get_or_init(start))?;
    Some(format!("socks5h://127.0.0.1:{port}"))
}

/// The browser flags that send every connection through the proxy: `--proxy-server`; the bypass list that keeps
/// Chrome from taking loopback around it (`<-loopback>` *removes* Chrome's implicit loopback bypass); and
/// `--disable-quic`, so Chrome can't reach an origin over UDP QUIC (which a TCP proxy can't carry) and skip the check.
/// `None` when the proxy isn't up.
pub fn flags() -> Option<Vec<String>> {
    let port = (*SOCKS.get_or_init(start))?;
    Some(vec![
        format!("--proxy-server=socks5://127.0.0.1:{port}"),
        "--proxy-bypass-list=<-loopback>".to_string(),
        "--disable-quic".to_string(),
    ])
}

/// Starts the proxy on a thread of its own: `None` when it couldn't bind.
fn start() -> Option<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    listener.set_nonblocking(true).ok()?;
    std::thread::Builder::new()
        .name("unbrowse-browser-proxy".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            rt.block_on(async move {
                let Ok(listener) = TcpListener::from_std(listener) else { return };
                loop {
                    let Ok((client, _)) = listener.accept().await else { continue };
                    tokio::spawn(serve(client));
                }
            });
        })
        .ok()?;
    Some(port)
}

/// One client: greet, take its CONNECT, resolve and check the name, open the target, and tunnel.
async fn serve(mut client: TcpStream) {
    let Some((host, port)) = tokio::time::timeout(HELLO, handshake(&mut client)).await.ok().flatten() else { return };
    let Some(addrs) = resolve(&host, port).await else {
        // Say so, so the client stops waiting. The rule's own words go to the node's log, never to the page.
        let _ = reply(&mut client, false).await;
        return;
    };
    // A pinned site leaves through its upstream: the address is the one resolved and checked here, while the public
    // address the site sees is the upstream's.
    let target = match pinned(&host) {
        Some(upstream) => match chain(&upstream, &addrs).await {
            Some(t) => Some(t),
            None => {
                eprintln!("browser proxy: {host}: the pinned upstream {} did not carry it", named(&upstream));
                let _ = reply(&mut client, false).await;
                return;
            }
        },
        None => {
            let mut direct = None;
            for addr in addrs {
                if let Ok(Ok(t)) = tokio::time::timeout(CONNECT, TcpStream::connect(addr)).await {
                    direct = Some(t);
                    break;
                }
            }
            direct
        }
    };
    let Some(mut target) = target else {
        let _ = reply(&mut client, false).await;
        return;
    };
    if reply(&mut client, true).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut target).await;
}

/// The name and port a SOCKS5 client asked to reach. `None` for a client that isn't speaking SOCKS5, or asks for BIND
/// or UDP, which this proxy doesn't offer.
async fn handshake(client: &mut TcpStream) -> Option<(String, u16)> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await.ok()?;
    if head[0] != 5 {
        return None;
    }
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await.ok()?;
    // Only "no authentication": the proxy listens on loopback for this machine's browser, and anyone who can reach it
    // can already read the node's files.
    if !methods.contains(&0) {
        client.write_all(&[5, 0xFF]).await.ok()?;
        return None;
    }
    client.write_all(&[5, 0]).await.ok()?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await.ok()?;
    if request[0] != 5 || request[1] != 1 {
        return None; // CONNECT only
    }
    let host = match request[3] {
        1 => {
            let mut a = [0u8; 4];
            client.read_exact(&mut a).await.ok()?;
            IpAddr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            client.read_exact(&mut n).await.ok()?;
            let mut name = vec![0u8; n[0] as usize];
            client.read_exact(&mut name).await.ok()?;
            String::from_utf8(name).ok()?
        }
        4 => {
            let mut a = [0u8; 16];
            client.read_exact(&mut a).await.ok()?;
            IpAddr::from(a).to_string()
        }
        _ => return None,
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await.ok()?;
    Some((host, u16::from_be_bytes(port)))
}


/// An upstream as the node's log names it: by its host. Its URL carries the exit's user and password, which a log
/// never does, and one that isn't a URL is not repeated at all.
fn named(upstream: &str) -> String {
    url::Url::parse(upstream).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "(not a URL)".to_string())
}

/// Opens a tunnel to one of `addrs` through `upstream`, a SOCKS5 proxy: the CONNECT names the address this proxy
/// resolved and checked, so the address used is the address checked, while the public address is the upstream's. The
/// upstream's user and password, when its URL names them, go in SOCKS5's own authentication.
async fn chain(upstream: &str, addrs: &[SocketAddr]) -> Option<TcpStream> {
    let url = url::Url::parse(upstream).ok()?;
    if url.scheme() != "socks5" && url.scheme() != "socks5h" {
        eprintln!("browser proxy: {}: only a socks5:// upstream can carry a pinned site", named(upstream));
        return None;
    }
    let host = url.host_str()?;
    let port = url.port().unwrap_or(1080);
    let password = url.password().map(str::to_string);
    let mut server = tokio::time::timeout(CONNECT, TcpStream::connect((host, port))).await.ok()?.ok()?;
    // Greet: no authentication, and its username/password when the URL names one.
    let methods: Vec<u8> = if password.is_some() { vec![0, 2] } else { vec![0] };
    let mut greet = vec![5u8, methods.len() as u8];
    greet.extend_from_slice(&methods);
    server.write_all(&greet).await.ok()?;
    let mut answer = [0u8; 2];
    server.read_exact(&mut answer).await.ok()?;
    if answer[0] != 5 {
        return None;
    }
    if answer[1] == 2 {
        let user = url.username().as_bytes();
        let pass = password.as_deref().unwrap_or_default().as_bytes();
        let mut auth = vec![1u8, user.len() as u8];
        auth.extend_from_slice(user);
        auth.push(pass.len() as u8);
        auth.extend_from_slice(pass);
        server.write_all(&auth).await.ok()?;
        server.read_exact(&mut answer).await.ok()?;
        if answer[1] != 0 {
            return None;
        }
    } else if answer[1] != 0 {
        return None;
    }
    for addr in addrs {
        let mut req = match addr.ip() {
            IpAddr::V4(a) => {
                let mut r = vec![5u8, 1, 0, 1];
                r.extend_from_slice(&a.octets());
                r
            }
            IpAddr::V6(a) => {
                let mut r = vec![5u8, 1, 0, 4];
                r.extend_from_slice(&a.octets());
                r
            }
        };
        req.extend_from_slice(&addr.port().to_be_bytes());
        if server.write_all(&req).await.is_err() {
            return None;
        }
        if read_reply(&mut server).await == Some(0) {
            return Some(server);
        }
    }
    None
}

/// Reads a SOCKS5 reply's status, whatever address form the server answered with: a tunnel is open only on `0x00`.
async fn read_reply(server: &mut TcpStream) -> Option<u8> {
    let mut head = [0u8; 4];
    server.read_exact(&mut head).await.ok()?;
    let rest = match head[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut n = [0u8; 1];
            server.read_exact(&mut n).await.ok()?;
            n[0] as usize + 2
        }
        _ => return None,
    };
    let mut tail = vec![0u8; rest];
    server.read_exact(&mut tail).await.ok()?;
    Some(head[1])
}

/// The addresses `host` may be connected to under the node's own egress rule, or `None` when the rule refuses it.
///
/// A name is resolved here and checked ([`crate::egress::lookup`]), so the address checked is the address connected
/// to: a public name that answers inside the network is refused before anything is sent. An address the client wrote
/// itself is a place addressed plainly, and goes where it says.
async fn resolve(host: &str, port: u16) -> Option<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(vec![SocketAddr::new(ip, port)]);
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match crate::egress::lookup(bare, port).await {
        Ok(addrs) => Some(addrs),
        Err(why) => {
            eprintln!("browser proxy: {host}: {why}");
            None
        }
    }
}

/// SOCKS5's answer to a CONNECT: `0x00` connected, else a general failure. BND.ADDR is all zeros, since nothing
/// downstream reads the bound address of a tunnel.
async fn reply(client: &mut TcpStream, ok: bool) -> std::io::Result<()> {
    let body: [u8; 10] = if ok { [5, 0, 0, 1, 0, 0, 0, 0, 0, 0] } else { [5, 1, 0, 1, 0, 0, 0, 0, 0, 0] };
    client.write_all(&body).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egress::tests::{point, setting};
    use std::io::{Read, Write};

    /// Asks the proxy for `host:port` and says whether it connected, by reading the SOCKS5 answer.
    fn connect_through(proxy: u16, host: &str, port: u16) -> bool {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", proxy)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(&[5, 1, 0]).unwrap();
        let mut two = [0u8; 2];
        s.read_exact(&mut two).unwrap();
        assert_eq!(two, [5, 0], "no authentication");
        let mut req = vec![5u8, 1, 0, 3, host.len() as u8];
        req.extend_from_slice(host.as_bytes());
        req.extend_from_slice(&port.to_be_bytes());
        s.write_all(&req).unwrap();
        let mut answer = [0u8; 10];
        match s.read_exact(&mut answer) {
            Ok(()) => answer[0] == 5 && answer[1] == 0,
            Err(_) => false,
        }
    }


    /// A SOCKS5 upstream that records what it was asked to connect to and tunnels there: a pinned site's connection
    /// reaches it, and the address it names is the one this proxy resolved and checked.
    fn fake_upstream(seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut head = [0u8; 2];
                if s.read_exact(&mut head).is_err() {
                    continue;
                }
                let mut methods = vec![0u8; head[1] as usize];
                let _ = s.read_exact(&mut methods);
                if s.write_all(&[5, 0]).is_err() {
                    continue;
                }
                let mut req = [0u8; 4];
                if s.read_exact(&mut req).is_err() {
                    continue;
                }
                let mut addr = [0u8; 4];
                let _ = s.read_exact(&mut addr);
                let mut p = [0u8; 2];
                let _ = s.read_exact(&mut p);
                let target = format!("{}.{}.{}.{}:{}", addr[0], addr[1], addr[2], addr[3], u16::from_be_bytes(p));
                seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(target.clone());
                let Ok(sa) = target.parse::<SocketAddr>() else { continue };
                let Ok(mut t) = std::net::TcpStream::connect(sa) else { continue };
                if s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).is_err() {
                    continue;
                }
                let (mut up, mut down) = match (s.try_clone(), t.try_clone()) {
                    (Ok(a), Ok(b)) => (a, b),
                    _ => continue,
                };
                std::thread::spawn(move || { let _ = std::io::copy(&mut down, &mut up); });
                let _ = std::io::copy(&mut s, &mut t);
            }
        });
        port
    }

    /// A pinned site leaves through its upstream, with the address this proxy resolved: the browser and the calls
    /// share one public address, so a credential the browser earned is spent by the call that sends it.
    /// An upstream's URL carries the exit's user and password. The log names the exit by its host and nothing else,
    /// whatever the URL's scheme, and an upstream that isn't a URL is not repeated at all.
    #[test]
    fn the_log_names_an_upstream_by_its_host_alone() {
        for upstream in ["socks5://owner:hunter2@exit.example:1080", "http://owner:hunter2@exit.example:8080/x?key=hunter2", "socks5h://hunter2@exit.example"] {
            assert_eq!(named(upstream), "exit.example", "{upstream}");
        }
        for upstream in ["owner:hunter2@exit.example:1080", "hunter2", ""] {
            let said = named(upstream);
            assert!(!said.contains("hunter2") && !said.contains("owner"), "{said}");
        }
    }

    #[test]
    fn a_pinned_site_leaves_through_its_upstream() {
        let _setting = setting();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let upstream = fake_upstream(seen.clone());
        // An echo the tunnel is aimed at, on an address all its own so another test's pins never reach it.
        let echo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = echo.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in echo.incoming() {
                let Ok(mut s) = s else { continue };
                let mut b = [0u8; 4];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"pong");
            }
        });
        pin_all(std::collections::BTreeMap::from([("127.0.0.1".to_string(), format!("socks5://127.0.0.1:{upstream}"))]));
        let proxy = start().expect("the proxy starts");
        assert!(connect_through(proxy, "127.0.0.1", at.port()), "the tunnel is open");
        assert_eq!(seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_slice(), [format!("{}:{}", at.ip(), at.port())]);
        pin_all(Default::default());
    }


    /// The browserless transport goes through the same local proxy when its site is pinned: a call leaves from the
    /// address the browser did, which is the whole point of the pin.
    #[test]
    fn a_pinned_calls_transport_leaves_through_the_same_upstream() {
        let _setting = setting();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let upstream = fake_upstream(seen.clone());
        // A page answering a fixed body.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in server.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
            }
        });
        pin_all(std::collections::BTreeMap::from([("127.0.0.1".to_string(), format!("socks5://127.0.0.1:{upstream}"))]));
        let proxy = crate::proxy::local_url().expect("the local proxy");
        let mut fetch = crate::replay::HttpFetch::held_to_proxy(crate::egress::Egress::Own, Some(&proxy)).expect("a transport");
        use crate::replay::Fetch as _;
        let req = crate::replay::Request { method: "GET".into(), url: format!("http://127.0.0.1:{}/x", at.port()).parse().unwrap(), exchange: 0, headers: vec![], body: None };
        let ex = fetch.fetch(&req).expect("the call");
        assert_eq!(ex.status, 200);
        assert_eq!(ex.response_body.as_deref(), Some("ok"));
        assert!(!seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty(), "the call left through the upstream");
        pin_all(Default::default());
    }

    /// A public name the resolver answers with this machine's loopback is refused before anything is sent: that is the
    /// rebinding the gap was about. A place addressed plainly is a place, and goes there.
    #[test]
    fn a_public_name_pointed_inside_never_connects() {
        let _setting = setting();
        let inside = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        inside.set_nonblocking(true).unwrap();
        let at = inside.local_addr().unwrap();
        point("rebind.example.com", vec![at]);
        let proxy = start().expect("the proxy starts");

        assert!(!connect_through(proxy, "rebind.example.com", at.port()), "a public name answering loopback is refused");
        assert!(inside.accept().is_err(), "nothing reached the address inside");

        // A place addressed plainly goes where it says, so an intranet the owner browses still works.
        let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let local_at = local.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = local.accept() {
                let mut b = [0u8; 4];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"pong");
            }
        });
        assert!(connect_through(proxy, "127.0.0.1", local_at.port()), "an address asked for plainly connects");

        // A port nothing listens on is a refusal the client is told about, not a hang.
        assert!(!connect_through(proxy, "127.0.0.1", 1), "a closed port fails the CONNECT");
    }
}
