use std::sync::Arc;

use serde_json::Value;
use talia_app::Want;
use talia_kernel::testing::FakeReads;
use talia_kernel::{Reactor as _, Reads};
use talia_milestones::{Filter, From, Hub, ThreadMilestones};
use talia_model::{Event, EventBody, EventDraft, EventId, StoredEvent, Thread, ThreadRecords};

use crate::env;

fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn stored(sequence: i64, event: &Value) -> StoredEvent {
    let payload = &event["payload"];
    let body = match event["type"].as_str().unwrap() {
        "run.updated" => EventBody::RunUpdated(Box::new(read(payload))),
        "runtime-request.updated" => EventBody::RuntimeRequestUpdated(Box::new(read(payload))),
        "thread.guest-share-updated" => EventBody::ThreadGuestShareUpdated(read(payload)),
        "thread.archived" => EventBody::ThreadArchived(read(payload)),
        "thread.deleted" => EventBody::ThreadDeleted(read(payload)),
        "message.updated" => EventBody::MessageUpdated(read(payload)),
        other => panic!("{other}"),
    };
    let draft = EventDraft::new(read(&event["threadId"]), read(&event["occurredAt"]), body);
    StoredEvent {
        sequence,
        command_id: None,
        event: Event {
            id: read::<EventId>(&event["id"]),
            draft,
        },
    }
}

#[tokio::test]
async fn tells_of_threads_what_upstream_tells() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/threads.json")).unwrap();
    let (_clock, env) = env(recorded["startedAt"].as_str().unwrap());
    let mut reads = FakeReads::default();
    for thread in recorded["threads"].as_array().unwrap() {
        let thread: Thread = read(thread);
        let records = ThreadRecords::of(thread);
        reads.threads.insert(records.thread.id.clone(), records);
    }
    let hub = Arc::new(Hub::new(env.clone()));
    let feeder = ThreadMilestones::new(
        env,
        Want::ready(Arc::new(reads) as Arc<dyn Reads>),
        Arc::clone(&hub),
    );
    feeder.since();

    for (sequence, event) in (1..).zip(recorded["events"].as_array().unwrap()) {
        let event = stored(sequence, event);
        if feeder.wants(&event) {
            feeder.handle(&event).await.unwrap();
        }
    }

    let everything = From {
        cursor: Some("x".into()),
        filter: Filter {
            include_subagent_children: true,
            ..Filter::default()
        },
        ..From::default()
    };
    let told: Vec<String> = hub
        .read(&everything, 1000)
        .events
        .iter()
        .map(|entry| talia_json::to_string(&*entry.event).unwrap())
        .collect();
    let expected: Vec<String> = recorded["milestones"]
        .as_array()
        .unwrap()
        .iter()
        .map(talia_json::stringify)
        .collect();
    assert_eq!(told, expected);
}
