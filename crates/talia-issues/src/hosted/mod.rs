//! The issues of projects on the two hosts that are asked over their own REST
//! APIs with a bearer token: `GitCafe` and TanStack Source.

mod api;
mod gitcafe;
mod listing;
mod login;
mod tanstack;

use std::sync::Arc;

use serde_json::{Map, Value};
use talia_prims::Clock;

pub use login::HostSettings;

use crate::cli::Tools;
use crate::http::Http;
use crate::tracker::IssueTracker;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Forge {
    GitCafe,
    TanStackSource,
}

impl Forge {
    fn kind(self) -> &'static str {
        match self {
            Self::GitCafe => "gitcafe",
            Self::TanStackSource => "tanstack-source",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::GitCafe => "GitCafe",
            Self::TanStackSource => "TanStack Source",
        }
    }

    /// The only hosts its token is sent to.
    fn hosts(self) -> &'static [&'static str] {
        match self {
            Self::GitCafe => &["git.cafe", "staging.git.cafe"],
            Self::TanStackSource => &["source.tanstack.com"],
        }
    }

    /// The host of its own that `host` names.
    fn host(self, host: &str) -> Option<&'static str> {
        let host = talia_prims::js::trim(host).to_lowercase();
        self.hosts().iter().copied().find(|own| *own == host)
    }
}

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
    let logins = login::Logins::new(tools, settings, clock, cwd);
    let api = Arc::new(api::Api { http, logins });
    vec![
        Arc::new(gitcafe::GitCafe(Arc::clone(&api))),
        Arc::new(tanstack::TanStack(api)),
    ]
}
