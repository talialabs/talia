//! Issues: reading and changing them on a tracker ([`IssueService`] over an
//! [`IssueTracker`]: a git host's own, or one bound to a project in Settings),
//! those trackers' accounts ([`Connections`]) and which threads work on them.

mod azure;
mod bindings;
mod cli;
mod connections;
mod error;
mod feature;
mod forgejo;
mod github;
mod gitlab;
mod hosted;
mod http;
mod jira;
mod linear;
mod links;
mod secrets;
mod service;
mod standalone;
mod tracker;
mod tracker_store;

use std::sync::Arc;

use talia_prims::Clock;

pub use azure::azure_issues;
pub use bindings::{Binding, git_host_bindings};
pub use cli::{Call, Failure, Output, Processes, Tools};
pub use connections::{ConnectionError, Connections};
pub use error::{IssueError, Unavailable};
pub use feature::IssuesFeature;
pub use forgejo::forgejo_issues;
pub use github::github_issues;
pub use hosted::{HostSettings, hosted_trackers};
pub use http::{Http, HttpRequest, HttpResponse, Network, Unreachable};
pub use links::{IssueCommands, linked_threads};
pub use secrets::{Credential, Credentials, Token};
pub use service::IssueService;
pub use standalone::{Descriptor, Probe, Refused, StandaloneTracker};
pub use tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

/// The trackers of the git hosts that are read through their command-line
/// tools, which GitHub is not.
#[must_use]
pub fn host_trackers(tools: &Arc<dyn Tools>) -> Vec<Arc<dyn IssueTracker>> {
    vec![gitlab::gitlab_issues(Arc::clone(tools))]
}

/// Linear and Jira, in upstream's order. `linear` is where Linear's API is, if
/// not at home.
#[must_use]
pub fn standalone_trackers(
    http: &Arc<dyn Http>,
    credentials: &Credentials,
    clock: &Arc<dyn Clock>,
    linear: Option<&str>,
) -> Vec<Arc<dyn StandaloneTracker>> {
    let linear = linear.unwrap_or(linear::API_URL).to_owned();
    vec![
        Arc::new(linear::LinearTracker::new(
            Arc::clone(http),
            credentials.clone(),
            Arc::clone(clock),
            linear,
        )),
        Arc::new(jira::JiraTracker::new(
            Arc::clone(http),
            credentials.clone(),
            Arc::clone(clock),
        )),
    ]
}
