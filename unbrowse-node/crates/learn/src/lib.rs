//! Route learning: capture what the agent's browser does, find where every request value
//! comes from, and build the dependency graph that reproduces the route without recorded
//! secrets.

pub mod auth;
pub mod client;
pub mod graph;
pub mod http;
pub mod judge;
pub mod mint;
pub mod page;
pub mod provenance;
pub mod replay;
/// Pictures of a walk, from the engine: what the browser shows while it walks.
pub use agent_browser_core::screencast;
pub mod session;
pub mod site;
pub mod solver;
pub mod slots;
pub mod trace;
pub mod walk;

pub use auth::{Secrets, SignedInMarker, SignInRecipe};
pub use graph::{build, Body, Class, Field, Graph, GraphError, PartTemplate, Step};
pub use client::RouteClient;
pub use mint::{BrowserMint, Mint, MintError, MintedSession, SolverMint};
pub use replay::{replay_http, replay_with_auth, AuthProvider, HttpReplay, ReplayError};
pub use session::{Action, Segment, Session, SocketEvent};
pub use slots::Loc;
pub use trace::{Exchange, Input, Trace, TraceError};
