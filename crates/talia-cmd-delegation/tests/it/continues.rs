//! The server goes on with a turn that its stop cut off (`talia-recovery`), and the
//! parent of a delegated task hears of the end once.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use talia_kernel::EffectHandler;
use talia_model::{Event, RecordField};

use crate::compare::{continuation_matches, pending};
use crate::world::{World, answer};

macro_rules! continued {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            continuation_matches($case).await;
        }
    )*};
}

continued! {
    parent: "continue-parent",
    child: "continue-child",
    background: "continue-background",
    turn_and_background: "continue-turn-and-background",
    again: "continue-again",
    looping: "continue-loop",
    child_looping: "continue-child-loop",
    overtaken: "continue-overtaken",
    stopped_child: "continue-stopped-child",
    one_of_three: "continue-one-of-three",
}

/// The events that follow when the thread came from another server.
async fn imported(case: &str, native_session: bool) -> Vec<String> {
    let answer = answer(case);
    let world = World::of(&answer).await;
    let shared = &world.shared;
    shared.thread.store(true, Ordering::Relaxed);
    let ordering = Ordering::Relaxed;
    shared.native_session.store(native_session, ordering);
    let effect = pending(&answer, "provider-runtime.continue");
    let from = world.last_sequence().await;
    let carry_on = &world.services.carry_on;
    let done = carry_on.execute(&effect, false, Default::default()).await;
    done.unwrap();
    let events = world.events_after(from).await;
    let kind = |event: &serde_json::Value| event["event_type"].as_str().unwrap().to_owned();
    events.iter().map(kind).collect()
}

/// A child's agent dies while a continuation loads, with work in its roster:
/// the task does not fail while the next try is being decided, also though the
/// emptied roster arrives with the end of the run.
#[tokio::test]
async fn a_child_that_tries_again_is_not_reported_as_failed() {
    let answer = answer("continue-child");
    let world = World::of(&answer).await;
    let effect = pending(&answer, "provider-runtime.continue");
    let child = effect.thread_id.clone();
    let carry_on = &world.services.carry_on;
    let done = carry_on.execute(&effect, false, Default::default()).await;
    done.unwrap();
    world.start_engine().await;

    let reads = world.services.own.reads.get();
    let fields = [RecordField::Runs, RecordField::ProviderThreads];
    let records = reads.thread_records(&child, &fields, Default::default());
    let records = records.await.unwrap();
    let run = records.runs.last().unwrap();
    assert!(run.restart_continuation_of_run_id.is_some());
    let mut run = serde_json::to_value(run).unwrap();
    let mut agent = serde_json::to_value(&records.provider_threads[0]).unwrap();
    let event = |id: &str, kind: &str, payload: &Value| -> Event {
        let event = json!({
            "id": id, "type": kind, "threadId": child, "payload": payload,
            "occurredAt": answer["now"],
        });
        serde_json::from_value(event).unwrap()
    };
    // The agent keeps work going for the turn.
    agent["pendingBackgroundTasks"] = json!([{ "kind": "subagent", "taskId": "work" }]);
    let held = event("event:held", "provider-thread.updated", &agent);
    world.store(vec![held]).await;
    world.quiet().await;

    // It dies. The next try waits for the lock of the child.
    let dispatcher = world.services.dispatcher.get();
    let lock = dispatcher.lock_thread(&child).await;
    run["status"] = json!("failed");
    run["completedAt"] = answer["now"].clone();
    agent["pendingBackgroundTasks"] = json!([]);
    let ended = event("event:failed", "run.updated", &run);
    let emptied = event("event:emptied", "provider-thread.updated", &agent);
    world.store(vec![ended, emptied]).await;
    world.quiet().await;
    let task = "SELECT payload_json FROM orchestration_v2_projection_subagents";
    let status = async || {
        let row = world.rows(task).await.remove(0);
        let task: Value = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
        task["status"].as_str().unwrap().to_owned()
    };
    assert_eq!(status().await, "running");
    drop(lock);
    world.quiet().await;
    assert_eq!(status().await, "running");
}

/// The other server may still run the turn.
#[tokio::test]
async fn a_turn_of_the_server_that_was_imported_from_is_left_to_it() {
    assert_eq!(
        imported("continue-parent", true).await,
        Vec::<String>::new()
    );
}

/// This server has given the thread an agent session of its own since.
#[tokio::test]
async fn an_imported_thread_with_its_own_session_goes_on() {
    let events = imported("continue-parent", false).await;
    assert!(events.contains(&"run.created".to_owned()), "{events:?}");
}
