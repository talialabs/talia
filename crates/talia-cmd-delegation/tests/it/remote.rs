//! `delegated_task.remote.*`, and Stop on the parent of such tasks.

use crate::compare::{commands, stop_matches};

commands! {
    request: "remote-request",
    request_title: "remote-request-title",
    request_second: "remote-request-second",
    request_ended: "remote-request-ended",
    request_stopping: "remote-request-stopping",
    follow_up: "remote-follow-up",
    follow_up_older_run: "remote-follow-up-older-run",
    start: "remote-start",
    start_running: "remote-start-running",
    start_unknown: "remote-start-unknown",
    complete: "remote-complete",
    complete_settled_only: "remote-complete-settled-only",
    complete_parent_ended: "remote-complete-parent-ended",
    complete_failed: "remote-complete-failed",
    complete_cancelled: "remote-complete-cancelled",
    complete_interrupted: "remote-complete-interrupted",
    complete_joins_wake: "remote-complete-joins-wake",
    complete_shared: "remote-complete-shared",
    complete_question: "remote-complete-question",
    complete_unknown: "remote-complete-unknown",
    complete_local: "remote-complete-local",
    again: "remote-again",
    again_cancel: "remote-again-cancel",
    cancelled_stopped: "remote-cancelled-stopped",
    cancelled_ran_out: "remote-cancelled-ran-out",
    stop: "remote-stop",
    stop_again: "remote-stop-again",
    stop_running: "remote-stop-running",
    stopped: "remote-stopped",
    stopped_late: "remote-stopped-late",
    shared_wake_interrupted: "remote-shared-wake-interrupted",
    shared_wake_deleted: "remote-shared-wake-deleted",
    shared_wake_deleted_other_run: "remote-shared-wake-deleted-other-run",
}

#[tokio::test]
async fn parent_stopped() {
    stop_matches("stop-remote").await;
}
