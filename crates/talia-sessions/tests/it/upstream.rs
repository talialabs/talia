//! What the manager stores, against what upstream's stored in the same cases.
//! `tests/upstream/record.sh` writes the expectations.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::*;
use talia_model::{Event, ProviderThread};
use talia_prims::ManualClock;
use talia_provider::*;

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
    if entry.get("effect").or(entry.get("calls")).is_some() {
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

async fn step(
    world: &World,
    opened: &mut Option<Arc<dyn SessionRuntime>>,
    stored: &Value,
    step: &Map<String, Value>,
) -> Result<(), Box<dyn Error>> {
    let text = |key: &str| step.get(key).and_then(Value::as_str);
    // `[id, app thread]`, as the case stored it.
    let named = |name: &Value| -> ProviderThread {
        let mut events = stored.as_array().expect("events").iter();
        let event = events.find(|event| {
            event["payload"]["id"] == name[0] && !event["payload"]["nativeThreadRef"].is_null()
        });
        let payload = event.expect("the native thread")["payload"].clone();
        serde_json::from_value(payload).expect("a provider thread")
    };
    let native = || named(&step["native"]);
    let ordinal = || step["ordinal"].as_i64().expect("an ordinal");
    let session = text("session").unwrap_or("session:1");
    let detail = text("detail").map(str::to_owned);
    let agent = |world: &World| world.agent(world.agents() - 1);
    let runtime = opened.clone();
    let runtime = || runtime.clone().expect("the session was opened");
    match text("do").expect("a step") {
        "open" => {
            let thread = text("thread").expect("a thread");
            let mut input = opening(thread, session);
            // Upstream is told the thread's agent; talia reads it off the record of its session.
            if let Some(driver) = text("driver") {
                let mut earlier = crate::support::session(&input.provider_session_id, false);
                earlier.driver = id(driver);
                input.resume_from = Some(earlier);
            }
            let runtime = world.manager.open(input).await?;
            *opened = Some(runtime);
        }
        "release" => {
            let reason = reason(text("reason").expect("a reason"));
            world.manager.release(&id(session), reason, detail).await?;
        }
        "detach" => {
            let thread = id(text("thread").expect("a thread"));
            let (manager, session) = (&world.manager, id(session));
            if step.contains_key("handoff") {
                let native = named(&step["handoff"]);
                let detached = manager.detach_for_handoff(&session, &thread, detail, &native);
                detached.await?;
            } else {
                manager.detach(&session, &thread, detail).await?;
            }
        }
        "get" => {
            world.manager.get(&id(session)).await;
        }
        "resume" => {
            let resume = ResumeThread {
                provider_thread: native(),
                thread_id: None,
                model_selection: None,
                runtime_policy: None,
                imported_native_session: false,
                restart_continuation_run: None,
            };
            runtime().resume_thread(resume).await?;
        }
        "start" => {
            let native = native();
            let app = native.app_thread_id.as_ref().expect("a thread").as_str();
            let mut turn = turn(app, native.id.as_str(), ordinal());
            turn.provider_thread = native.clone();
            runtime().start_turn(turn).await?;
        }
        "terminal" => {
            let end = terminal(native().id.as_str(), ordinal());
            agent(world).emit(end).await;
        }
        "hold" => {
            let ordinal = ordinal().try_into().expect("an ordinal");
            let manager = &world.manager;
            drop(
                manager
                    .hold_for_turn(&id(session), &native().id, ordinal)
                    .await,
            );
        }
        "steer" => {
            let turn = turn("thread:1", native().id.as_str(), ordinal());
            let steer = SteerTurn {
                thread_id: turn.thread_id,
                run_id: turn.run_id,
                provider_thread: turn.provider_thread,
                provider_turn_id: id("turn:1"),
                message: turn.message,
                model_selection: None,
                app_context: Vec::new(),
                requeued_if_unread: false,
            };
            runtime().steer_turn(steer).await?;
        }
        "interrupt" => {
            let interrupt = InterruptTurn {
                provider_thread: native(),
                provider_turn_id: id("turn:1"),
                request_runtime_restart: false,
            };
            runtime().interrupt_turn(interrupt).await?;
        }
        "respond" => {
            let answer = RequestResponse {
                request_id: id("request:1"),
                decision: None,
                feedback: None,
                answers: None,
            };
            runtime().respond_to_request(answer).await?;
        }
        "works" => world.behave(|behaviour| {
            for (what, value) in step["now"].as_object().expect("an object") {
                if what == "servers" {
                    let threads = value.as_array().expect("threads").iter();
                    let threads = threads.map(|thread| id(thread.as_str().expect("a thread")));
                    behaviour.servers = threads.collect();
                    continue;
                }
                let value = value.as_bool().expect("a boolean");
                match what.as_str() {
                    "process" => behaviour.process_works = value,
                    "thread" => behaviour.threads_work = value,
                    "refuse" => behaviour.refuse_turns = value,
                    "hang" => behaviour.unload_hangs = value,
                    "archive" => behaviour.refuse_archive = !value,
                    other => panic!("unknown {other}"),
                }
            }
        }),
        "output" => {
            let output = AdapterEvent::CommandOutput {
                thread: id(text("thread").expect("a thread")),
                item: id("item:command"),
                chunk: "ok\n".into(),
                replace: false,
            };
            agent(world).emit(output).await;
        }
        "says" => {
            let item = serde_json::from_value(step["event"]["payload"].clone());
            let says = AdapterEvent::TurnItemUpdated {
                item: Box::new(item.expect("an item")),
                rate_limited: None,
                retry_model: None,
                session_scoped: false,
            };
            agent(world).emit(says).await;
        }
        "view" => {
            let thread = id(text("thread").expect("a thread"));
            world.behave(|behaviour| behaviour.viewed.push(thread));
        }
        "unview" => {
            let thread = id::<talia_model::ThreadId>(text("thread").expect("a thread"));
            world.behave(|behaviour| behaviour.viewed.retain(|one| *one != thread));
        }
        "wait" => {
            let ms = step["ms"].as_u64().expect("a time");
            world.clock.advance(Duration::from_millis(ms)).await;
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

async fn replay(case: &Value, sink: Arc<dyn EventSink>, reads: Arc<dyn Reads>) -> Option<String> {
    let busy = Arc::new(Busy::default());
    let (sink, reads) = (Noted::new(sink, &busy), Noted::new(reads, &busy));
    let clock = ManualClock::at(0);
    let world = World::with(clock.clone(), sink.clone(), reads);
    world.behave(|behaviour| {
        behaviour.exclusive = case["exclusive"] == true;
        behaviour.features.unload_thread = true;
        behaviour.features.can_resume_after_restart = case["canResume"].as_bool();
        behaviour.idle_timeout_ms = case["idle"].as_u64();
        behaviour.features.background_tasks_end_with_process = case["tasksEndWithProcess"] != false;
    });
    for event in case["stored"].as_array().expect("events") {
        let write = Write {
            events: vec![serde_json::from_value(event.clone()).expect("an event")],
            ..Write::default()
        };
        sink.inner.write(write).await.expect("the store takes it");
    }
    let (mut errors, mut opened) = (0, None);
    for one in case["steps"].as_array().expect("steps") {
        let one = one.as_object().expect("a step");
        if one["do"] == "store" {
            let write = Write {
                events: vec![serde_json::from_value(one["event"].clone()).expect("an event")],
                ..Write::default()
            };
            sink.inner.write(write).await.expect("the store takes it");
            continue;
        }
        let done = step(&world, &mut opened, &case["stored"], one).await;
        errors += usize::from(done.is_err());
        if let (Some(_), Err(error)) = (one.get("driver"), &done) {
            let why = error.source().expect("a reason").to_string();
            assert!(
                why.starts_with("This thread belongs to a different"),
                "{why}"
            );
        }
        busy.done(&clock).await;
        let mut calls = Vec::new();
        world.behave(|behaviour| calls.append(&mut behaviour.calls));
        // The recording has them last, because it only counts them.
        calls.sort_by_key(|call| call == "resume");
        if !calls.is_empty() {
            locked(&sink.journal).push(json!({ "calls": calls }));
        }
    }
    world.manager.shutdown().await;
    busy.done(&clock).await;

    let (name, expected) = (&case["name"], &case["expected"]);
    let refused = expected["errors"].as_array().expect("a list").len();
    assert_eq!(errors, refused, "{name}");
    assert_eq!(world.agents(), expected["opened"], "{name}");
    let closed = (0..world.agents()).map(|index| world.agent(index).closes());
    assert_eq!(closed.sum::<usize>(), expected["closed"], "{name}");

    let journal = std::mem::take(&mut *locked(&sink.journal));
    let ours: Vec<_> = journal.into_iter().map(comparable).collect();
    let theirs = expected["written"].as_array().expect("a list");
    let theirs: Vec<_> = theirs.iter().cloned().map(comparable).collect();
    let index = (0..ours.len().max(theirs.len())).find(|at| ours.get(*at) != theirs.get(*at))?;
    let text = |all: &[Value]| all.get(index).map_or("nothing".into(), Value::to_string);
    Some(format!(
        "{name}, entry {index}\n   talia: {}\nupstream: {}",
        text(&ours),
        text(&theirs)
    ))
}

/// `viewedIdlePolicy.invalidated`: after a login in a terminal a viewer holds
/// nothing. The process of `idle, somebody looks at the thread` ends when that
/// comes, past its own time of two minutes, instead of after eight.
#[tokio::test]
async fn a_viewer_keeps_nothing_that_is_out_of_date() {
    let case = cases().into_iter();
    let mut case = case.filter(|case| case["name"] == "idle, somebody looks at the thread");
    let case = case.next().expect("the case is recorded");
    let store = Arc::new(Store::default());
    let busy = Arc::new(Busy::default());
    let clock = ManualClock::at(0);
    let sink = Noted::new(store.clone() as Arc<dyn EventSink>, &busy);
    let reads = Noted::new(store as Arc<dyn Reads>, &busy);
    let world = World::with(clock.clone(), sink.clone(), reads);
    world.behave(|behaviour| {
        behaviour.features.unload_thread = true;
        behaviour.features.can_resume_after_restart = case["canResume"].as_bool();
        behaviour.features.background_tasks_end_with_process = true;
    });
    for event in case["stored"].as_array().expect("events") {
        let write = Write {
            events: vec![serde_json::from_value(event.clone()).expect("an event")],
            ..Write::default()
        };
        sink.inner.write(write).await.expect("the store takes it");
    }
    let mut opened = None;
    for one in case["steps"].as_array().expect("steps") {
        let one = one.as_object().expect("a step");
        let done = step(&world, &mut opened, &case["stored"], one).await;
        done.expect("the step is taken");
        busy.done(&clock).await;
        if one["do"] == "wait" {
            break;
        }
    }
    let closes = || world.agent(0).closes();
    clock.advance(Duration::from_secs(60)).await;
    busy.done(&clock).await;
    assert_eq!(closes(), 0);
    world.behave(|behaviour| behaviour.replaced.cancel());
    busy.done(&clock).await;
    assert_eq!(closes(), 1);
}

fn cases() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected.json");
    let text = std::fs::read_to_string(path).expect("the file is part of the tests");
    serde_json::from_str(&text).expect("JSON")
}

#[tokio::test]
async fn stores_what_upstream_stores() {
    let mut wrong = Vec::new();
    for case in cases() {
        let store = Arc::new(Store::default());
        wrong.extend(replay(&case, store.clone(), store).await);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

async fn database(folder: &Path) -> talia_store::Store {
    let options = talia_store::Options::new(talia_store::StateDir::new(folder));
    talia_store::Store::open(options).await.expect("a database")
}

/// The same over the server's own log and read tables.
#[tokio::test]
async fn stores_the_same_in_the_database() {
    let mut wrong = Vec::new();
    // Copied for every case, because creating it takes most of the time.
    let empty = tempfile::tempdir().expect("a folder");
    database(empty.path()).await.close().await;
    // There the thread and the process are due at the same time, and which of
    // them is faster depends on the disk.
    let is_race = |case: &Value| {
        let names = [
            "the last thread is idle",
            "the server of the last idle thread stops",
        ];
        let looked_at = case["name"]
            .as_str()
            .is_some_and(|name| name.starts_with("idle, somebody looks"));
        looked_at || names.iter().any(|name| case["name"] == *name)
    };
    for case in cases().into_iter().filter(|case| !is_race(case)) {
        let folder = tempfile::tempdir().expect("a folder");
        for file in std::fs::read_dir(empty.path()).expect("a folder") {
            let file = file.expect("a file");
            let copy = folder.path().join(file.file_name());
            std::fs::copy(file.path(), copy).expect("a copy");
        }
        let store = database(folder.path()).await;
        let env = Env {
            clock: Arc::new(ManualClock::at(0)),
            uuids: Arc::new(CountingUuids::default()),
        };
        let log = Arc::new(talia_log::Log::new(store.clone(), env));
        let reads = Arc::new(talia_reads::SqlReads::new(store));
        wrong.extend(replay(&case, log, reads).await);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
