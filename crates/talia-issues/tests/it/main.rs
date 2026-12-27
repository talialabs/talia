//! The crate's integration tests: one binary. Answers come from a scripted
//! `gh` and a local server; nothing reaches GitHub or uses anyone's login.

#![allow(clippy::unwrap_used, reason = "test helpers")]

mod azure;
#[path = "../../../talia-pull-requests/tests/it/fake.rs"]
mod fake;
mod forgejo;
mod github_summaries;
mod gitlab;
mod hosted;
mod linked;
mod links;
mod projects;
mod replay;
mod service;
mod trackers;
