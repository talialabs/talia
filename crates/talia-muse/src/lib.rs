//! Muse Code as a provider: what upstream's `provider-muse` does on top of
//! `muse serve`, which speaks JSON-RPC 2.0 over its pipes (the Muse Session
//! Protocol). Upstream drives it with `@muse-code/sdk`; [`msp`] is that client.
//!
//! `docs/design/as-built/talia-muse.md` lists what is missing.

// `AdapterError` is the size it is; every method of the interface returns it.
#![allow(clippy::result_large_err)]

mod adapter;
pub mod catalog;
mod feature;
mod host;
pub mod msp;
pub mod presentation;
pub mod protocol;
pub mod serve;
mod session;
mod settings;
mod status;
mod text;
mod usage;

pub use adapter::{MuseFactory, capabilities};
pub use feature::MuseFeature;
pub use host::Host;
pub use session::{is_usage_limit, reset_at};
pub use status::parse_version;
pub use usage::limits;
