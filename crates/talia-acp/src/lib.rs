//! The Agent Client Protocol: agents that are started as a process and speak
//! JSON-RPC over its standard streams.
//!
//! [`wire`] is the connection, [`runtime`] one session with an agent,
//! [`model`] what its updates mean, and [`session`] the adapter that turns
//! them into a thread's records. What is special about one agent is a
//! [`flavor::Flavor`].

pub mod activity;
pub mod js;
pub mod error;
pub mod mcp;
pub mod model;
pub mod policy;
pub mod runtime;
pub mod update;
pub mod wire;
