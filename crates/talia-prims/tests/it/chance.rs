use std::sync::{Arc, Mutex};

use serde_json::Value;
use talia_prims::random::{next_int_between, shuffle};
use talia_prims::{ManualClock, Random, SeededRandom, SystemRandom, UuidSource, Uuids, ids, uuid};

use crate::support::{all_match, rows};

type Draws = (Value, Vec<(usize, f64)>, Vec<i64>, Vec<u8>, Vec<String>);

#[test]
fn seeded_draws() {
    for (seed, doubles, ints, shuffled, uuids) in
        rows::<Draws>(include_str!("../data/random.jsonl"))
    {
        let random = match &seed {
            Value::String(text) => SeededRandom::from_text(text),
            number => SeededRandom::from_number(u32::try_from(number.as_u64().unwrap()).unwrap()),
        };
        let mut wanted = doubles.iter().peekable();
        for at in 0..600 {
            let drawn = random.next_f64();
            if let Some((_, value)) = wanted.next_if(|(index, _)| *index == at) {
                assert_eq!(drawn.to_bits(), value.to_bits(), "{seed} at {at}");
            }
        }
        let got: Vec<i64> = ints
            .iter()
            .map(|_| next_int_between(&random, -5, 1000))
            .collect();
        assert_eq!(got, ints, "{seed}");
        let mut items: Vec<u8> = (0..20).collect();
        shuffle(&random, &mut items);
        assert_eq!(items, shuffled, "{seed}");
        for expected in uuids {
            assert_eq!(uuid::v4(&random), expected, "{seed}");
        }
    }
}

/// The bytes the recording drew.
#[derive(Default)]
struct Counting(Mutex<u64>);

impl Random for Counting {
    fn next_f64(&self) -> f64 {
        unreachable!("only bytes are drawn")
    }

    fn fill(&self, bytes: &mut [u8]) {
        let mut drawn = self.0.lock().unwrap();
        for byte in bytes {
            *byte = u8::try_from((*drawn * 151 + 7) & 0xff).unwrap();
            *drawn += 1;
        }
    }
}

#[tokio::test]
async fn uuid_v7() {
    let clock = ManualClock::default();
    let source = Uuids::new(Arc::new(Counting::default()), Arc::new(clock.clone()));
    for (time, expected) in rows::<(i64, String)>(include_str!("../data/uuid_v7.jsonl")) {
        clock.set_millis(time).await;
        assert_eq!(source.v7(), expected, "at {time}");
    }
}

#[test]
fn real_uuids() {
    let source = Uuids::new(Arc::new(SystemRandom), Arc::new(ManualClock::at(5)));
    let [a, b] = [source.v4(), source.v4()];
    assert_ne!(a, b);
    assert_eq!((a.len(), &a[14..15]), (36, "4"));
    let [first, second] = [source.v7(), source.v7()];
    assert!(first < second && &first[14..15] == "7", "{first} {second}");
    assert!((0..1000).all(|_| (0.0..1.0).contains(&SystemRandom.next_f64())));
}

fn call(name: &str, args: &[Value]) -> String {
    let text = |at: usize| args[at].as_str().unwrap();
    let maybe = |at: usize| args[at].as_str();
    let number = |at: usize| args[at].as_u64().unwrap();
    match name {
        "thread_from_provider_thread" => {
            ids::thread_from_provider_thread(text(0), maybe(1), text(2))
        }
        "subagent_thread" => ids::subagent_thread(text(0), maybe(1), text(2), |_| false),
        "provider_thread" => ids::provider_thread(text(0), maybe(1), text(2)),
        "reimported_provider_thread" => ids::reimported_provider_thread(text(0), text(1)),
        "pending_provider_thread" => ids::pending_provider_thread(text(0), text(1)),
        "shared_provider_session" => ids::shared_provider_session(text(0)),
        "delegated_task_node" => ids::delegated_task_node(text(0)),
        "delegated_task_thread" => ids::delegated_task_thread(text(0)),
        "delegated_task_message" => ids::delegated_task_message(text(0)),
        "delegated_task_turn_item" => ids::delegated_task_turn_item(text(0)),
        "created_thread_turn_item" => ids::created_thread_turn_item(text(0)),
        "run" => ids::run(text(0), number(1)),
        "run_attempt" => ids::run_attempt(text(0), number(1)),
        "root_node" => ids::root_node(text(0)),
        "root_node_attempt" => ids::root_node_attempt(text(0), number(1)),
        "user_turn_item" => ids::user_turn_item(text(0)),
        "run_signal_turn_item" => ids::run_signal_turn_item(text(0), text(1)),
        "provider_turn" => ids::provider_turn(text(0), text(1)),
        "node_from_provider_item" => ids::node_from_provider_item(text(0), text(1)),
        "message_from_provider_item" => ids::message_from_provider_item(text(0), text(1)),
        "turn_item_from_provider_item" => ids::turn_item_from_provider_item(text(0), text(1)),
        "approval_node" => ids::approval_node(text(0)),
        "approval_turn_item" => ids::approval_turn_item(text(0)),
        "command" => ids::command(text(0), text(1), text(2)),
        "raw_event" => ids::raw_event(text(0), maybe(1), text(2)),
        "project" => ids::project(text(0), text(1)),
        "thread" => ids::thread(maybe(0), maybe(1), text(2)),
        "message" => ids::message(text(0), number(1), text(2)),
        "provider_session" => ids::provider_session(text(0), text(1), text(2)),
        "runtime_request" => ids::runtime_request(text(0), maybe(1), maybe(2), text(3)),
        "context_handoff" => ids::context_handoff(text(0), text(1), text(2), text(3)),
        "context_transfer" => ids::context_transfer(text(0), text(1), text(2), text(3)),
        "plan" => ids::plan(text(0), text(1), maybe(2), text(3)),
        "checkpoint_scope" => ids::checkpoint_scope(text(0), text(1)),
        "checkpoint" => ids::checkpoint(text(0), text(1)),
        other => panic!("no id {other}"),
    }
}

#[test]
fn upstream_ids() {
    let mut failures = Vec::new();
    for (name, args, expected) in
        rows::<(String, Vec<Value>, String)>(include_str!("../data/ids.jsonl"))
    {
        let got = call(&name, &args);
        if got != expected {
            failures.push(format!("{name} {args:?}: {got}, not {expected}"));
        }
    }
    all_match(&failures);
}

#[test]
fn legacy_subagent_threads_keep_their_id() {
    let legacy = ids::thread_from_provider_thread("codex", None, "n");
    assert_eq!(
        ids::subagent_thread("codex", None, "n", |id| id == legacy),
        legacy
    );
    assert!(ids::delegated_task_thread("c").starts_with(ids::DELEGATED_TASK_THREAD_PREFIX));
}
