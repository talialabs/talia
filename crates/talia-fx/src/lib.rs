//! Threads with fx: the `fx` CLI spoken to over the Agent Client Protocol
//! (`packages/provider-fx`).
//!
//! fx is not asked for anything that would open a session outside of a thread:
//! it saves every session and has no way to delete one. So the provider list
//! is built from `fx status` and `fx models`, the skills of a folder are read
//! from disk, and fx writes no texts for the app.

pub mod feature;
pub mod flavor;
pub mod models;
pub mod settings;
pub mod skills;
pub mod status;
pub mod subagents;

pub use feature::FxFeature;

/// The driver's name in settings and on the wire.
pub const DRIVER: &str = "fx";
