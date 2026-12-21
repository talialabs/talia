//! `thread.background-work.settle` and `thread.interrupt.unresponsive`.

use crate::run::{matches_upstream, matches_upstream_composing};

macro_rules! cases {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream($name).await;
        }
    )*};
}

cases! {
    a_run_the_agent_did_not_end => "settle-running",
    a_forced_stop_gives_its_reason => "settle-reason",
    a_pending_approval_is_closed => "settle-approval",
    half_written_text_stops_streaming => "settle-streaming",
    without_a_stop_there_is_no_reason => "settle-without-stop",
    a_run_the_agent_did_end => "settle-interrupted",
    a_finished_run => "settle-finished",
    work_left_in_the_background => "settle-background",
    a_newer_run_is_left_alone => "settle-newer-run",
    an_unknown_turn => "settle-unknown-turn",
    a_running_native_worker => "settle-native-child",
    a_stopped_worker => "settle-subagent",
    a_worker_that_finished_as_it_was_stopped => "settle-subagent-completed",
    a_worker_started_after_the_stop => "settle-subagent-started-after",
    a_worker_that_had_ended => "settle-subagent-ended",
}

/// Upstream asks for the turn with a query of its own.
macro_rules! unresponsive {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream_composing($name, &["providerTurns"]).await;
        }
    )*};
}

unresponsive! {
    a_silent_agent_offers_force_stop => "unresponsive-running",
    it_is_offered_once => "unresponsive-twice",
    a_late_stop_needs_no_force => "unresponsive-settled",
    nobody_asked_to_stop => "unresponsive-without-stop",
    an_unresponsive_unknown_turn => "unresponsive-unknown-turn",
}
