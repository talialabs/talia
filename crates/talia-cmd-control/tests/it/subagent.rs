//! `subagent.stop`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use talia_app::Want;
use talia_kernel::{Decide, DelegationHooks, DispatchError};
use talia_model::*;

use crate::run::{answer, command_of, decide_with, matches_upstream, plan_json, services};
use crate::stored::{Stored, parse};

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

/// Stands in for the delegation crate, which also closes the books on the tasks'
/// reports while Stop is decided: it writes what upstream recorded for that.
struct Disposes(Mutex<Vec<Value>>);

#[async_trait]
impl DelegationHooks for Disposes {
    async fn child_run_ended(&self, _: &ThreadId, _: &Run) -> Result<(), DispatchError> {
        Ok(())
    }

    async fn parent_stopped(&self, cx: &mut Decide<'_>, _: &Command) -> Result<(), DispatchError> {
        for event in self.0.lock().unwrap().drain(..) {
            cx.emit(parse::<Event>(&event).draft);
        }
        Ok(())
    }
}

/// The delegation's events, then the cancelled follow-up after them.
async fn cancels_orphans(name: &str, cancelled: usize) {
    let answer = answer(name);
    let events = answer["plan"]["events"].as_array().unwrap().iter();
    let disposals = events.filter(|event| {
        event["type"] == "run.updated"
            || event["type"] == "subagent.updated" && event["payload"]["status"] == "running"
    });
    let mut services = services(&answer);
    let disposes = Disposes(Mutex::new(disposals.cloned().collect()));
    services.delegation = Want::ready(Arc::new(disposes));
    let command = command_of(&answer);
    let stored = Stored::new(&answer);
    let message = crate::message::handler(&answer);
    let decided = decide_with(&answer, command, stored, |_| {}, message, services).await;
    let plan = decided.outcome.expect("accepted");
    let plan = plan_json(&plan);
    assert_eq!(plan, answer["plan"], "{name}");
    let tasks = plan["events"].as_array().unwrap().iter();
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
