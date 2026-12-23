//! What the feature says of itself.

use std::ffi::OsString;

use talia_app::{EnvironmentCapabilities, Registry};
use talia_pull_requests::PullRequestsFeature;

/// A client offers linking several pull requests to a thread, and acting on a
/// whole stack, only to a server that says it does them.
#[test]
fn the_feature_announces_thread_links_and_stack_actions() {
    let mut app = Registry::new();
    let environment: [(OsString, OsString); 0] = [];
    app.add(&PullRequestsFeature::new(environment));
    let announced = &app.slot::<EnvironmentCapabilities>().0;
    for name in [
        "threadPullRequests",
        "pullRequestStackActions",
        "threadPullRequestWatch",
    ] {
        assert_eq!(announced.get(name), Some(&true.into()), "{name}");
    }
    assert_eq!(announced.get("threadPullRequestLinking"), None);
}
