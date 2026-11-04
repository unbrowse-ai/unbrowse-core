//! Calling a route: the harness (`client`) over a Chrome-shaped transport (`http`, `tls`), where its calls may land
//! (`egress`) and read files from (`files`), a clean re-run (`replay`), what a call did to the site (`ledger`) and the
//! caller's local gate (`verify`).

pub mod client;
pub mod egress;
pub mod files;
pub mod http;
pub mod ledger;
pub mod replay;
pub mod tls;
pub mod verify;
