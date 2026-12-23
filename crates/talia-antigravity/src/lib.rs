//! The adapter for Google's Antigravity (`agy acp`): what is special about it,
//! on top of `talia-acp`.

pub mod at_work;
pub mod authorization;
pub mod beside;
mod bounds;
pub mod catalog;
pub mod child_work;
pub mod edit;
mod feature;
pub mod files;
pub mod flavor;
pub mod launch;
pub mod links;
pub mod managed;
mod native_work;
pub mod normalize;
pub mod on_path;
pub mod outcome;
pub mod probe;
mod profile_mcp;
pub mod prompt;
pub mod questions;
mod records;
pub mod session_files;
mod skills;
pub mod spawner;
pub mod status;
pub mod steer;
pub mod storage;
pub mod subagents;
pub mod text;
pub mod transcript;
mod usage;
mod usage_limits;
mod usage_probe;
pub mod version;

pub use feature::AntigravityFeature;
