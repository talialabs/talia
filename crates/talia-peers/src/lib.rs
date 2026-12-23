//! Links between environments, in both directions. A link belongs to the
//! environment that made it: it signed in to the other one's `/mcp` with a
//! pairing code from there, and keeps the token. The other one knows it as a
//! session among its clients and decides what it may do.
//! Upstream: `apps/server/src/peer/`, `auth/McpOAuth.ts`, `auth/mcpOAuthHttp.ts`.
//!
//! No token and no pairing code goes into a log line, an error or an answer,
//! except where the answer is for the code or the token.

mod accept;
mod calls;
mod feature;
mod links;
mod proxy;
mod requests;
mod tasks;
mod threads;
mod transport;

pub use feature::PeersFeature;
pub use links::{Failure, PeerLinks, Resolved, There};
pub use tasks::{TaskServices, Tasks};
