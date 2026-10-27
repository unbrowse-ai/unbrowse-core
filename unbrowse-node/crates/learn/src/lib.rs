//! Route learning: capture what the agent's browser does, find where every request value
//! comes from, and build the dependency graph that reproduces the route without recorded
//! secrets.

pub mod auth;
pub mod client;
pub mod decision;
pub mod graph;
pub mod http;
pub mod identity;
pub mod judge;
pub mod ledger;
pub mod mint;
pub mod page;
pub mod provenance;
pub mod replay;
pub mod robots;
pub mod schema;
/// Pictures of a walk, from the engine: what the browser shows while it walks.
pub use agent_browser_core::screencast;
pub mod session;
pub mod site;
pub mod snapshot;
pub mod solver;
pub mod slots;
pub mod trace;
pub mod verify;
pub mod walk;

pub use auth::{Secrets, SignedInMarker, SignInRecipe};
pub use graph::{build, Body, Class, Field, Graph, GraphError, PartTemplate, Step};
pub use client::RouteClient;
pub use identity::{at_or_under, on_site, same_site, site_of};
pub use ledger::{CommitMark, Effect, Ledger, MarkState, Retry};
pub use mint::{BrowserMint, Mint, MintError, MintedSession, SolverMint};
pub use replay::{replay_http, replay_with_auth, AuthProvider, HttpReplay, ReplayError};
pub use session::{Action, Segment, Session, SocketEvent};
pub use slots::Loc;
pub use trace::{Exchange, Input, Trace, TraceError};
