//! Agents that a person added, over the Agent Client Protocol: upstream's
//! `acpRegistry` driver (`packages/provider-acp-registry`), for agents started
//! by a command of their own.
//!
//! The protocol and the sessions are `talia-acp`'s. Here is what says how such
//! an agent starts, what it offers, and what the provider list shows of it.

pub mod accounts;
pub mod agents;
pub mod binaries;
pub mod catalog;
pub mod claude;
pub mod command;
pub mod configuration;
pub mod copilot;
pub mod devin;
mod failures;
pub mod feature;
pub mod fetch;
pub mod flavor;
pub mod forms;
pub mod index;
pub mod installed;
pub mod launch;
pub mod live;
pub mod packages;
pub mod refusal;
pub mod rpc;
pub mod sessions;
pub mod settings;
pub mod snapshot;
pub mod spawner;
pub mod status;
pub mod text;
mod url_auth;

pub use feature::AcpRegistryFeature;
pub use flavor::DRIVER;
