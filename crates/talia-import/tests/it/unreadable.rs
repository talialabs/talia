//! One record that cannot be read does not refuse the import: its thread comes
//! at rest by its rows, or stays behind, and the report names it.

use std::sync::Arc;

use talia_import::{Error, Report, Stopped};
use talia_prims::ManualClock;
use talia_shell::ShellReader;
use talia_store::rusqlite::Connection;
use talia_store::{HEAD, Options, StateDir, Store};

use crate::busy::load;
use crate::home::{Home, NOW};
use crate::park::{RUN, add_the_rest, count};

const ASKING: &str = "thread_id = 'parity-asking'";

/// A home in the middle of its work, with one record broken.
async fn broken(table: &str, which: &str, record: &str) -> Home {
    let home = Home::at(HEAD).await;
    let db = home.database();
    load(&db);
    add_the_rest(&db);
    break_record(&db, table, which, record);
    drop(db);
    home
}

fn break_record(db: &Connection, table: &str, which: &str, record: &str) {
    let sql =
        format!("UPDATE orchestration_v2_projection_{table} SET payload_json = ?1 WHERE {which}");
    // The search has nothing to do with records that a trigger cannot read.
    let changed = db.execute(&sql, [record]).unwrap();
    assert!(changed > 0, "{table}");
}

fn open_rows(db: &Connection, thread: &str) -> Vec<&'static str> {
    let open = [
        "runs",
        "run_attempts",
        "nodes",
        "provider_turns",
        "subagents",
        "turn_items",
        "runtime_requests",
    ];
    let mut left: Vec<&str> = { open.into_iter() }
        .filter(|table| {
            let rows = format!(
                "orchestration_v2_projection_{table} WHERE thread_id = '{thread}' AND status IN
                 ('pending', 'queued', 'preparing', 'starting', 'running', 'waiting')"
            );
            count(db, &rows) > 0
        })
        .collect();
    for (table, at_rest) in [
        ("provider_threads", "status != 'active'"),
        ("provider_sessions", "status IN ('stopped', 'error')"),
    ] {
        let rows = format!(
            "orchestration_v2_projection_{table} WHERE thread_id = '{thread}' AND NOT ({at_rest})"
        );
        if count(db, &rows) > 0 {
            left.push(table);
        }
    }
    left
}

/// The ids that the thread list shows.
pub(crate) async fn listed(home: &Home) -> Vec<String> {
    let state = StateDir::new(home.to().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    let clock = Arc::new(ManualClock::at(NOW));
    let reader = ShellReader::new(store.clone(), None, clock);
    let snapshot = reader.thread_snapshot().await;
    store.close().await;
    let snapshot = serde_json::to_value(snapshot.unwrap()).unwrap();
    let threads = snapshot["threads"].as_array().unwrap();
    let mut ids: Vec<String> = { threads.iter() }
        .map(|thread| thread["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

async fn imported(home: &mut Home, case: &str) -> Report {
    let report = home.import().await;
    let report = report.unwrap_or_else(|error| panic!("{case}: {error}"));
    let [thread] = report.unreadable.as_slice() else {
        panic!("{case}: {:?}", report.unreadable);
    };
    let mut expected = vec!["parity-asking", "parity-talk", "parity-tree"];
    if thread.left_out {
        expected.retain(|id| *id != thread.id);
    }
    assert_eq!(listed(home).await, expected, "{case}");
    let mut left = open_rows(&home.imported(), &thread.id);
    if thread.left_out {
        // Of a deleted thread only these count as work.
        left.retain(|table| *table == "runs");
    }
    assert!(left.is_empty(), "{case}: {left:?}");
    // The other app's part of the text comes after the names.
    let text = report.to_string();
    let named = format!("  {} ({}): ", thread.title, thread.id);
    assert!(text.contains(&named), "{case}: {text}");
    // A server that starts on the copy finds nothing to do, and can read what
    // it looks at.
    home.imported_becomes_source();
    let again = home.import().await.unwrap();
    assert_eq!(again.stopped, Stopped::default(), "{case}");
    assert!(
        again.unreadable.is_empty(),
        "{case}: {:?}",
        again.unreadable
    );
    report
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_at_work_comes_at_rest_by_its_rows() {
    for (table, which, kind) in [
        ("runs", "status = 'running'", "turns"),
        ("run_attempts", "status = 'running'", "attempts at a turn"),
        ("nodes", "status = 'running'", "steps"),
        ("provider_turns", "status = 'running'", "turns of the agent"),
        ("provider_sessions", "status = 'ready'", "agent processes"),
        ("provider_threads", "status = 'active'", "agent sessions"),
        ("turn_items", "status = 'running'", "timeline entries"),
        (
            "runtime_requests",
            "status = 'pending'",
            "questions and approvals",
        ),
    ] {
        let mut home = broken(
            table,
            &format!("{ASKING} AND {which}"),
            r#"{"id":"a-secret"}"#,
        )
        .await;
        let report = imported(&mut home, table).await;
        let thread = &report.unreadable[0];
        assert_eq!(thread.id, "parity-asking", "{table}");
        assert!(!thread.left_out, "{table}");
        assert_eq!(thread.records, format!("one of its {kind}"), "{table}");
        // The other threads are stopped as ever, and this one is counted.
        let stopped = report.stopped;
        assert_eq!((stopped.runs, stopped.queued_messages), (2, 1), "{table}");
        assert_eq!(stopped.pull_request_watches, 1, "{table}");
        assert!(!report.to_string().contains("a-secret"), "{report}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_would_break_the_list_stays_behind() {
    for (table, which, record) in [
        ("threads", ASKING, "{}"),
        ("threads", ASKING, "no JSON"),
        ("provider_threads", ASKING, "no JSON"),
        // Its rows cannot be put to rest: an index reads the record.
        ("runs", ASKING, "no JSON"),
        // Recovery has no use for this one.
        ("messages", ASKING, "no JSON"),
    ] {
        let mut home = broken(table, which, record).await;
        let report = imported(&mut home, table).await;
        let thread = &report.unreadable[0];
        assert!(thread.left_out, "{table}");
        let text = report.to_string();
        assert!(text.contains("The other app still has them:"), "{text}");
    }
}

/// One such thread, and the list would show none.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_thread_that_would_break_the_list_stays_behind() {
    const IDLE: &str = "thread_id = 'parity-tree'";
    for (table, record, records) in [
        ("threads", "{}", "its own record"),
        ("runs", "no JSON", "one of its turns"),
        ("messages", "no JSON", "one of its messages"),
        ("provider_threads", "no JSON", "one of its agent sessions"),
        ("provider_sessions", "no JSON", "one of its agent processes"),
    ] {
        let mut home = Home::at(HEAD).await;
        {
            let db = home.database();
            load(&db);
            break_record(&db, table, IDLE, record);
        }
        let report = imported(&mut home, table).await;
        let thread = &report.unreadable[0];
        assert_eq!((thread.id.as_str(), thread.left_out), ("parity-tree", true));
        assert_eq!(thread.records, records, "{table}");
        assert_eq!(report.threads, 2, "{table}");
    }
}

/// It is not in the list of the other app either.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_deleted_long_ago_is_not_named() {
    let home = broken("runs", &format!("run_id = '{RUN}'"), "{}").await;
    let deleted = "UPDATE orchestration_v2_projection_threads
         SET deleted_at = updated_at,
             payload_json = json_set(payload_json, '$.deletedAt', updated_at)
         WHERE thread_id = 'parity-tree'";
    home.database().execute(deleted, []).unwrap();
    let report = home.import().await.unwrap();
    assert_eq!(report.unreadable, []);
}

/// What a thread waits for or offers is ended after recovery, which has nothing
/// to do in this one.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_thread_waits_for_ends_by_its_rows_too() {
    let mut home = broken("runs", &format!("run_id = '{RUN}'"), "{}").await;
    let report = imported(&mut home, "waiting").await;
    let thread = &report.unreadable[0];
    assert_eq!(
        (thread.id.as_str(), thread.left_out),
        ("parity-tree", false)
    );
    let stopped = report.stopped;
    assert_eq!(stopped.delegated_tasks, 1);
    assert_eq!(stopped.pull_request_watches, 1);
    assert_eq!(stopped.guest_links, 1);
    assert_eq!(stopped.limit_notes, 1);
}

/// The threads are not to blame when nothing can be written.
#[tokio::test(flavor = "multi_thread")]
async fn another_failure_refuses_the_import() {
    let home = Home::at(HEAD).await;
    {
        let db = home.database();
        load(&db);
        db.execute_batch(
            "CREATE TRIGGER no_more BEFORE INSERT ON orchestration_events
             BEGIN SELECT RAISE(ABORT, 'no more'); END",
        )
        .unwrap();
    }
    let error = home.import().await.unwrap_err();
    assert!(matches!(error, Error::Park(_)), "{error}");
    assert!(!home.to().join("userdata").exists());
}
