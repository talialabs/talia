//! Claude as a provider: what upstream's `ClaudeDriver.ts` and
//! `ClaudeAdapter.ts` do on top of the `claude` CLI (`talia-claude-cli`) and
//! the event translation (`talia-claude-events`).
//!
//! Only the reading of the launch arguments and of the model selection exists.
//! There is no driver or session yet; `docs/design/as-built/talia-claude.md`
//! lists what is missing.

pub mod catalog;
pub mod instructions;
pub mod launch;
pub mod policy;
pub mod prompt;
pub mod query_options;
pub mod settings;
