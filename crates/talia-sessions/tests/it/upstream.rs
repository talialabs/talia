//! What the manager stores, against what upstream's stored in the same cases.
//! `tests/upstream/record.sh` writes the expectations.

use std::path::Path;

use serde_json::{Map, Value, json};
use talia_kernel::{ReleaseReason, SessionError, Sessions};
use talia_model::Event;
use talia_provider::AdapterEvent;

use crate::support::*;

fn reason(name: &str) -> ReleaseReason {
    use ReleaseReason::*;
    [IdleTimeout, RuntimeError, ManualShutdown, ServerShutdown]
        .into_iter()
        .find(|reason| reason.as_str() == name)
        .expect("a reason")
}

/// The entry as the contract reads and writes it: upstream's leaves out fields
/// that have a default. The capabilities are not in the file, ids of events are
/// random, and the store numbers the items.
fn comparable(mut entry: Value) -> Value {
    if entry.get("effect").is_some() {
        return entry;
    }
    entry["id"] = json!("event:1");
    if ["provider-session.attached", "provider-session.updated"]
        .iter()
        .any(|kind| entry["type"] == *kind)
    {
        entry["payload"]["capabilities"] = json!(capabilities(false));
    }
    if entry["type"] == "turn-item.updated" {
        entry["payload"]["ordinal"] = json!(1);
    }
    let event: Event = serde_json::from_value(entry).expect("an event");
    serde_json::to_value(event).expect("an event is JSON")
}

async fn step(world: &World, step: &Map<String, Value>) -> Result<(), SessionError> {
    let text = |key: &str| step.get(key).and_then(Value::as_str);
    let session = text("session").expect("a session");
    let detail = text("detail").map(str::to_owned);
    let agent = |world: &World| world.agent(world.agents() - 1);
    match text("do").expect("a step") {
        "open" => {
            let thread = text("thread").expect("a thread");
            world.manager.open(opening(thread, session)).await?;
        }
        "release" => {
            let reason = reason(text("reason").expect("a reason"));
            world.manager.release(&id(session), reason, detail).await?;
        }
        "detach" => {
            let thread = id(text("thread").expect("a thread"));
            world.manager.detach(&id(session), &thread, detail).await?;
        }
        "status" => {
            let agent = agent(world);
            let runtime: &dyn talia_provider::SessionRuntime = &*agent;
            let mut session = runtime.provider_session().clone();
            session.status = serde_json::from_value(step["status"].clone()).expect("a status");
            agent
                .emit(AdapterEvent::SessionUpdated(Box::new(session)))
                .await;
        }
        "lost" => {
            let lost = AdapterEvent::BackgroundWorkLost {
                thread: id(text("thread").expect("a thread")),
                provider_thread: id(text("providerThread").expect("a provider thread")),
                tasks: serde_json::from_value(step["tasks"].clone()).expect("tasks"),
            };
            agent(world).emit(lost).await;
        }
        "end" => agent(world).die(),
        other => panic!("unknown step {other}"),
    }
    Ok(())
}

#[tokio::test]
async fn stores_what_upstream_stores() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected.json");
    let text = std::fs::read_to_string(path).expect("the file is part of the tests");
    let cases: Vec<Value> = serde_json::from_str(&text).expect("JSON");
    let mut wrong = Vec::new();
    for case in &cases {
        let world = World::empty();
        world.behave(|behaviour| {
            behaviour.exclusive = case["exclusive"] == true;
            behaviour.features.background_tasks_end_with_process =
                case["tasksEndWithProcess"] != false;
        });
        for event in case["stored"].as_array().expect("events") {
            world.store.seed(event.clone());
        }
        let mut errors = 0;
        for one in case["steps"].as_array().expect("steps") {
            let done = step(&world, one.as_object().expect("a step")).await;
            errors += usize::from(done.is_err());
            world.settle().await;
        }
        world.manager.shutdown().await;
        world.settle().await;

        let expected = &case["expected"];
        let journal = std::mem::take(&mut *locked(&world.store.journal));
        let written: Vec<_> = journal.into_iter().map(comparable).collect();
        let theirs = expected["written"].as_array().expect("a list");
        let theirs: Vec<_> = theirs.iter().cloned().map(comparable).collect();
        let name = &case["name"];
        for index in 0..written.len().max(theirs.len()) {
            let (ours, theirs) = (written.get(index), theirs.get(index));
            if ours != theirs {
                let text = |one: Option<&Value>| one.map_or("nothing".into(), Value::to_string);
                wrong.push(format!(
                    "{name}, entry {index}\n   talia: {}\nupstream: {}",
                    text(ours),
                    text(theirs)
                ));
                break;
            }
        }
        assert_eq!(
            errors,
            expected["errors"].as_array().expect("a list").len(),
            "{name}"
        );
        assert_eq!(world.agents(), expected["opened"], "{name}");
        let closed = (0..world.agents()).map(|index| world.agent(index).closes());
        assert_eq!(closed.sum::<usize>(), expected["closed"], "{name}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
