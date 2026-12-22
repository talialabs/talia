//! What a user does with git in the web app, beside following the branch: the
//! diff panel's `review.*` requests, and committing and pushing
//! (`git.runStackedAction`), and opening a pull request as a thread
//! (`git.resolvePullRequest`, `git.preparePullRequestThread`).
//!
//! The git commands are in `talia-git`; this crate is the methods, their errors
//! and which folders they may read.

mod agent;
mod change_request;
mod checkout;
mod errors;
mod failed;
mod feature;
mod prepare;
mod pull_request;
mod review;
mod stacked;
mod template;
mod thread_context;
mod words;
mod workspaces;
mod writing;

pub use feature::GitActionsFeature;
