//! The issues of projects on the two hosts that are asked over their own REST
//! APIs with a bearer token: `GitCafe` and TanStack Source.

mod gitcafe;
mod listing;
mod tanstack;

use std::sync::Arc;

use serde_json::{Map, Value};
use talia_prims::Clock;
use talia_pull_requests::{Api, Forge, Logins};

pub use talia_pull_requests::LoginSettings as HostSettings;

use crate::cli::Tools;
use crate::http::Http;
use crate::tracker::IssueTracker;

fn entries<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// The trackers of `GitCafe` and TanStack Source. Their CLIs are run in `cwd`,
/// the server's folder.
#[must_use]
pub fn hosted_trackers(
    http: Arc<dyn Http>,
    tools: Arc<dyn Tools>,
    settings: Arc<dyn HostSettings>,
    clock: Arc<dyn Clock>,
    cwd: String,
) -> Vec<Arc<dyn IssueTracker>> {
    let logins = Logins::new(tools, settings, clock, cwd);
    let api = Arc::new(Api { http, logins });
    vec![
        Arc::new(gitcafe::GitCafe(Arc::clone(&api))),
        Arc::new(tanstack::TanStack(api)),
    ]
}
