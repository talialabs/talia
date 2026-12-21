//! `run.interrupt`.

use talia_kernel::EffectRequest;
use talia_model::*;

use crate::run::{answer, command_of, decide_command, matches_upstream};
use crate::stored::Stored;

macro_rules! cases {
    ($($test:ident => $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            matches_upstream($name).await;
        }
    )*};
}

cases! {
    a_running_turn => "interrupt-running",
    with_a_reason => "interrupt-reason",
    a_run_still_starting => "interrupt-starting",
    a_run_still_starting_with_a_reason => "interrupt-starting-reason",
    a_run_whose_agent_has_not_reported => "interrupt-before-turn",
    a_run_preparing_its_worktree => "interrupt-preparing",
    a_turn_waiting_for_approval => "interrupt-approval",
    a_turn_waiting_for_an_answer => "interrupt-question",
    a_second_stop => "interrupt-twice",
    a_run_that_ended => "interrupt-finished",
    a_run_that_does_not_exist => "interrupt-missing-run",
    an_agent_that_cannot_stop => "interrupt-unsupported",
    a_dead_process => "interrupt-dead-session",
    a_dead_process_with_a_question => "interrupt-dead-session-question",
    background_tasks_after_the_run => "interrupt-background",
    background_tasks_of_a_dead_process => "interrupt-background-dead-session",
    a_command_left_running => "interrupt-background-command",
    stop_holds_the_queue => "interrupt-hold-queue",
    interrupt_keeps_the_queue => "interrupt-keep-queue",
    stop_while_starting_holds_the_queue => "interrupt-hold-starting",
}

/// A server caller that picked a run which ended meanwhile has nothing to stop.
/// The public schema drops the flag, so no answer of upstream's covers this.
#[tokio::test]
async fn a_forced_stop_of_an_ended_run_plans_nothing() {
    let answer = answer("interrupt-finished");
    let Command::Client(client) = command_of(&answer) else {
        unreachable!()
    };
    let ClientCommand::RunInterrupt(interrupt) = *client else {
        unreachable!()
    };
    let command = Command::InterruptEvenIfSettled(Box::new(interrupt));
    let decided = decide_command(&answer, command, Stored::new(&answer), |_| {}).await;
    let plan = decided.outcome.expect("accepted");
    assert!(plan.events.is_empty() && plan.effects.is_empty());
}

/// The effect the session crate runs: upstream's name and payload.
#[tokio::test]
async fn the_stop_effect_names_the_turn() {
    let answer = answer("interrupt-running");
    let decided = crate::run::decide(&answer).await;
    let plan = decided.outcome.expect("accepted");
    let [effect] = plan.effects.as_slice() else {
        panic!("{:?}", plan.effects);
    };
    assert_eq!(effect.request.kind(), "provider-turn.interrupt");
    assert!(matches!(
        effect.request,
        EffectRequest::TurnInterrupt { subagent: None, .. }
    ));
}
