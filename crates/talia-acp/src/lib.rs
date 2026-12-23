//! The Agent Client Protocol: agents that are started as a process and speak
//! JSON-RPC over its standard streams.
//!
//! [`wire`] is the connection, [`runtime`] one session with an agent,
//! [`model`] what its updates mean, and [`session`] the adapter that turns
//! them into a thread's records. What is special about one agent is a
//! [`flavor::Flavor`].

// `AdapterError` is the size it is; every method of the interface returns it.
#![allow(clippy::result_large_err)]

pub mod activity;
mod chunks;
pub mod diff;
pub mod error;
pub mod flavor;
pub mod form;
pub mod grep;
pub mod item;
pub mod js;
pub mod mcp;
pub mod model;
pub mod native;
mod opening;
pub mod permission;
pub mod policy;
pub mod prompt;
pub mod runtime;
mod servers;
pub use servers::remember_program;
pub mod session;
pub mod terminals;
#[cfg(feature = "testing")]
pub mod testing;
pub mod update;
mod v2;
pub mod wire;
