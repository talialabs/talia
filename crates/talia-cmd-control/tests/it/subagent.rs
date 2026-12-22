//! `subagent.stop`.

use crate::run::matches_upstream;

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
