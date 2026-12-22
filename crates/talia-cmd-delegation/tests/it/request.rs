//! `delegated_task.request`.

use crate::compare::command_matches;

#[tokio::test]
async fn requests_are_decided_as_upstream_does() {
    for name in [
        "request-plain",
        "request-title",
        "request-other-agent",
        "request-worktree",
        "request-long",
        "request-second",
        "request-before-turn",
        "request-finished",
        "request-stopping",
        "request-no-run",
        "request-foreign-node",
        "request-unknown-agent",
        "request-no-thread",
        "request-background-worker",
        "request-user-steered",
    ] {
        command_matches(name).await;
    }
}
