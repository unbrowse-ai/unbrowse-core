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

use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// How long the proxy waits for a client that connected and says nothing, and for a target to accept.
const HELLO: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(10);

/// The proxy's port for this process, started on first ask. `None` when it couldn't start, and then the browser is
/// launched without it, as before.
static SOCKS: OnceLock<Option<u16>> = OnceLock::new();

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
    let mut target = None;
    for addr in addrs {
        if let Ok(Ok(t)) = tokio::time::timeout(CONNECT, TcpStream::connect(addr)).await {
            target = Some(t);
            break;
        }
    }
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
