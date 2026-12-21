//! Appending and publishing: commit order, and subscribers that join late.

use serde_json::json;
use talia_kernel::{EventSink, SinkError, Subscription, Write};
use talia_model::ThreadId;

use crate::harness::{Harness, event, ids, is_waiting, note, take};

fn write(events: Vec<talia_model::Event>) -> Write {
    Write {
        events,
        ..Write::default()
    }
}

#[tokio::test]
async fn a_row_is_written_as_upstream_writes_it() {
    let harness = Harness::new().await;
    let mut with_extras = note("thread:a", 2);
    with_extras.draft.node_id = Some(serde_json::from_value(json!("node:1")).unwrap());
    with_extras.draft.raw_event_id = Some(serde_json::from_value(json!("raw:1")).unwrap());
    with_extras.draft.cleanup = true;
    let written = harness
        .log
        .write(write(vec![
            note("thread:a", 1),
            with_extras,
            note("thread:b", 3),
        ]))
        .await
        .unwrap();
    assert!(written.committed);
    assert_eq!(
        written
            .events
            .iter()
            .map(|e| e.sequence)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );

    let rows = harness
        .column(
            "SELECT json_array(sequence, event_id, aggregate_kind, stream_id, stream_version, \
             event_type, occurred_at, command_id, causation_event_id, correlation_id, \
             actor_kind, application_event_version) FROM orchestration_events",
        )
        .await;
    assert_eq!(
        rows,
        [
            r#"[1,"event:thread:a:1","thread","thread:a",0,"run.output-submitted","2026-12-21T10:00:00.000Z",null,null,null,"server",2]"#,
            r#"[2,"event:thread:a:2","thread","thread:a",1,"run.output-submitted","2026-12-21T10:00:00.000Z",null,null,null,"provider",2]"#,
            r#"[3,"event:thread:b:3","thread","thread:b",0,"run.output-submitted","2026-12-21T10:00:00.000Z",null,null,null,"server",2]"#,
        ]
    );
    let metadata = harness
        .column("SELECT metadata_json FROM orchestration_events WHERE sequence = 2")
        .await;
    assert_eq!(
        metadata,
        [r#"{"runId":"run:1","nodeId":"node:1","rawEventId":"raw:1","cleanup":true}"#]
    );
    let payload = harness
        .column("SELECT payload_json FROM orchestration_events WHERE sequence = 1")
        .await;
    assert_eq!(
        payload,
        [r#"{"runId":"run:1","output":{"value":1,"submittedAt":"x"}}"#]
    );
}

#[tokio::test]
async fn stored_events_come_first_then_live_ones_in_commit_order() {
    let harness = Harness::new().await;
    harness
        .log
        .write(write(vec![note("thread:a", 1)]))
        .await
        .unwrap();
    let mut all = harness.log.subscribe(Subscription::default());
    let writes: Vec<_> = (2..20)
        .map(|n| {
            let log = harness.log.clone();
            tokio::spawn(async move { log.write(write(vec![note("thread:a", n)])).await })
        })
        .collect();
    for spawned in writes {
        spawned.await.unwrap().unwrap();
    }
    let events = take(&mut all, 19).await;
    let sequences: Vec<_> = events.iter().map(|e| e.sequence).collect();
    assert_eq!(sequences, (1..=19).collect::<Vec<_>>());
    assert!(is_waiting(&mut all));
    // What the fold saw and what was published are the same order.
    assert_eq!(*harness.fold.applied.lock().unwrap(), sequences);
}

#[tokio::test]
async fn a_subscriber_that_joins_during_a_write_misses_and_repeats_nothing() {
    let harness = Harness::new().await;
    harness
        .log
        .write(write(vec![note("thread:a", 1)]))
        .await
        .unwrap();
    let (entered, release) = harness.fold.hold_next();
    let log = harness.log.clone();
    let writing = tokio::spawn(async move { log.write(write(vec![note("thread:a", 2)])).await });
    tokio::task::spawn_blocking(move || entered.recv())
        .await
        .unwrap()
        .unwrap();
    // The writer is inside its transaction.
    let mut stream = harness.log.subscribe(Subscription::default());
    assert_eq!(ids(&take(&mut stream, 1).await), ["event:thread:a:1"]);
    release.send(()).unwrap();
    writing.await.unwrap().unwrap();
    assert_eq!(ids(&take(&mut stream, 1).await), ["event:thread:a:2"]);
    assert!(is_waiting(&mut stream));
}

#[tokio::test]
async fn filters_and_an_end_sequence() {
    let harness = Harness::new().await;
    let stored = vec![
        note("thread:a", 1),
        note("thread:b", 2),
        note("thread:a", 3),
    ];
    harness.log.write(write(stored)).await.unwrap();

    let thread: ThreadId = serde_json::from_value(json!("thread:a")).unwrap();
    let mut of_thread = harness.log.subscribe(Subscription {
        thread_id: Some(thread.clone()),
        after_sequence: 1,
        ..Subscription::default()
    });
    assert_eq!(ids(&take(&mut of_thread, 1).await), ["event:thread:a:3"]);
    harness
        .log
        .write(write(vec![note("thread:b", 4), note("thread:a", 5)]))
        .await
        .unwrap();
    assert_eq!(ids(&take(&mut of_thread, 1).await), ["event:thread:a:5"]);

    let mut through = harness.log.subscribe(Subscription {
        through_sequence: Some(2),
        ..Subscription::default()
    });
    assert_eq!(
        ids(&take(&mut through, 2).await),
        ["event:thread:a:1", "event:thread:b:2"]
    );
    assert!(futures_util::StreamExt::next(&mut through).await.is_none());

    let mut kind = harness.log.subscribe(Subscription {
        kind: Some("thread.created"),
        ..Subscription::default()
    });
    assert!(is_waiting(&mut kind));

    assert_eq!(harness.log.latest_sequence(None).await.unwrap(), 5);
    assert_eq!(harness.log.latest_sequence(Some(&thread)).await.unwrap(), 5);
    let other: ThreadId = serde_json::from_value(json!("thread:none")).unwrap();
    assert_eq!(harness.log.latest_sequence(Some(&other)).await.unwrap(), 0);
}

#[tokio::test]
async fn a_replay_longer_than_a_page_is_complete() {
    let harness = Harness::new().await;
    let events: Vec<_> = (0..600).map(|n| note("thread:a", n)).collect();
    harness.log.write(write(events)).await.unwrap();
    let mut stream = harness.log.subscribe(Subscription::default());
    let taken = take(&mut stream, 600).await;
    assert!(taken.iter().map(|e| e.sequence).eq(1..=600));
    assert!(is_waiting(&mut stream));
}

#[tokio::test]
async fn a_client_that_falls_behind_fails_and_a_reactor_does_not() {
    let harness = Harness::new().await;
    let mut client = harness.log.subscribe(Subscription {
        bounded: true,
        ..Subscription::default()
    });
    let mut worker = harness.log.subscribe(Subscription::default());
    assert!(is_waiting(&mut client));
    assert!(is_waiting(&mut worker));
    let events: Vec<_> = (0..1_001).map(|n| note("thread:a", n)).collect();
    harness.log.write(write(events)).await.unwrap();
    let failed = futures_util::StreamExt::next(&mut client).await.unwrap();
    assert!(
        matches!(failed, Err(SinkError::Stream { .. })),
        "{failed:?}"
    );
    assert!(futures_util::StreamExt::next(&mut client).await.is_none());
    assert_eq!(take(&mut worker, 1_001).await.len(), 1_001);
}

#[tokio::test]
async fn a_failed_write_stores_and_publishes_nothing() {
    let harness = Harness::new().await;
    let mut stream = harness.log.subscribe(Subscription::default());
    assert!(is_waiting(&mut stream));
    *harness.fold.fail.lock().unwrap() = true;
    let failed = harness.log.write(write(vec![note("thread:a", 1)])).await;
    assert!(
        matches!(failed, Err(SinkError::Write { event_count: 1, .. })),
        "{failed:?}"
    );
    *harness.fold.fail.lock().unwrap() = false;
    assert!(is_waiting(&mut stream));
    harness
        .log
        .write(write(vec![note("thread:a", 2)]))
        .await
        .unwrap();
    let after = take(&mut stream, 1).await;
    assert_eq!(
        (after[0].sequence, after[0].event.id.as_str()),
        (1, "event:thread:a:2")
    );
}

#[tokio::test]
async fn a_repeated_prompt_is_stored_once_and_read_back_whole() {
    let harness = Harness::new().await;
    let subagent = |n: u32, prompt: &str| {
        event(json!({
            "id": format!("event:{n}"),
            "threadId": "thread:a",
            "occurredAt": "2026-12-21T10:00:00.000Z",
            "type": "subagent.updated",
            "payload": {
                "id": "node:1", "threadId": "thread:a", "runId": "run:1",
                "parentNodeId": "node:0", "origin": "provider_native", "createdBy": "agent",
                "driver": "claudeAgent", "providerInstanceId": "claudeAgent",
                "providerThreadId": null, "childThreadId": null, "nativeTaskRef": null,
                "prompt": prompt, "title": null, "model": null, "status": "running",
                "result": null, "startedAt": null, "completedAt": null,
                "updatedAt": "2026-12-21T10:00:00.000Z"
            },
        }))
    };
    // Two at once, then one on its own, then another prompt.
    harness
        .log
        .write(write(vec![
            subagent(1, "look around"),
            subagent(2, "look around"),
        ]))
        .await
        .unwrap();
    harness
        .log
        .write(write(vec![subagent(3, "look around")]))
        .await
        .unwrap();
    harness
        .log
        .write(write(vec![subagent(4, "now fix it")]))
        .await
        .unwrap();
    let prompts = harness
        .column(
            "SELECT json_array(json_extract(payload_json, '$.prompt'), \
             json_extract(payload_json, '$.promptSequence')) FROM orchestration_events",
        )
        .await;
    assert_eq!(
        prompts,
        [
            r#"["look around",null]"#,
            r#"["",1]"#,
            r#"["",1]"#,
            r#"["now fix it",null]"#
        ]
    );
    let mut stream = harness.log.subscribe(Subscription::default());
    let read: Vec<_> = take(&mut stream, 4)
        .await
        .iter()
        .map(|stored| stored.event.body.payload_json().unwrap()["prompt"].clone())
        .collect();
    assert_eq!(
        read,
        ["look around", "look around", "look around", "now fix it"]
    );
}
