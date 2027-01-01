//! What no recorded case shows.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::SettingsReader;
use talia_kernel::testing::id;
use talia_model::*;

use crate::compare::{apply_until_own, replay};
use crate::world::{THREAD, World, answer, stored_event};

const RUN_1: &str = "run:thread:thread%3Aqueue:ordinal:1";
const RUN_2: &str = "run:thread:thread%3Aqueue:ordinal:2";

/// The states of the runs a write updates.
fn runs(write: &Value) -> Vec<(String, String)> {
    let events = write["events"].as_array().unwrap().iter();
    let runs = events.filter(|event| event["type"] == "run.updated");
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    runs.map(|run| (text(&run["payload"]["id"]), text(&run["payload"]["status"])))
        .collect()
}

fn starts(run: &str) -> Vec<(String, String)> {
    vec![(run.to_owned(), "starting".to_owned())]
}

/// The first run's end, as it is before its checkpoint is stored.
fn ended_without_checkpoint(answer: &Value) -> StoredEvent {
    let rows = answer["events"].as_array().unwrap();
    let row = rows.iter().find(|row| row["event_type"] == "run.updated");
    let mut event = stored_event(row.unwrap());
    let EventBody::RunUpdated(run) = &mut event.event.draft.body else {
        panic!("no run")
    };
    run.checkpoint_id = None;
    event
}

#[tokio::test]
async fn the_queue_goes_on_when_the_checkpoint_cannot_be_captured() {
    let answer = answer("completed");
    let world = World::of(&answer);
    world.log.stored.forget_recorded();
    let event = ended_without_checkpoint(&answer);
    world.reactor.handle(&event).await.unwrap();
    // The update is repeated, and still one waits.
    world.reactor.handle(&event).await.unwrap();
    assert!(
        world.writes().is_empty(),
        "started before the capture ended"
    );

    let capture = format!("effect:checkpoint.capture:{RUN_1}");
    world.log.settle(&capture, "failed");
    assert_eq!(runs(&world.log.next_write().await), starts(RUN_2));
    assert_eq!(world.writes().len(), 1);
}

/// The capture settles while the server stops; the log may be closed already.
#[tokio::test]
async fn a_stop_ends_the_wait_for_a_checkpoint() {
    let answer = answer("completed");
    let world = World::of(&answer);
    world.log.stored.forget_recorded();
    let event = ended_without_checkpoint(&answer);
    world.reactor.handle(&event).await.unwrap();

    world.stop().await;
    let capture = format!("effect:checkpoint.capture:{RUN_1}");
    world.log.settle(&capture, "failed");
    tokio::task::yield_now().await;
    assert!(world.writes().is_empty(), "the queue moved after the stop");
}

/// `completed`, where the queued run is on another provider thread than the
/// active one and a rewind of the thread has not finished.
#[tokio::test]
async fn a_run_waits_for_a_rewind_of_the_conversation_it_leaves() {
    let answer = answer("fresh-context");
    let world = World::of(&answer);
    let stored = &world.log.stored;
    stored.forget_recorded();
    stored.change(THREAD, |thread| {
        thread["thread"]["rollbackRequestId"] = json!("command:rewind");
    });
    stored.effects.lock().unwrap().push(json!({
        "effect_id": "effect:command:rewind:rollback",
        "command_id": "command:rewind",
        "status": "running",
    }));
    let thread_id: ThreadId = id(THREAD);
    replay(&answer, &world).await;
    assert!(world.writes().is_empty(), "started during the rewind");
    let waits = world.queue.start_after_rewind(&thread_id);
    assert_eq!(waits, Some(id(RUN_2)));

    world
        .log
        .settle("effect:command:rewind:rollback", "succeeded");
    assert_eq!(runs(&world.log.next_write().await), starts(RUN_2));
    assert_eq!(world.queue.start_after_rewind(&thread_id), None);
}

/// The rewind ends while the wait for it cannot read the database: the start
/// looks for itself, so the message does not stay where it is.
#[tokio::test]
async fn a_run_starts_when_the_wait_for_a_rewind_keeps_failing() {
    let answer = answer("fresh-context");
    let world = World::of(&answer);
    let stored = &world.log.stored;
    stored.forget_recorded();
    stored.change(THREAD, |thread| {
        thread["thread"]["rollbackRequestId"] = json!("command:rewind");
    });
    stored.effects.lock().unwrap().push(json!({
        "effect_id": "effect:command:rewind:rollback",
        "command_id": "command:rewind",
        "status": "running",
    }));
    // The first try and the three after it.
    world.log.unreadable.store(4, Ordering::Relaxed);
    replay(&answer, &world).await;
    assert!(world.writes().is_empty(), "started during the rewind");
    world
        .log
        .settle("effect:command:rewind:rollback", "succeeded");
    let write = world.log.next_write();
    tokio::pin!(write);
    let written = loop {
        tokio::select! {
            biased;
            written = &mut write => break written,
            () = tokio::task::yield_now() => {
                world.clock.advance(Duration::from_millis(100)).await;
            }
        }
    };
    assert_eq!(runs(&written), starts(RUN_2));
    assert_eq!(world.log.unreadable.load(Ordering::Relaxed), 0);
}

struct Off;

impl SettingsReader for Off {
    fn current(&self) -> Arc<ServerSettings> {
        let settings = json!({ "providerInstances": {
            "claudeAgent": { "driver": "claudeAgent", "enabled": false },
        } });
        Arc::new(serde_json::from_value(settings).unwrap())
    }
}

#[tokio::test]
async fn a_disabled_agent_holds_the_queue() {
    let answer = answer("completed-two");
    let world = World::with(&answer, Some(Arc::new(Off)));
    replay(&answer, &world).await;
    let [write] = &world.writes()[..] else {
        panic!("{:#?}", world.writes())
    };
    let events = write["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    for event in events {
        assert_eq!(event["payload"]["queueHeld"], true);
        assert_eq!(event["payload"]["status"], "queued");
    }
}

#[tokio::test]
async fn nothing_starts_while_a_run_is_active_or_the_thread_is_archived() {
    let answer = answer("completed");
    for (at, value) in [("runs", "running"), ("thread", "1970-01-01T00:00:02.000Z")] {
        let world = World::of(&answer);
        world.log.stored.forget_recorded();
        world.log.stored.change(THREAD, |thread| match at {
            "runs" => thread["runs"][0]["status"] = json!(value),
            _ => thread["thread"]["archivedAt"] = json!(value),
        });
        let lock = world.dispatcher.lock_thread(&id(THREAD)).await;
        assert!(!world.queue.start_next(&lock).await.unwrap(), "{at}");
        assert!(world.writes().is_empty(), "{at}");
    }
}

/// The commands of the messages that were sent again.
fn sent_again(world: &World) -> Vec<String> {
    let writes = world.writes();
    let commands = writes
        .iter()
        .filter_map(|write| write["commandId"].as_str());
    commands.map(str::to_owned).collect()
}

fn again(message: u32) -> String {
    format!("command:unread-steer:{RUN_1}:message:{message}")
}

#[tokio::test]
async fn a_message_that_cannot_be_sent_again_does_not_hold_up_the_next() {
    let answer = answer("unread-in-order");
    let world = World::of(&answer);
    world.log.stored.forget_recorded();
    world.log.broken.lock().unwrap().push(again(2));
    replay(&answer, &world).await;
    assert_eq!(sent_again(&world), [again(4)]);
}

/// A retry that joined a turn and was not read stays a retry when it is sent
/// again, on the message and on its card.
#[tokio::test]
async fn a_retry_that_was_not_read_stays_one() {
    let answer = answer("unread");
    let world = World::of(&answer);
    let stored = &world.log.stored;
    stored.forget_recorded();
    stored.change(THREAD, |thread| {
        for (list, key) in [("messages", "id"), ("turnItems", "messageId")] {
            let rows = thread[list].as_array_mut().unwrap();
            let row = rows.iter_mut().find(|row| row[key] == "message:2");
            row.unwrap()["retryOfRunId"] = json!(RUN_1);
        }
    });
    replay(&answer, &world).await;
    assert_eq!(sent_again(&world), [again(2)]);
    let writes = world.writes();
    let sent = writes.iter().find(|write| write["commandId"] == again(2));
    let events = sent.unwrap()["events"].as_array().unwrap().iter();
    let marked: Vec<&str> = events
        .filter(|event| event["payload"]["retryOfRunId"] == RUN_1)
        .filter_map(|event| event["type"].as_str())
        .collect();
    assert_eq!(marked, ["message.updated", "turn-item.updated"]);
}

/// The server stopped after the turn ended and before the queue reacted.
#[tokio::test]
async fn the_start_of_the_server_finds_unread_messages() {
    let answer = answer("unread-in-order");
    let world = World::of(&answer);
    world.start().await;
    assert!(world.writes().is_empty(), "there is nothing to send");

    world.log.stored.forget_recorded();
    apply_until_own(&answer, &world);
    *world.log.stored.unread.lock().unwrap() = vec![id("thread:gone"), id(THREAD)];
    world.start().await;
    assert_eq!(sent_again(&world), [again(2), again(4)]);
    // Sending a message again lets the queue go on.
    let writes = world.writes();
    let start = writes.iter().find(|write| write.get("commandId").is_none());
    assert_eq!(
        start.unwrap()["effects"][0]["request"]["type"],
        "provider-turn.start"
    );
}

/// The messages sent while the turn was starting join it in the order of the
/// queue. One that is refused does not keep back the next.
#[tokio::test]
async fn parked_messages_join_the_turn_once_it_runs() {
    let answer = answer("parked");
    let world = World::of(&answer);
    let rows = answer["events"].as_array().unwrap();
    let own = |row: &&Value| {
        let id = row["command_id"].as_str();
        id.is_some_and(|id| id.starts_with("command:deferred-steer:"))
    };
    for row in rows.iter().take_while(|row| !own(row)) {
        let event = stored_event(row);
        let payload = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
        world
            .log
            .stored
            .apply(THREAD, event.event.body.kind(), &payload);
        if world.parked.wants(&event) {
            world.parked.handle(&event).await.unwrap();
        }
    }
    let mut theirs: Vec<&Value> = rows
        .iter()
        .filter(own)
        .map(|row| &row["command_id"])
        .collect();
    theirs.dedup();
    let ours = world.promoted.0.lock().unwrap().clone();
    let ids: Vec<&Value> = ours.iter().map(|command| &command["commandId"]).collect();
    assert_eq!(ids, theirs);
    let run = |n: u64| format!("run:thread:thread%3Aqueue:ordinal:{n}");
    let runs: Vec<&Value> = ours.iter().map(|command| &command["queuedRunId"]).collect();
    assert_eq!(runs, [&json!(run(4)), &json!(run(3))]);
    assert!(ours.iter().all(|command| command["targetRunId"] == RUN_1));
}
