//! Issues: reading and changing them on a tracker ([`IssueService`] over an
//! [`IssueTracker`], GitHub's being the one here) and which threads work on
//! them.

mod bindings;
mod error;
mod feature;
mod github;
mod links;
mod service;
mod tracker;

pub use bindings::{Binding, git_host_bindings};
pub use error::{IssueError, Unavailable};
pub use feature::IssuesFeature;
pub use github::github_issues;
pub use links::{IssueCommands, linked_threads};
pub use service::IssueService;
pub use tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};
