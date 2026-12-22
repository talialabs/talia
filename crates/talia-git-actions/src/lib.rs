//! What a user does with git in the web app, beside following the branch: the
//! diff panel's `review.*` requests.
//!
//! The git commands are in `talia-git`; this crate is the methods, their errors
//! and which folders they may read.

mod errors;
mod feature;
mod review;
mod workspaces;

pub use feature::GitActionsFeature;
