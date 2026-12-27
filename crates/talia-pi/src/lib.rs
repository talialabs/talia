//! Pi as a provider: what upstream's `provider-pi` does on top of
//! `pi --mode rpc`.
//!
//! `docs/design/as-built/talia-pi.md` lists what is missing.

// `AdapterError` is the size it is; every method of the interface returns it.
#![allow(clippy::result_large_err)]

/// A pattern that is compiled once.
macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new($pattern).expect("the pattern is a constant")
        });
    };
}

mod adapter;
pub mod ask;
pub mod commands;
mod extension;
mod feature;
pub mod history;
mod host;
pub mod launch;
pub mod models;
pub mod rpc;
mod session;
mod settings;
mod status;
mod text;
pub mod tool_items;
mod version;

pub use adapter::{PiFactory, capabilities};
pub use feature::PiFeature;
pub use host::Host;
