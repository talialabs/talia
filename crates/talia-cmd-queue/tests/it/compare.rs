//! Every case of `tests/upstream/cases.mjs`: the events before the queue's own
//! are replayed, and the queue writes the rest.

use serde_json::{Value, json};
use talia_kernel::StartNext;
use talia_kernel::testing::id;
use talia_model::{EventBody, StoredEvent};

use crate::world::{THREAD, World, all_writes, answer, stored_event};

/// Where two JSON values differ, one line each.
fn differences(path: &str, ours: &Value, theirs: &Value, out: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let at = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&at, a, b, out),
                    (a, b) => out.push(format!("{at}: {a:?} and not {b:?}")),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{path}[{index}]"), a, b, out);
            }
        }
        _ if ours != theirs => out.push(format!("{path}: {ours} and not {theirs}")),
        _ => {}
    }
}

/// Upstream leaves these out of a provider thread it has just made, and its
/// decoder fills them in. `talia-contracts` has only the filled-in form.
fn with_decoding_defaults(write: &Value) -> Value {
    let command_id = write.get("commandId").cloned();
    // A message the queue sends leaves them out here as upstream does.
    let sends = command_id
        .as_ref()
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with("server:"));
    let mut write = json!({ "events": write["events"], "effects": write["effects"] });
    if let Some(command_id) = command_id {
        write["commandId"] = command_id;
    }
    for event in write["events"].as_array_mut().unwrap() {
        if sends || event["type"] != "provider-thread.updated" {
            continue;
        }
        let payload = event["payload"].as_object_mut().unwrap();
        for key in ["contextUsage", "nativeMetadata", "goal"] {
            payload.entry(key).or_insert(Value::Null);
        }
        payload.entry("pendingBackgroundTasks").or_insert(json!([]));
    }
    write
}

/// Stores what was written before upstream's queue wrote something.
pub fn apply_until_own(answer: &Value, world: &World) -> Vec<StoredEvent> {
    let own = all_writes(answer);
    let own = own
        .iter()
        .flat_map(|write| write["events"].as_array().unwrap());
    let own: Vec<&Value> = own.map(|event| &event["id"]).collect();
    let rows = answer["events"].as_array().unwrap().iter();
    // What follows is the turn that upstream started.
    let rows = rows.take_while(|row| !own.contains(&&row["event_id"]));
    let apply = |row: &Value| {
        let event = stored_event(row);
        let payload = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
        let kind = event.event.body.kind();
        world.log.stored.apply(THREAD, kind, &payload);
        event
    };
    rows.map(apply).collect()
}

/// Gives the queue everything that upstream's queue saw.
pub async fn replay(answer: &Value, world: &World) {
    for event in apply_until_own(answer, world) {
        if world.reactor.wants(&event) {
            world.reactor.handle(&event).await.unwrap();
        }
    }
    // The engine starts the queue after these two.
    let command = &answer["watch"][0]["dispatch"];
    let queued_run_id = match command["type"].as_str() {
        Some("queue.resume") => None,
        Some("queued-run.start") => Some(id(command["runId"].as_str().unwrap())),
        _ => return,
    };
    let lock = world.dispatcher.lock_thread(&id(THREAD)).await;
    let options = StartNext {
        user_started: true,
        queued_run_id,
        latest_run_ended: false,
    };
    world.queue.start_next_with(&lock, options).await.unwrap();
}

async fn check(name: &str) {
    let answer = answer(name);
    let world = World::of(&answer);
    replay(&answer, &world).await;
    let theirs = all_writes(&answer);
    let theirs: Vec<Value> = theirs.iter().map(with_decoding_defaults).collect();
    let mut wrong = Vec::new();
    differences("", &json!(world.writes()), &json!(theirs), &mut wrong);
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
    // The large read must be upstream's own, because what it leaves out matters.
    let own = world.log.stored.own.lock().unwrap();
    let large = own
        .iter()
        .find(|read| read[1].get("messageRoles").is_some());
    assert_eq!(large, None, "{name}: a read upstream does not make");
}

macro_rules! cases {
    ($($test:ident: $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            check($name).await;
        }
    )*};
}

cases! {
    completed: "completed",
    completed_two: "completed-two",
    completed_alone: "completed-alone",
    changed_model: "changed-model",
    changed_model_restarts: "changed-model-restarts",
    changed_model_refused: "changed-model-refused",
    other_provider: "other-provider",
    failed_other_provider: "failed-other-provider",
    account: "account",
    account_shared_home: "account-shared-home",
    account_shared_home_busy: "account-shared-home-busy",
    account_busy: "account-busy",
    account_fresh: "account-fresh",
    account_not_told: "account-not-told",
    account_back: "account-back",
    imported: "imported",
    imported_account: "imported-account",
    forked: "forked",
    forked_account: "forked-account",
    model_changed_meanwhile: "model-changed-meanwhile",
    fresh_context: "fresh-context",
    fresh_then_later: "fresh-then-later",
    second_of_fresh: "second-of-fresh",
    from_agent: "from-agent",
    scheduled: "scheduled",
    goal_unsupported: "goal-unsupported",
    failed: "failed",
    failed_validation: "failed-validation",
    usage_limit: "usage-limit",
    interrupted: "interrupted",
    resumed: "resumed",
    chosen: "chosen",
    overtaken: "overtaken",
    hold_released: "hold-released",
    unread: "unread",
    unread_in_order: "unread-in-order",
    unread_other_model: "unread-other-model",
    unread_files: "unread-files",
    unread_from_agent: "unread-from-agent",
    unread_promoted: "unread-promoted",
    unread_thread_moved_on: "unread-thread-moved-on",
    unread_refused_before: "unread-refused-before",
    unread_failed: "unread-failed",
    unread_stopped: "unread-stopped",
    unread_stopped_goes_on: "unread-stopped-goes-on",
    dropped_steer: "dropped-steer",
    dropped_steer_promoted: "dropped-steer-promoted",
    dropped_steer_archived: "dropped-steer-archived",
    dropped_steer_two: "dropped-steer-two",
    voice_title: "voice-title",
    voice_title_chips: "voice-title-chips",
    voice_title_words: "voice-title-words",
    voice_title_picture: "voice-title-picture",
    voice_title_renamed: "voice-title-renamed",
}

/// The run that went on after a restart failed: the case's own event says so, the
/// rest is the queue's.
async fn check_retry(name: &str, retried: bool) {
    let mut answer = answer(name);
    let failure = answer["writes"].as_array_mut().unwrap().remove(0);
    assert_eq!(
        failure["events"][0]["payload"]["status"], "failed",
        "{name}"
    );
    let world = World::of(&answer);
    replay(&answer, &world).await;
    let theirs = answer["writes"].as_array().unwrap().iter();
    let theirs: Vec<Value> = theirs.map(with_decoding_defaults).collect();
    assert_eq!(world.writes(), theirs, "{name}");
    assert_eq!(world.writes().len(), usize::from(retried), "{name}");
    // Work that the load kept going has no turn to come.
    let run = failure["events"][0]["payload"]["id"].as_str().unwrap();
    let ended = world.sessions.restart_loads().last().cloned();
    assert_eq!(ended, (!retried).then(|| format!("end {run}")), "{name}");
}

/// Such a run that a Stop reaches before its next try.
#[tokio::test]
async fn a_stop_before_the_next_try_ends_the_load() {
    let mut answer = answer("continuation-retried");
    let failure = answer["writes"].as_array_mut().unwrap().remove(0);
    let world = World::of(&answer);
    replay(&answer, &world).await;
    assert_eq!(world.sessions.restart_loads(), [""; 0]);
    let run = &failure["events"][0]["payload"];
    let rows = answer["events"].as_array().unwrap();
    let row = rows.iter().find(|row| row["event_type"] == "run.updated");
    let mut event = stored_event(row.unwrap());
    let at = "2026-01-01T00:00:00.000Z";
    let item = json!({
        "type": "run_interrupt_request", "id": "turn-item:stop", "threadId": run["threadId"],
        "runId": run["id"], "nodeId": null, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "ordinal": 9, "status": "completed",
        "title": null, "startedAt": at, "completedAt": at, "updatedAt": at, "message": "Stop",
    });
    event.event.draft.body = EventBody::TurnItemUpdated(serde_json::from_value(item).unwrap());
    assert!(world.reactor.wants(&event));
    world.reactor.handle(&event).await.unwrap();
    let ended = format!("end {}", run["id"].as_str().unwrap());
    assert_eq!(world.sessions.restart_loads().last(), Some(&ended));
}

macro_rules! continuations {
    ($($test:ident: $name:literal, $retried:literal;)*) => {$(
        #[tokio::test]
        async fn $test() {
            check_retry($name, $retried).await;
        }
    )*};
}

continuations! {
    continuation_retried: "continuation-retried", true;
    continuation_retried_again: "continuation-retried-again", true;
    continuation_given_up: "continuation-given-up", false;
    continuation_stopped: "continuation-stopped", false;
    continuation_ran: "continuation-ran", false;
}
