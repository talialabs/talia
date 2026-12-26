//! What the log deletes of threads that stay, against upstream's own
//! maintenance (`tests/upstream/prune.mjs`): the same rows at the same times,
//! the same rows left. Then each condition that keeps a row by itself.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::{Phase, assemble};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, EventSink, Subscription};
use talia_log::{Log, LogFeature, Pruned};
use talia_model::Timestamp;
use talia_prims::clock::Sleep;
use talia_prims::{Clock, ManualClock};
use talia_store::rusqlite::params_from_iter;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::harness::{Harness, commit, id, note, take};
use crate::purge::{Host, dump, insert, store_with};

const RECORDED: &str = include_str!("../upstream/expected/prune.json");
const START: i64 = 1_796_860_800_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn env_at(clock: &ManualClock) -> Env {
    Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    }
}

fn iso(millis: i64) -> String {
    Timestamp::from_epoch_millis(millis).unwrap().to_string()
}

async fn execute(store: &Store, sql: &str, values: Vec<Value>) {
    let sql = sql.to_owned();
    let values: Vec<talia_store::rusqlite::types::Value> = { values.into_iter() }
        .map(|value| match value {
            Value::String(text) => text.into(),
            other => other.as_i64().unwrap().into(),
        })
        .collect();
    store
        .write(move |tx| -> Result<(), talia_store::Error> {
            tx.execute(&sql, params_from_iter(values))?;
            Ok(())
        })
        .await
        .unwrap();
}

/// Where a pass is interrupted: its delete of this event fails.
async fn break_at(store: &Store, sequence: i64) {
    let sql = format!(
        "CREATE TRIGGER broken BEFORE DELETE ON orchestration_events
        WHEN old.sequence = {sequence} BEGIN SELECT RAISE(ABORT, 'broken'); END"
    );
    execute(store, &sql, vec![]).await;
}

/// Replays the recording. With `interrupted`, each pass that deletes events
/// first fails at one in the middle of them, as after a crash.
async fn replay(interrupted: bool) {
    let recorded: Value = serde_json::from_str(RECORDED).unwrap();
    let tables = recorded["tables"].as_object().unwrap();
    let (store, _directory) = store_with(&json!([])).await;
    let delete = "DELETE FROM orchestration_v2_projection_metadata";
    execute(&store, delete, vec![]).await;
    let clock = ManualClock::at(START);
    let mut log = Log::new(store.clone(), env_at(&clock));
    let mut expected: Map<String, Value> = dump(&store, tables).await;
    let mut broken = 0;

    for (number, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        let at = Timestamp::parse(step["at"].as_str().unwrap()).unwrap();
        clock.set_millis(at.epoch_millis()).await;
        insert(&store, &step["insert"]).await;
        if let Some(sql) = step["sql"].as_array() {
            let values = sql[1].as_array().unwrap().clone();
            execute(&store, sql[0].as_str().unwrap(), values).await;
        }
        if step["pass"] == true {
            let answer = &step["answer"];
            let gone = step["gone"]["orchestration_events"].as_array();
            if let Some(gone) = gone.filter(|gone| interrupted && gone.len() > 60) {
                broken += 1;
                break_at(&store, gone[gone.len() / 2].as_i64().unwrap()).await;
                log.prune().await.unwrap_err();
                execute(&store, "DROP TRIGGER broken", vec![]).await;
                // As after a restart: nothing of the pass is remembered.
                log = Log::new(store.clone(), env_at(&clock));
            }
            let before = dump(&store, tables).await;
            let counted = log.count_prunable().await.unwrap();
            assert_eq!(dump(&store, tables).await, before, "a count writes nothing");
            let pruned = log.prune().await.unwrap();
            // A purge in between makes the old events of a deleted thread go.
            if step["changed"]["orchestration_v2_legacy_imports"].is_null() {
                assert_eq!(pruned.events, counted.events, "step {number}");
                assert_eq!(pruned.receipts, counted.receipts, "step {number}");
            }
            assert_eq!(pruned.purged, answer["purgedRowCount"]);
            if !interrupted {
                assert_eq!(pruned.events, answer["deletedEventCount"], "step {number}");
                assert_eq!(pruned.receipts, answer["deletedReceiptCount"]);
            }
        }
        if step["effects"] == true {
            let deleted = log.prune_settled_effects().await.unwrap();
            assert_eq!(deleted, step["answer"], "step {number}");
        }
        let found = dump(&store, tables).await;
        if !step["insert"].as_array().unwrap().is_empty() {
            expected = found;
            continue;
        }
        for (table, gone) in step["gone"].as_object().unwrap() {
            let gone: BTreeSet<String> = { gone.as_array().unwrap().iter() }
                .map(Value::to_string)
                .collect();
            let rows = expected[table].as_array_mut().unwrap();
            rows.retain(|row| !gone.contains(&row[0].to_string()));
        }
        expected.extend(step["changed"].as_object().unwrap().clone());
        for table in tables.keys() {
            assert_eq!(found[table], expected[table], "step {number}: {table}");
        }
    }
    assert_eq!(broken, if interrupted { 3 } else { 0 });
}

#[tokio::test]
async fn the_same_rows_stay_as_upstream_leaves() {
    replay(false).await;
}

#[tokio::test]
async fn a_pass_that_was_cut_short_is_finished_by_the_next() {
    replay(true).await;
}

/// A database of a few rows, two days after a pass that saw them all.
struct Old {
    store: Store,
    log: Log,
    _directory: TempDir,
}

const NOW: i64 = START + 20 * DAY;
const MARK: &str = "SELECT last_sequence FROM orchestration_v2_projection_metadata
    WHERE projection_name = 'event-log-prune-mark'";
const PRUNED_THROUGH: &str = "SELECT last_sequence FROM orchestration_v2_projection_metadata
    WHERE projection_name = 'event-log-pruned-through'";

fn row(stream: &str, kind: &str, version: i64, event: &str, payload: &str) -> Value {
    json!(["orchestration_events", {
        "aggregate_kind": kind, "stream_id": stream, "event_type": event, "payload_json": payload,
        "application_event_version": version, "occurred_at": iso(START), "actor_kind": "server",
        "metadata_json": "{}",
    }])
}

fn event(kind: &str, payload: &str) -> Value {
    row("thread:a", "thread", 2, kind, payload)
}

fn number(name: &str, sequence: i64, at: i64) -> Value {
    json!(["orchestration_v2_projection_metadata", {
        "projection_name": name, "schema_version": 2, "last_sequence": sequence,
        "updated_at": iso(at),
    }])
}

impl Old {
    /// Numbers the events from 1 on. `more` are rows of other tables.
    async fn new(mut events: Vec<Value>, more: Vec<Value>, mark: Option<(i64, i64)>) -> Self {
        for (place, event) in events.iter_mut().enumerate() {
            event[1]["sequence"] = json!(place + 1);
            event[1]["event_id"] = json!(format!("event:{place}"));
            event[1]["stream_version"] = json!(place);
        }
        let last = i64::try_from(events.len()).unwrap();
        let (store, directory) = store_with(&json!([])).await;
        let delete = "DELETE FROM orchestration_v2_projection_metadata";
        execute(&store, delete, vec![]).await;
        events.push(number("thread-projections", last, START));
        let (mark, at) = mark.unwrap_or((last, NOW - 2 * DAY));
        events.push(number("event-log-prune-mark", mark, at));
        events.extend(more);
        insert(&store, &json!(events)).await;
        Self {
            log: Log::new(store.clone(), env_at(&ManualClock::at(NOW))),
            store,
            _directory: directory,
        }
    }

    async fn first(&self, sql: &'static str) -> Vec<Value> {
        let read = self
            .store
            .read(move |conn| -> Result<Vec<Value>, talia_store::Error> {
                let mut statement = conn.prepare(sql)?;
                let rows = statement.query_map([], |row| {
                    Ok(match row.get(0)? {
                        talia_store::rusqlite::types::Value::Integer(number) => json!(number),
                        talia_store::rusqlite::types::Value::Text(text) => json!(text),
                        _ => Value::Null,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            });
        read.await.unwrap()
    }

    async fn number(&self, of: &'static str) -> Vec<Value> {
        self.first(of).await
    }

    async fn left(&self) -> Vec<Value> {
        self.first("SELECT sequence FROM orchestration_events ORDER BY sequence")
            .await
    }
}

/// The events left by a pass, by their places from 1 on.
async fn left(events: Vec<Value>) -> Vec<Value> {
    let old = Old::new(events, vec![], None).await;
    old.log.prune().await.unwrap();
    old.left().await
}

/// An event that goes when nothing keeps it.
fn plain() -> Value {
    event("message.updated", "{}")
}

#[tokio::test]
async fn an_old_event_goes_when_a_later_one_of_its_thread_is_there() {
    assert_eq!(left(vec![plain(), plain(), plain()]).await, [json!(3)]);
}

#[tokio::test]
async fn the_last_event_of_each_thread_and_project_stays() {
    let other = row("thread:b", "thread", 2, "message.updated", "{}");
    // A project of the same name is another stream.
    let project = row("thread:a", "project", 2, "project.created", "{}");
    let later = row("thread:a", "project", 2, "project.meta-updated", "{}");
    let events = vec![plain(), plain(), other, project, later];
    assert_eq!(left(events).await, [json!(2), json!(3), json!(5)]);
}

#[tokio::test]
async fn the_creation_of_a_thread_stays() {
    let events = vec![event("thread.created", "{}"), plain(), plain()];
    assert_eq!(left(events).await, [json!(1), json!(3)]);
}

#[tokio::test]
async fn what_a_run_started_with_stays() {
    let running = event("run.updated", r#"{"status":"running"}"#);
    let ended = event("run.updated", r#"{"status":"completed"}"#);
    let other = event("node.updated", r#"{"status":"running"}"#);
    let events = vec![running, ended, other, plain()];
    assert_eq!(left(events).await, [json!(1), json!(4)]);
}

#[tokio::test]
async fn events_from_before_version_2_stay_until_their_thread_is_imported() {
    let first = |stream| row(stream, "thread", 1, "thread.message-appended", "{}");
    let project = || row("imported", "project", 1, "project.created", "{}");
    let events = vec![
        first("imported"),
        first("imported"),
        first("pending"),
        first("pending"),
        first("unknown"),
        first("unknown"),
        project(),
        project(),
    ];
    let import = |thread: &str, at: Value| json!(["orchestration_v2_legacy_imports", { "thread_id": thread, "transcript_imported_at": at, "source_updated_at": "", "shell_imported_at": "" }]);
    let more = vec![
        import("imported", json!(iso(START))),
        import("pending", Value::Null),
    ];
    let old = Old::new(events, more, None).await;
    old.log.prune().await.unwrap();
    let stay: Vec<Value> = (3..=8).map(Value::from).collect();
    assert_eq!(old.left().await, stay);
}

#[tokio::test]
async fn only_receipts_of_imported_old_threads_go() {
    let receipt = |id: &str, kind: &str, thread: &str, command: &str| {
        json!(["orchestration_command_receipts", {
            "command_id": id, "aggregate_kind": kind, "aggregate_id": thread,
            "command_type": command, "accepted_at": iso(START), "result_sequence": 1,
            "status": "accepted",
        }])
    };
    let import = |thread: &str, at: Value| json!(["orchestration_v2_legacy_imports", { "thread_id": thread, "transcript_imported_at": at, "source_updated_at": "", "shell_imported_at": "" }]);
    let more = vec![
        import("imported", json!(iso(START))),
        import("pending", Value::Null),
        receipt("goes", "thread", "imported", "legacy"),
        receipt("not imported yet", "thread", "pending", "legacy"),
        receipt("no import", "thread", "unknown", "legacy"),
        receipt("of a project", "project", "imported", "legacy"),
        receipt("of today", "thread", "imported", "message.dispatch"),
    ];
    let old = Old::new(vec![plain()], more, None).await;
    old.log.prune().await.unwrap();
    let left = old.first("SELECT command_id FROM orchestration_command_receipts ORDER BY rowid");
    let stay = ["not imported yet", "no import", "of a project", "of today"];
    assert_eq!(left.await, stay.map(Value::from));
}

fn holder() -> Value {
    event("subagent.updated", r#"{"prompt":"p"}"#)
}

fn borrower(kind: &str, from: i64) -> Value {
    let payload = json!({ "prompt": "", "promptSequence": from });
    event(kind, &payload.to_string())
}

#[tokio::test]
async fn an_event_whose_prompt_another_shows_stays() {
    // Shown by the last event of the thread, which is old too.
    let events = vec![holder(), plain(), borrower("turn-item.updated", 1)];
    assert_eq!(left(events).await, [json!(1), json!(3)]);
    // Shown only by one that goes.
    let events = vec![holder(), borrower("subagent.updated", 1), plain()];
    assert_eq!(left(events).await, [json!(3)]);

    // Shown by an event from after the mark, with another after it.
    let events = vec![holder(), plain(), borrower("subagent.updated", 1), plain()];
    let old = Old::new(events, vec![], Some((2, NOW - 2 * DAY))).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await, [json!(1), json!(3), json!(4)]);
}

/// While it deletes, somebody writes an event with the prompt of one that was
/// already counted.
#[tokio::test]
async fn a_prompt_that_is_borrowed_meanwhile_stays() {
    let mut events = vec![holder()];
    events.extend((0..120).map(|_| plain()));
    let old = Old::new(events, vec![], None).await;
    let sql = "CREATE TRIGGER meanwhile AFTER DELETE ON orchestration_events
        WHEN old.sequence = 100 BEGIN
          INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version,
            event_type, occurred_at, actor_kind, payload_json, metadata_json,
            application_event_version)
          VALUES ('meanwhile', 'thread', 'thread:a', 999, 'subagent.updated', '', 'server',
            '{\"prompt\":\"\",\"promptSequence\":1}', '{}', 2);
        END";
    execute(&old.store, sql, vec![]).await;
    assert_eq!(old.log.count_prunable().await.unwrap().events, 120);
    // The one that was the last until then stays for the next pass.
    assert_eq!(old.log.prune().await.unwrap().events, 119);
    assert_eq!(old.left().await, [json!(1), json!(121), json!(122)]);
    // A day from now only what this pass found at its start is a day old.
    assert_eq!(old.number(MARK).await, [json!(121)]);
}

/// An event of the thread that cannot be read, written while the pass runs:
/// what it may borrow from stays from then on.
const UNREADABLE: &str = "INSERT INTO orchestration_events (event_id, aggregate_kind,
    stream_id, stream_version, event_type, occurred_at, actor_kind, payload_json,
    metadata_json, application_event_version)
  VALUES ('unreadable', 'thread', 'thread:a', 999, 'subagent.updated', '', 'server', '{oh',
    '{}', 2);";

#[tokio::test]
async fn an_event_that_cannot_be_read_and_is_written_meanwhile_keeps_its_thread() {
    let old = Old::new((0..120).map(|_| plain()).collect(), vec![], None).await;
    let sql = format!(
        "CREATE TRIGGER meanwhile AFTER DELETE ON orchestration_events
        WHEN old.sequence = 100 BEGIN {UNREADABLE} END"
    );
    execute(&old.store, &sql, vec![]).await;
    old.log.prune().await.unwrap();
    // The first page went before anybody could know; nothing older does.
    let stay: Vec<Value> = (1..=70).chain([120, 121]).map(Value::from).collect();
    assert_eq!(old.left().await, stay);
}

/// What is written between the start of a pass and its first delete counts too.
#[tokio::test]
async fn what_is_written_before_the_first_delete_keeps_what_it_needs() {
    let borrower = "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
        stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json,
        application_event_version)
      VALUES ('borrower', 'thread', 'thread:a', 999, 'subagent.updated', '', 'server',
        '{\"prompt\":\"\",\"promptSequence\":1}', '{}', 2);";
    // The thread goes on after it: the last event of each thread is looked at
    // for what it borrows, whenever it was written.
    let later = "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
        stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json,
        application_event_version)
      VALUES ('later', 'thread', 'thread:a', 1000, 'message.updated', '', 'server', '{}',
        '{}', 2);";
    for (written, stay) in [
        (borrower, vec![1, 121, 122]),
        (UNREADABLE, (1..=122).collect()),
    ] {
        let mut events = vec![holder()];
        events.extend((0..119).map(|_| plain()));
        let old = Old::new(events, vec![], None).await;
        // The boundary is the first thing a pass writes, before it reads.
        let sql = format!(
            "CREATE TRIGGER meanwhile AFTER INSERT ON orchestration_v2_projection_metadata
            WHEN new.projection_name = 'event-log-pruned-through' BEGIN {written} {later} END"
        );
        execute(&old.store, &sql, vec![]).await;
        old.log.prune().await.unwrap();
        let stay: Vec<Value> = stay.into_iter().map(Value::from).collect();
        assert_eq!(old.left().await, stay);
    }
}

/// Clients trust the boundary, so it is written before the first event goes.
#[tokio::test]
async fn a_pass_that_was_cut_short_has_said_how_far_it_deletes() {
    let old = Old::new((0..120).map(|_| plain()).collect(), vec![], None).await;
    break_at(&old.store, 30).await;
    old.log.prune().await.unwrap_err();
    // The newest page went, but for the thread's last event.
    assert_eq!(old.left().await.len(), 120 - 49);
    assert_eq!(old.number(PRUNED_THROUGH).await, [json!(120)]);
}

/// What was announced goes, also when the read tables seem to be behind again.
#[tokio::test]
async fn a_boundary_that_was_announced_is_kept() {
    let more = vec![number("event-log-pruned-through", 3, START)];
    let old = Old::new(vec![plain(), plain(), plain(), plain()], more, None).await;
    let behind = "UPDATE orchestration_v2_projection_metadata SET last_sequence = 1
        WHERE projection_name = 'thread-projections'";
    execute(&old.store, behind, vec![]).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await, [json!(4)]);
    assert_eq!(old.number(PRUNED_THROUGH).await, [json!(3)]);
}

#[tokio::test]
async fn events_after_the_mark_or_before_a_day_is_over_stay() {
    let events = || vec![plain(), plain(), plain(), plain()];
    for (mark, at, stay) in [
        // Only what the pass of then saw.
        (2, NOW - DAY, vec![3, 4]),
        (4, NOW - DAY + 1, vec![1, 2, 3, 4]),
        // The clock was set back.
        (4, NOW + DAY, vec![1, 2, 3, 4]),
    ] {
        let old = Old::new(events(), vec![], Some((mark, at))).await;
        old.log.prune().await.unwrap();
        let stay: Vec<Value> = stay.into_iter().map(Value::from).collect();
        assert_eq!(old.left().await, stay, "mark {mark} at {at}");
    }
    // The first pass of a database only sets the mark.
    let old = Old::new(events(), vec![], None).await;
    let delete = "DELETE FROM orchestration_v2_projection_metadata
        WHERE projection_name = 'event-log-prune-mark'";
    execute(&old.store, delete, vec![]).await;
    assert_eq!(old.log.prune().await.unwrap(), Pruned::default());
    assert_eq!(old.left().await.len(), 4);
}

#[tokio::test]
async fn events_the_read_tables_do_not_have_stay() {
    let old = Old::new(vec![plain(), plain(), plain(), plain()], vec![], None).await;
    let behind = "UPDATE orchestration_v2_projection_metadata SET last_sequence = 1
        WHERE projection_name = 'thread-projections'";
    execute(&old.store, behind, vec![]).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await, [json!(2), json!(3), json!(4)]);

    let old = Old::new(vec![plain(), plain()], vec![], None).await;
    let unknown = "DELETE FROM orchestration_v2_projection_metadata
        WHERE projection_name = 'thread-projections'";
    execute(&old.store, unknown, vec![]).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await.len(), 2);
}

/// Upstream's pass fails at such a row. Here it stays, and so does whatever it
/// may need.
#[tokio::test]
async fn what_cannot_be_read_stays() {
    let other = |payload| row("thread:b", "thread", 2, "message.updated", payload);
    let events = vec![
        event("run.updated", "{oh"),
        plain(),
        other("{}"),
        other("{}"),
    ];
    assert_eq!(left(events).await, [json!(1), json!(2), json!(4)]);

    // It may borrow the prompt of any older event of its thread.
    let unread = || event("subagent.updated", "{oh");
    let other = || row("thread:b", "thread", 2, "message.updated", "{}");
    let events = vec![holder(), plain(), unread(), other(), other(), plain()];
    assert_eq!(left(events).await, [1, 2, 3, 5, 6].map(Value::from));

    // The same with the row after the mark.
    let events = vec![holder(), plain(), other(), other(), unread(), plain()];
    let old = Old::new(events, vec![], Some((4, NOW - 2 * DAY))).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await, [1, 2, 4, 5, 6].map(Value::from));

    // And what is newer of such a thread, however many pages that is.
    let mut events = vec![holder(), unread()];
    events.extend((0..120).map(|_| plain()));
    events.extend([other(), other()]);
    let stay: Vec<Value> = (1..=122).chain([124]).map(Value::from).collect();
    assert_eq!(left(events).await, stay);

    let old = Old::new(vec![plain(), plain()], vec![], None).await;
    let undated = "UPDATE orchestration_v2_projection_metadata SET updated_at = 'soon'";
    execute(&old.store, undated, vec![]).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await.len(), 2);
}

#[tokio::test]
async fn effects_stay_that_are_young_failed_open_or_still_counted() {
    let effect = |id: &str, kind: &str, status: &str, done: Value, payload: &str| {
        json!(["orchestration_v2_effect_outbox", {
            "effect_id": id, "command_id": "c", "thread_id": "thread:a", "effect_type": kind,
            "payload_json": payload, "status": status, "available_at": "", "created_at": "",
            "updated_at": "", "completed_at": done,
        }])
    };
    let old = json!(iso(NOW - 7 * DAY - 1));
    let run = |ordinal: i64, status: &str, payload: &str| {
        json!(["orchestration_v2_projection_runs", {
            "run_id": format!("run:{ordinal}"), "thread_id": "thread:a", "ordinal": ordinal,
            "status": status, "payload_json": payload, "provider": "", "requested_at": "",
        }])
    };
    let cleanup = |id: &str, status: &str, done: &Value| {
        effect(id, "terminal.cleanup", status, done.clone(), "{}")
    };
    let goes_on = |id: &str, source: &str| {
        let payload = json!({ "sourceRunId": source }).to_string();
        effect(
            id,
            "provider-runtime.continue",
            "succeeded",
            old.clone(),
            &payload,
        )
    };
    let more = vec![
        cleanup("-done", "succeeded", &old),
        cleanup("-cancelled", "cancelled", &old),
        cleanup("a week", "succeeded", &json!(iso(NOW - 7 * DAY))),
        cleanup("failed", "failed", &old),
        cleanup("pending", "pending", &old),
        cleanup("running", "running", &old),
        cleanup("no date", "succeeded", &Value::Null),
        cleanup("no readable date", "succeeded", &json!("")),
        goes_on("goes on", "run:a"),
        goes_on("-went on", "run:b"),
        run(1, "running", r#"{"restartContinuationOfRunId":"run:a"}"#),
        run(2, "completed", r#"{"restartContinuationOfRunId":"run:b"}"#),
    ];
    let database = Old::new(vec![plain()], more, None).await;
    assert_eq!(database.log.prune_settled_effects().await.unwrap(), 3);
    let ids = "SELECT effect_id FROM orchestration_v2_effect_outbox ORDER BY rowid";
    let stay = [
        "a week",
        "failed",
        "pending",
        "running",
        "no date",
        "no readable date",
        "goes on",
    ];
    assert_eq!(database.first(ids).await, stay.map(Value::from));

    // Nobody knows which run this one goes on from.
    let more = vec![goes_on("goes on", "run:a"), run(1, "running", "{oh")];
    let database = Old::new(vec![plain()], more, None).await;
    assert_eq!(database.log.prune_settled_effects().await.unwrap(), 0);
}

/// Who still asks for what is gone: a command that comes twice, a subscriber
/// that catches up, and the next event of the thread.
#[tokio::test]
async fn the_log_goes_on_after_a_pass() {
    let harness = Harness::with_tables(Arc::new(talia_log::Tables)).await;
    let events = vec![note("thread:a", 1), note("thread:a", 2)];
    let first = harness
        .log
        .commit_command(commit("command:1", "thread:a", events))
        .await;
    let first = first.unwrap();
    let events = vec![note("thread:a", 3)];
    let second = harness
        .log
        .commit_command(commit("command:2", "thread:a", events))
        .await;
    second.unwrap();
    harness.log.prune().await.unwrap();
    harness.clock.advance(Duration::from_secs(24 * 3600)).await;
    assert_eq!(harness.log.prune().await.unwrap().events, 2);

    // It is not carried out again, whatever it says now.
    let again = commit("command:1", "thread:a", vec![note("thread:a", 9)]);
    let again = harness.log.commit_command(again).await.unwrap();
    assert!(!again.committed);
    assert_eq!(again.receipt, first.receipt);
    assert!(again.events.is_empty());
    let receipt = harness.log.receipt(&id("command:1")).await.unwrap();
    assert_eq!(receipt.unwrap(), first.receipt);

    let next = commit("command:3", "thread:a", vec![note("thread:a", 4)]);
    let next = harness.log.commit_command(next).await.unwrap();
    assert_eq!(next.events[0].sequence, 4);
    let mut stream = harness.log.subscribe(Subscription::default());
    let caught_up = take(&mut stream, 2).await;
    let sequences: Vec<i64> = caught_up.iter().map(|event| event.sequence).collect();
    assert_eq!(sequences, [3, 4]);
    let versions = "SELECT stream_version FROM orchestration_events ORDER BY sequence";
    assert_eq!(harness.column(versions).await, ["2", "3"]);
}

/// What a pass kept for another row is walked again by a later one.
#[tokio::test]
async fn what_was_kept_goes_by_a_later_pass_when_it_may() {
    // The thread's last event shows the prompt of the first one.
    let events = vec![holder(), plain(), borrower("turn-item.updated", 1)];
    let old = Old::new(events, vec![], None).await;
    old.log.prune().await.unwrap();
    assert_eq!(old.left().await, [json!(1), json!(3)]);

    // The thread goes on: neither is needed any more.
    let mut next = plain();
    next[1]["sequence"] = json!(4);
    next[1]["event_id"] = json!("event:next");
    next[1]["stream_version"] = json!(4);
    insert(&old.store, &json!([next])).await;
    let projected = "UPDATE orchestration_v2_projection_metadata SET last_sequence = 4
        WHERE projection_name = 'thread-projections'";
    execute(&old.store, projected, vec![]).await;
    let later = Log::new(old.store.clone(), env_at(&ManualClock::at(NOW + DAY)));
    assert_eq!(later.prune().await.unwrap().events, 2);
    assert_eq!(old.left().await, [json!(4)]);
}

/// A clock for a running server's passes that never makes a test wait: each
/// look at it is `STEP` later. The first pass starts at once and no second one
/// does. It ends `rests` rests at once; the one after never, which is where
/// the server is stopped.
struct Hurried {
    rested: Mutex<Vec<Duration>>,
    looks: AtomicU32,
    rests: AtomicU32,
    stuck: AtomicBool,
}

const STEP: Duration = Duration::from_secs(59);

impl Hurried {
    fn new(rests: u32) -> Arc<Self> {
        Arc::new(Self {
            rested: Mutex::default(),
            looks: AtomicU32::new(0),
            rests: AtomicU32::new(rests),
            stuck: AtomicBool::new(false),
        })
    }
}

impl Clock for Hurried {
    fn now_millis(&self) -> i64 {
        NOW
    }

    fn monotonic(&self) -> Duration {
        STEP * self.looks.fetch_add(1, Ordering::SeqCst)
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        match duration.as_secs() {
            60 => Box::pin(std::future::ready(())),
            3600 | 21_600 => Box::pin(std::future::pending()),
            _ => {
                self.rested.lock().unwrap().push(duration);
                let one_less = |left: u32| left.checked_sub(1);
                let left = &self.rests;
                match left.try_update(Ordering::SeqCst, Ordering::SeqCst, one_less) {
                    Ok(_) => Box::pin(std::future::ready(())),
                    Err(_) => {
                        self.stuck.store(true, Ordering::SeqCst);
                        Box::pin(std::future::pending())
                    }
                }
            }
        }
    }
}

thread_local! {
    static LOGGED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct Lines;

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOGGED.with(|logged| logged.borrow_mut().extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Keeps what this thread logs from now on, which is where a test's server
/// runs.
fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(|| Lines)
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
    });
    LOGGED.with(|logged| logged.borrow_mut().clear());
}

fn said() -> Vec<String> {
    let logged = LOGGED.with(|logged| logged.take());
    let logged = String::from_utf8(logged).unwrap();
    let ours = logged.lines().filter(|line| line.contains("talia_log"));
    ours.map(str::to_owned).collect()
}

async fn serve(store: &Store, clock: Arc<Hurried>) -> CancellationToken {
    let host = Host {
        store: store.clone(),
        env: Env {
            clock,
            uuids: Arc::new(CountingUuids::default()),
        },
        effects: Mutex::default(),
    };
    let app = assemble(&[&LogFeature, &host]).unwrap();
    let stop = CancellationToken::new();
    for (phase, _, hook) in &app.start {
        if *phase == Phase::Background {
            hook(stop.clone()).await.unwrap();
        }
    }
    stop
}

impl Old {
    /// The note that a pass leaves when it is through.
    fn passed(&self) -> bool {
        self._directory.path().join("compacted-at-v2").exists()
    }

    /// Runs a server on the database until its first pass is through.
    async fn serve_a_pass(&self) {
        let stop = serve(&self.store, Hurried::new(u32::MAX)).await;
        while !self.passed() {
            tokio::task::yield_now().await;
        }
        stop.cancel();
    }
}

/// A thousand old events of one thread.
async fn long() -> Old {
    Old::new((0..1000).map(|_| plain()).collect(), vec![], None).await
}

#[tokio::test]
async fn a_long_pass_says_that_it_begins_how_far_it_is_and_what_it_did() {
    let old = long().await;
    listen();
    old.serve_a_pass().await;
    let lines = said();
    assert_eq!(old.left().await, [json!(1000)]);
    let (first, rest) = lines.split_first().unwrap();
    let (last, between) = rest.split_last().unwrap();
    assert!(
        first.contains("deleting what the log no longer needs what=\"old events\""),
        "{first}"
    );
    // Every few minutes, which is not every one of the twenty pages.
    assert!(!between.is_empty() && between.len() < 12, "{lines:#?}");
    for line in between {
        assert!(line.contains("still going through the log"), "{line}");
        assert!(line.contains(" percent="), "{line}");
        assert!(line.contains(" deleted="), "{line}");
    }
    assert!(
        last.contains("deleted what the log no longer needs what=\"old events\" rows=999 seconds="),
        "{last}"
    );
}

#[tokio::test]
async fn a_pass_with_nothing_to_do_says_nothing() {
    // One page: a few looks at the clock, which is under five minutes of it.
    let events = (0..20)
        .map(|n| row(&format!("thread:{n}"), "thread", 2, "message.updated", "{}"))
        .collect();
    let old = Old::new(events, vec![], None).await;
    listen();
    old.serve_a_pass().await;
    assert_eq!(said(), Vec::<String>::new());
    assert_eq!(old.left().await.len(), 20);
}

/// Each write is rested for as long as it took, which here is one step of the
/// clock. What was only read is not.
#[tokio::test]
async fn a_pass_rests_as_long_as_it_wrote() {
    let old = long().await;
    let clock = Hurried::new(u32::MAX);
    let stop = serve(&old.store, Arc::clone(&clock)).await;
    while !old.passed() {
        tokio::task::yield_now().await;
    }
    stop.cancel();
    // A thousand events, fifty a write.
    assert_eq!(*clock.rested.lock().unwrap(), vec![STEP; 20]);
}

/// The sweep of deleted threads rests for every one of its writes too.
#[tokio::test]
async fn a_sweep_of_deleted_threads_rests_for_each_write() {
    let deleted = json!(["orchestration_v2_projection_threads", {
        "thread_id": "thread:gone", "project_id": "project", "title": "Its title",
        "deleted_at": iso(START), "created_at": iso(START), "updated_at": iso(START),
        "default_provider": "codex", "runtime_mode": "full-access", "interaction_mode": "default",
        "payload_json": "{}",
    }]);
    let old = Old::new(vec![plain()], vec![deleted], None).await;
    let clock = Hurried::new(u32::MAX);
    let stop = serve(&old.store, Arc::clone(&clock)).await;
    while !old.passed() {
        tokio::task::yield_now().await;
    }
    stop.cancel();
    // Two tombstones of events, a batch of each of eleven tables and of the
    // events, two of effects, the imported marker, those of deleted tool calls and
    // two titles.
    let rested: Duration = clock.rested.lock().unwrap().iter().sum();
    assert_eq!(rested, STEP * 20);
}

/// A pass that takes minutes to find nothing is not silent about it.
#[tokio::test]
async fn a_long_pass_says_how_far_it_is_before_any_row_goes() {
    let events = (0..1000)
        .map(|n| row(&format!("thread:{n}"), "thread", 2, "message.updated", "{}"))
        .collect();
    let old = Old::new(events, vec![], None).await;
    listen();
    old.serve_a_pass().await;
    let lines = said();
    assert_eq!(old.left().await.len(), 1000);
    let (last, between) = lines.split_last().unwrap();
    assert!(!between.is_empty(), "{lines:#?}");
    for line in between {
        assert!(line.contains("what=\"old events\""), "{line}");
        assert!(line.contains("still "), "{line}");
    }
    assert!(
        last.contains("what=\"old events\" rows=0 seconds="),
        "{last}"
    );
}

/// Old events of every kind, old receipts and old events of an imported
/// thread.
async fn mixed() -> Old {
    let mut events = vec![holder(), event("thread.created", "{}")];
    events.extend((0..400).map(|n| {
        let stream = format!("thread:{}", n % 3);
        row(&stream, "thread", 2, "message.updated", "{}")
    }));
    events.extend((0..200).map(|_| row("imported", "thread", 1, "thread.message-appended", "{}")));
    events.push(borrower("turn-item.updated", 1));
    let mut more: Vec<Value> = (0..200)
        .map(|n| {
            json!(["orchestration_command_receipts", {
                "command_id": format!("command:{n}"), "aggregate_kind": "thread",
                "aggregate_id": "imported", "command_type": "legacy",
                "accepted_at": iso(START), "result_sequence": 1, "status": "accepted",
            }])
        })
        .collect();
    more.push(json!(["orchestration_v2_legacy_imports", {
        "thread_id": "imported", "transcript_imported_at": iso(START),
        "source_updated_at": "", "shell_imported_at": "",
    }]));
    Old::new(events, more, None).await
}

async fn everything(old: &Old) -> [Vec<Value>; 3] {
    [
        old.left().await,
        old.first("SELECT command_id FROM orchestration_command_receipts ORDER BY rowid")
            .await,
        old.first(
            "SELECT projection_name || ' ' || last_sequence
            FROM orchestration_v2_projection_metadata ORDER BY projection_name",
        )
        .await,
    ]
}

#[tokio::test]
async fn a_pass_that_a_restart_cut_short_ends_as_one_that_was_not() {
    let uncut = mixed().await;
    uncut.serve_a_pass().await;
    let whole = everything(&uncut).await;
    // Events 1 and 603 and the three threads' last.
    assert!(whole[0].len() < 10 && whole[1].is_empty(), "{whole:?}");

    // Stopped among the old events, among those of the imported thread and
    // among its receipts.
    for rests in [0, 3, 10, 14] {
        let old = mixed().await;
        let clock = Hurried::new(rests);
        let stop = serve(&old.store, Arc::clone(&clock)).await;
        while !clock.stuck.load(Ordering::SeqCst) {
            assert!(!old.passed(), "through after {rests} rests");
            tokio::task::yield_now().await;
        }
        stop.cancel();
        let half = everything(&old).await;
        assert!(half != whole, "after {rests} rests");
        old.serve_a_pass().await;
        assert_eq!(everything(&old).await, whole, "after {rests} rests");
    }
}

/// A minute after the start, then every six hours, also over a restart.
#[tokio::test]
async fn a_pass_runs_every_six_hours_and_effects_every_hour() {
    let directory = TempDir::new().unwrap();
    let options = || Options::new(StateDir::new(directory.path()));
    let clock = ManualClock::at(START);
    let mark = "SELECT updated_at FROM orchestration_v2_projection_metadata
        WHERE projection_name = 'legacy-receipts-through'";
    let start = async |store: &Store| {
        let host = Host {
            store: store.clone(),
            env: env_at(&clock),
            effects: Mutex::default(),
        };
        let app = assemble(&[&LogFeature, &host]).unwrap();
        let stop = CancellationToken::new();
        for (phase, _, hook) in &app.start {
            if *phase == Phase::Background {
                hook(stop.clone()).await.unwrap();
            }
        }
        while clock.sleepers() < 2 {
            tokio::task::yield_now().await;
        }
        stop
    };
    // Whether a pass ran is seen from a number that each one writes again.
    let ran = async |store: &Store| {
        while clock.sleepers() < 2 {
            tokio::task::yield_now().await;
        }
        let read = store.read(move |conn| -> Result<bool, talia_store::Error> {
            Ok(conn.prepare(mark)?.exists([])?)
        });
        let ran = read.await.unwrap();
        let delete = "DELETE FROM orchestration_v2_projection_metadata";
        execute(store, delete, vec![]).await;
        ran
    };
    let pass = |millis: i64| Duration::from_millis(u64::try_from(millis).unwrap());

    let store = Store::open(options()).await.unwrap();
    let stop = start(&store).await;
    clock.advance(pass(59_000)).await;
    assert!(!ran(&store).await);
    clock.advance(pass(1_000)).await;
    assert!(ran(&store).await);
    clock.advance(pass(6 * HOUR - 1_000)).await;
    assert!(!ran(&store).await);
    clock.advance(pass(1_000)).await;
    assert!(ran(&store).await);
    stop.cancel();
    while clock.sleepers() > 0 {
        tokio::task::yield_now().await;
    }
    store.close().await;

    clock.advance(pass(HOUR)).await;
    let store = Store::open(options()).await.unwrap();
    let stop = start(&store).await;
    clock.advance(pass(5 * HOUR - 1_000)).await;
    assert!(!ran(&store).await);
    clock.advance(pass(1_000)).await;
    assert!(ran(&store).await);
    stop.cancel();
    while clock.sleepers() > 0 {
        tokio::task::yield_now().await;
    }
    store.close().await;

    // The clock was set back since the last pass.
    let later = START + 100 * DAY;
    let state = StateDir::new(directory.path());
    std::fs::write(state.path().join("compacted-at-v2"), later.to_string()).unwrap();
    let store = Store::open(options()).await.unwrap();
    let stop = start(&store).await;
    clock.advance(pass(6 * HOUR - 1_000)).await;
    assert!(!ran(&store).await);
    clock.advance(pass(1_000)).await;
    assert!(ran(&store).await);
    stop.cancel();
}
