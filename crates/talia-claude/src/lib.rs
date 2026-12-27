//! Claude as a provider: what upstream's `ClaudeDriver.ts` and
//! `ClaudeAdapter.ts` do on top of the `claude` CLI (`talia-claude-cli`) and
//! the event translation (`talia-claude-events`).
//!
//! The server makes a [`ClaudeFactory`] from a [`Host`] and gets sessions from
//! it. `docs/design/as-built/talia-claude.md` lists what is missing.

// `AdapterError` is the size it is; every method of the interface returns it.
#![allow(clippy::result_large_err)]

/// A constant pattern, compiled once.
macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new($pattern).expect("the pattern is a constant")
        });
    };
}

mod adapter;
pub mod approvals;
mod apps;
mod captured;
pub mod catalog;
mod chrome;
pub mod compaction;
pub mod compatibility;
pub mod elicitation;
mod exit;
mod feature;
mod host;
pub mod instructions;
pub mod launch;
mod lookup;
pub mod manifest;
pub mod mcp;
pub mod models;
mod native;
pub mod old_names;
pub mod online;
pub mod policy;
pub mod prompt;
pub mod provider_catalog;
pub mod query_options;
mod session;
pub mod settings;
pub mod skills;
mod stop_workflow;
pub mod tail;
mod workflow_files;

pub use adapter::{ClaudeFactory, capabilities};
/// `McpAppSnapshot.ts`, which Codex's captures use too.
pub use apps::{Source as McpAppSource, Stored as StoredMcpApp, snapshot as snapshot_mcp_app};
pub use feature::ClaudeFeature;
pub use host::{Host, Spawners};
pub use models::ClaudeModels;
pub use native::recorded;
