//! Codex as a provider: what upstream's `CodexDriver.ts` and `CodexAdapter.ts`
//! do on top of `codex app-server` (`talia-codex-client`).
//!
//! One app-server runs per session, and a session serves every thread of its
//! instance. `events` turns what it reports into adapter events; `session`
//! asks it for things. `docs/design/as-built/talia-codex.md` lists what is
//! missing.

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
mod approvals;
mod audio;
#[cfg(test)]
mod audio_tests;
mod catalog;
mod elicitation;
mod events;
mod exec;
mod feature;
mod helper;
pub mod home;
#[cfg(test)]
mod home_tests;
mod host;
pub mod limits;
mod login;
pub mod managed;
mod old_names;
#[cfg(test)]
mod oracle_tests;
pub mod params;
mod routes;
mod session;
pub mod settings;
mod status;
mod text;

pub use adapter::{CodexFactory, capabilities};
pub use feature::CodexFeature;
pub use host::{Host, Spawn, StoppedCommands};
pub use session::initialize_params;
pub use status::plan_label;
