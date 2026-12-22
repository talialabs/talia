//! `subagent.stop`.

use crate::run::{answer, decide, matches_upstream, plan_json};

macro_rules! cases {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream($name).await;
        }
    )*};
}

cases! {
    a_subagent_claude_started => "subagent-stop",
    one_that_has_ended => "subagent-stop-ended",
    one_that_is_not_there => "subagent-stop-unknown",
    one_of_another_run => "subagent-stop-other-run",
    one_claude_cannot_name => "subagent-stop-without-task-id",
    a_thread_that_never_ran => "subagent-stop-no-thread",
    a_task_nothing_runs_any_more => "subagent-stop-own-orphan",
    an_ended_task_is_written_again => "subagent-stop-own-ended",
    a_task_that_works_is_left_to_its_thread => "subagent-stop-own-working",
}

/// Upstream also closes the books on the tasks' reports, which is the delegation
/// crate's part. The rest, with the cancelled follow-up, is this one's.
async fn cancels_orphans(name: &str, cancelled: usize) {
    let mut answer = answer(name);
    let events = answer["plan"]["events"].as_array_mut().unwrap();
    events.retain(|event| {
        event["type"] != "subagent.updated" || event["payload"]["status"] != "running"
    });
    let decided = decide(&answer).await;
    let plan = decided.outcome.expect("accepted");
    assert_eq!(plan_json(&plan), answer["plan"], "{name}");
    let tasks = plan_json(&plan);
    let tasks = tasks["events"].as_array().unwrap().iter();
    let tasks = tasks.filter(|event| event["payload"]["status"] == "cancelled");
    assert_eq!(tasks.count(), cancelled, "{name}");
}

macro_rules! orphans {
    ($($test:ident => $name:literal, $cancelled:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            cancels_orphans($name, $cancelled).await;
        }
    )*};
}

orphans! {
    stop_holding_the_queue_cancels_it => "orphan-interrupt-held", 1,
    a_plain_interrupt_leaves_it => "orphan-interrupt", 0,
    one_the_child_works_on_is_left => "orphan-interrupt-working", 0,
    one_whose_child_moved_is_left => "orphan-interrupt-moved", 0,
    stop_of_the_thread_cancels_it => "orphan-stop", 1,
    also_when_tasks_are_kept => "orphan-stop-kept", 1,
    also_after_the_turn => "orphan-stop-after-the-turn", 1,
}
