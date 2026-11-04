//! What the node does on a site's pages in its browser: drives one by hand for an agent (`browse`), hands one to the
//! owner (`hands`), pictures a walk (`frames`), answers a passkey prompt (`passkey`), and brings in a site's session
//! (`import`) or an app's logins (`applinks`). Which browser that is lives in `browsers`.

pub(crate) mod applinks;
pub(crate) mod browse;
pub(crate) mod frames;
pub(crate) mod hands;
pub(crate) mod import;
pub(crate) mod passkey;
