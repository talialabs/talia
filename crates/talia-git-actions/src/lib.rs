//! What a user does with git in the web app, beside following the branch: the
//! diff panel's `review.*` requests, and committing and pushing
//! (`git.runStackedAction`).
//!
//! The git commands are in `talia-git`; this crate is the methods, their errors
//! and which folders they may read.

mod change_request;
mod errors;
mod failed;
mod feature;
mod pull_request;
mod review;
mod stacked;
mod template;
mod thread_context;
mod words;
mod workspaces;
mod writing;

pub use feature::GitActionsFeature;
