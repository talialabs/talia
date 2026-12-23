//! Threads with Kiro: the Kiro CLI, `kiro-cli`, spoken to over the Agent
//! Client Protocol (`packages/provider-kiro`).
//!
//! What an instance's entry in the provider list learns, the id behind "Kiro
//! default", is what its sessions select.

pub mod feature;
pub mod flavor;
pub mod models;
mod notes;
pub mod settings;
pub mod status;

pub use feature::KiroFeature;

/// The driver's name in settings and on the wire.
pub const DRIVER: &str = "kiro";
