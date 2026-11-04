//! Route learning: capture what the agent's browser does, find where every request value
//! comes from, and build the dependency graph that reproduces the route without recorded
//! secrets.

mod capture;
mod values;
mod route;
mod call;
mod door;

// Each stage's modules, at the crate's root as before: `unbrowse_learn::trace`, `unbrowse_learn::http`, ….
pub use capture::{mint, session, snapshot, upload, walk};
pub use values::{fresh, identity, provenance, slots, trace};
pub use route::{answer, fields, goal, graph, judge, page, schema, shown};
pub use call::{client, egress, files, http, ledger, replay, tls, verify};
pub use door::{decision, robots, site, solver};

/// Pictures of a walk, from the engine: what the browser shows while it walks.
pub use agent_browser_core::screencast;
/// The engine's DevTools line: the owner's hands on a browsing page go over it (the node's `hands`).
pub use agent_browser_core::cdp;

pub use graph::{build, Body, Class, Field, Graph, GraphError, PartTemplate, Step};
pub use client::RouteClient;
pub use identity::{at_or_under, on_site, same_site, site_of};
pub use ledger::{CommitMark, Effect, Ledger, MarkState, Retry};
pub use mint::{BrowserMint, Mint, MintError, MintedSession, SolverMint};
pub use replay::{replay_http, HttpReplay, ReplayError};
pub use session::{Action, Segment, Session, SocketEvent};
pub use slots::Loc;
pub use trace::{Exchange, Input, Trace, TraceError};
