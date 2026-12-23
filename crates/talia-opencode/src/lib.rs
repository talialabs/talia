//! OpenCode as a provider: what upstream's `provider-opencode` does on top of
//! `opencode serve`, for OpenCode 1.x and, under `v2`, OpenCode 2.
//!
//! `docs/design/as-built/talia-opencode.md` lists what is missing.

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
mod catalog;
pub mod client;
mod feature;
mod go;
mod host;
pub mod ledger;
mod owner;
mod permissions;
mod process;
mod prompt;
mod server;
mod session;
mod settings;
mod status;
mod text;
mod tool_items;
mod usage;
mod v2;
mod version;

pub use adapter::{OpenCodeFactory, capabilities};
pub use feature::OpenCodeFeature;
pub use host::Host;
