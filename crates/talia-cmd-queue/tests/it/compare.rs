//! Every case of `tests/upstream/cases.mjs`: the events before the queue's own
//! are replayed, and the queue writes the rest.

use serde_json::{Value, json};
use talia_kernel::testing::id;
use talia_kernel::{Dispatcher, QueueControl, Reactor, StartNext};

use crate::world::{THREAD, World, answer, queue_writes, stored_event};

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
    let mut write = json!({ "events": write["events"], "effects": write["effects"] });
    for event in write["events"].as_array_mut().unwrap() {
        if event["type"] != "provider-thread.updated" {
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

/// Upstream's own writes of a case, by event id.
fn own_ids(answer: &Value) -> Vec<Value> {
    let writes = answer["writes"].as_array().unwrap().iter();
    let writes = writes.filter(|write| write["method"] == "writeWithEffects");
    let events = writes.flat_map(|write| write["events"].as_array().unwrap());
    events.map(|event| event["id"].clone()).collect()
}

/// Gives the queue everything that upstream's queue saw.
pub async fn replay(answer: &Value, world: &World) {
    let own = own_ids(answer);
    for row in answer["events"].as_array().unwrap() {
        // What follows is the turn that upstream started.
        if own.contains(&row["event_id"]) {
            break;
        }
        let event = stored_event(row);
        let payload = serde_json::from_str(row["payload_json"].as_str().unwrap()).unwrap();
        let kind = event.event.body.kind();
        world.log.stored.apply(THREAD, kind, &payload);
        if world.queue.wants(&event) {
            world.queue.handle(&event).await.unwrap();
        }
    }
    // The engine starts the queue after these two.
    let command = &answer["watch"][0]["dispatch"];
    let queued_run_id = match command["type"].as_str() {
        Some("queue.resume") => None,
        Some("queued-run.start") => Some(id(command["runId"].as_str().unwrap())),
        _ => return,
    };
    let lock = world.locks.lock_thread(&id(THREAD)).await;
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
    let theirs = queue_writes(&answer);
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
}
