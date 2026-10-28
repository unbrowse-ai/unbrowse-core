//! Whose word the node takes that a server is who it says it is.
//!
//! A root list compiled into the binary is a snapshot: when a CA is caught out, the browsers block it within hours
//! and the operating system soon after, but a binary keeps trusting it until it is rebuilt. That is how the eMudhra
//! intermediates (October 2026, keys recoverable from the certificates) stayed trusted by clients that carried their
//! own roots, while every browser had already refused them. So the node's HTTPS clients ask the operating system,
//! which carries the vendor's revocations and blocks as they ship: a CA the OS has stopped trusting, the node has
//! stopped trusting the same day.
//!
//! The Chrome-shaped transport (`http::ChromeFetch`) speaks BoringSSL, which takes a root list and no verifier, so it
//! keeps the bundled Mozilla list; that list is kept current in the lockfile.

use std::sync::Arc;

/// A TLS client configuration that verifies servers with the operating system's verifier.
pub fn os_verified() -> rustls::ClientConfig {
    use rustls_platform_verifier::BuilderVerifierExt;
    // The provider is named, not taken from the process default: the dependency tree carries more than one, and a
    // process default nobody installed would panic here.
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_platform_verifier())
        .expect("the ring provider supports the default protocol versions, and the OS verifier loads")
        .with_no_client_auth()
}

/// A blocking client builder whose TLS is checked by the operating system, and whose public names never lead inside
/// the owner's network (`egress`).
pub fn blocking() -> reqwest::blocking::ClientBuilder {
    reqwest::blocking::Client::builder()
        .use_preconfigured_tls(os_verified())
        .dns_resolver(Arc::new(crate::egress::Resolver))
        .redirect(crate::egress::reqwest_redirects())
}

/// The same, async.
pub fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .use_preconfigured_tls(os_verified())
        .dns_resolver(Arc::new(crate::egress::Resolver))
        .redirect(crate::egress::reqwest_redirects())
}

#[cfg(test)]
mod tests {
    /// The public key (SubjectPublicKeyInfo, DER) of the root the compromised eMudhra intermediates chain to. A
    /// fixture, by key and not by name: a root list the node carries must not hold this key under any certificate.
    const DISTRUSTED_KEY: &[u8] = include_bytes!("../tests/fixtures/emsign-ecc-root-ca-g3.spki.der");

    /// The SubjectPublicKeyInfo's contents, without its outer SEQUENCE header: the form webpki-roots keeps.
    fn contents(der: &[u8]) -> &[u8] {
        let len = der[1];
        &der[2 + if len & 0x80 != 0 { (len & 0x7f) as usize } else { 0 }..]
    }

    #[test]
    fn no_bundled_root_holds_a_distrusted_key() {
        let key = contents(DISTRUSTED_KEY);
        // The anchors rustls clients fall back on.
        assert!(
            webpki_roots::TLS_SERVER_ROOTS.iter().all(|a| a.subject_public_key_info.as_ref() != key),
            "webpki-roots still trusts the compromised root"
        );
        // The certificates the Chrome-shaped transport hands BoringSSL: a certificate holds its key's DER whole.
        assert!(
            webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().all(|c| !c.as_ref().windows(DISTRUSTED_KEY.len()).any(|w| w == DISTRUSTED_KEY)),
            "webpki-root-certs still trusts the compromised root"
        );
    }

    /// The test above fails on the lists from before the fix: it finds the key in the form each list keeps it.
    #[test]
    fn the_key_is_found_where_a_list_holds_it() {
        let cert = include_bytes!("../tests/fixtures/emsign-ecc-root-ca-g3.der");
        assert!(cert.windows(DISTRUSTED_KEY.len()).any(|w| w == DISTRUSTED_KEY));
        assert!(DISTRUSTED_KEY.ends_with(contents(DISTRUSTED_KEY)) && contents(DISTRUSTED_KEY).len() + 2 == DISTRUSTED_KEY.len());
    }

    #[test]
    fn the_os_verifier_builds() {
        let _ = super::os_verified();
        super::blocking().build().expect("a client");
    }
}
