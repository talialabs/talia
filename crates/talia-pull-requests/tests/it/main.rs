//! The crate's integration tests: one binary. Answers come from a scripted
//! `gh` and a local server; nothing reaches GitHub or uses anyone's login.

#![allow(clippy::unwrap_used, reason = "test helpers")]

mod act;
mod activity;
mod agent_env;
mod answers;
mod around;
mod azure;
mod bitbucket;
mod branch;
mod claim;
mod clone;
mod commands;
mod detail;
mod diff;
mod discovery;
mod fake;
mod feature;
mod forgejo;
mod gitcafe;
mod gitcafe_branch;
mod gitcafe_editing;
mod gitcafe_logs;
mod gitcafe_write;
mod github;
mod gitlab;
mod gitlab_act;
mod gitlab_checks;
mod link_subjects;
mod linked;
mod links;
mod list;
mod logins;
mod lookup;
mod origin;
mod parts;
mod publish;
mod publish_azure;
mod publish_gitcafe;
mod publish_origin;
mod rebase;
mod redirects;
mod refresh;
mod required;
mod settlement;
mod side_by_side;
mod signin;
mod stack;
mod stats;
mod summary;
mod sync;
mod talk;
mod tanstack;
mod ticks;
mod viewed;
pub mod watch;
