//! The node's peer network. Nodes find each other and each site's listings through a Kademlia table keyed by site,
//! so no node holds the whole map: a node stores what it holds and what it uses, and asks the table for the rest.
//!
//! - `site`: the key a site is found under, its registrable domain.
//! - `position`: where a node sits in the table, fixed by its identity so it can't aim at a site's key.
//! - `admission`: which peers enter the routing table and whose provider records are kept.
//! - `reach`: which of a node's addresses another machine could dial, and so are published.
//! - `node`: the running swarm and the handle the node uses: provide a site, find a site's listings.

pub mod admission;
pub mod node;
pub mod position;
pub mod reach;
pub mod site;

pub use admission::{admit, Claim, Identity, Refusal, Registry, Rules};
pub use libp2p::identity::Keypair;
pub use libp2p::multiaddr::Protocol;
pub use libp2p::{Multiaddr, PeerId};
pub use node::{Config, Found, Listing, Listings, Net, Serve, Standing, KAD_PROTOCOL};
pub use position::{grind, placed, position, target};
pub use reach::{dialable, listen_all, published};
pub use site::{site_key, site_of};
