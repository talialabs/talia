//! Pull requests on GitHub: the login and the requests ([`github`]), which
//! pull request belongs to a branch or a thread, reading and acting on one.

mod act;
mod activity;
mod around;
mod branch;
mod breakdown;
mod check_logs;
mod checks;
mod clone;
mod contents;
mod detail;
mod diff;
mod discovery;
mod feature;
pub mod github;
mod http;
mod linked;
mod links;
mod list;
mod live;
mod merge_message;
mod options;
mod remote;
mod repository;
mod routing;
mod scope;
mod settlement;
mod stats;
mod summary;
mod talk;
mod viewed;
mod watch;

pub use activity::reactions;
pub use branch::BranchLookup;
pub use clone::Repositories;
pub use discovery::Discovery;
pub use feature::{GitHubClient, PullRequestsFeature};
pub use linked::linked_threads;
pub use links::PullRequestCommands;
pub use list::Listing;
pub use repository::Locator;
pub use settlement::Settlement;
pub use summary::{ReadFailure, Reason, Summaries};
pub use watch::{Fingerprint, WatchHost, WatchedThreads, Watcher};
