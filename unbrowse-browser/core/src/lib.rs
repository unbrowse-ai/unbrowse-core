//! agent-browser-core: the engine as a library.
//!
//! The CLI and the node share one implementation of the browser engine's
//! primitives — passive capture, session state, minting — instead of the node
//! driving a daemon over a socket. That removes the whole class of bugs a
//! process boundary brings: stale daemons, environment captured at launch,
//! sessions that survive their own relaunch.
//!
//! First slice: `capture` — the passive JSON-lines log route learning reads.

pub mod capture;
