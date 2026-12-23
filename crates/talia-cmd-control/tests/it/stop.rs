//! `thread.stop`.

use crate::run::{answer, decide, matches_upstream, matches_upstream_composing, plan_json};

macro_rules! cases {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream($name).await;
        }
    )*};
}

cases! {
    a_running_turn => "stop-running",
    with_a_reason => "stop-reason",
    a_run_still_starting => "stop-starting",
    a_run_whose_agent_has_not_reported => "stop-before-turn",
    a_turn_waiting_for_approval => "stop-approval",
    a_turn_waiting_for_an_answer => "stop-question",
    a_queued_message_is_held => "stop-queued",
    a_queued_message_behind_a_preparing_run => "stop-queued-preparing",
    a_queued_message_behind_a_starting_run => "stop-queued-starting",
    a_queued_message_before_the_agent_reports => "stop-queued-before-turn",
    a_thread_that_never_ran => "stop-empty-thread",
    a_second_stop => "stop-twice",
    a_dead_process => "stop-dead-session",
    background_tasks_after_the_run => "stop-background",
    a_command_left_running => "stop-background-command",
}

/// Upstream asks whether a run was already stopped with a query of its own.
macro_rules! left_stopped {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream_composing($name, &["turnItems"]).await;
        }
    )*};
}

left_stopped! {
    a_run_that_ended => "stop-finished",
    an_agent_that_cannot_stop => "stop-unsupported",
    an_agent_that_cannot_stop_holds_the_queue => "stop-unsupported-queued",
    a_native_worker_that_lost_its_item => "stop-stale-worker",
}

/// Upstream also closes the books on the tasks' reports (a `run.updated`), which
/// is the delegation crate's part. The interrupt and the effects are this one's.
async fn stops_the_turn_and(name: &str, delegated: bool) {
    let answer = answer(name);
    let plan = decide(&answer).await.outcome.expect("accepted");
    let mine = plan_json(&plan);
    let upstream = &answer["plan"];
    assert_eq!(mine["events"][0], upstream["events"][0]);
    assert_eq!(mine["events"].as_array().unwrap().len(), 1);
    assert_eq!(mine["effects"], upstream["effects"]);
    let kinds: Vec<&str> = plan.effects.iter().map(|e| e.request.kind()).collect();
    assert_eq!(kinds.contains(&"delegated-tasks.stop"), delegated);
}

#[tokio::test]
async fn delegated_tasks_are_stopped_after_the_turn() {
    stops_the_turn_and("stop-delegated", true).await;
}

#[tokio::test]
async fn delegated_tasks_may_be_kept() {
    stops_the_turn_and("stop-delegated-kept", false).await;
}
