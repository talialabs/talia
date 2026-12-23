//! A thread that was moving to another machine stays here: the move ends in the
//! copy, so that a server on it has nothing to take up, asks the other machine
//! for nothing and starts no turn. The other server goes on with its own.

use serde_json::{Value, json};
use talia_import::{MovedThread, Report};
use talia_store::HEAD;
use talia_store::rusqlite::{Connection, params};

use crate::busy::{insert, load};
use crate::home::{Home, contents};
use crate::park::count;
use crate::unreadable::listed;

const AT: &str = "2026-12-22T02:59:00.000Z";
const RUN: &str = "run:thread:parity-tree:ordinal:1";
const THREADS: [&str; 3] = ["parity-asking", "parity-talk", "parity-tree"];

fn moving(state: &str) -> Value {
    let mut handoff = json!({
        "state": state, "handoffId": "move-1", "environmentId": "env-other",
        "label": "Other machine",
    });
    let more = match state {
        "pending" => json!({"continuationPrompt": "Go on.", "acceptedAt": AT}),
        "departing" => json!({"continuationPrompt": "Go on."}),
        "departed" => json!({"threadId": "thread:import:there"}),
        "failed" => json!({"lastError": "It was away."}),
        _ => json!({}),
    };
    let fields = handoff.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    handoff
}

fn set_handoff(db: &Connection, thread: &str, handoff: &Value) {
    let sql = "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.handoff', json(?2)) WHERE thread_id = ?1";
    let changed = db
        .execute(sql, params![thread, handoff.to_string()])
        .unwrap();
    assert_eq!(changed, 1);
}

/// The request of an agent to move, in `parity-tree`.
fn request(db: &Connection, status: &str) {
    let mut card = json!({
        "id": "turn-item:move", "threadId": "parity-tree", "runId": RUN, "nodeId": null,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": 900, "status": "waiting", "title": "Move this thread",
        "startedAt": AT, "completedAt": null, "updatedAt": AT, "type": "handoff_request",
        "handoffStatus": status,
    });
    if status == "accepted" {
        card["status"] = json!("completed");
        card["completedAt"] = json!(AT);
        card["acceptedEnvironmentId"] = json!("env-other");
        card["acceptedLabel"] = json!("Other machine");
        card["acceptedHandoffId"] = json!("move-1");
    }
    insert(
        db,
        "orchestration_v2_projection_turn_items",
        &json!({
            "turn_item_id": "turn-item:move", "thread_id": "parity-tree", "run_id": RUN,
            "ordinal": 900, "type": "handoff_request", "status": card["status"],
            "updated_at": AT, "payload_json": card.to_string(),
        }),
    );
}

async fn home_with(change: impl FnOnce(&Connection)) -> Home {
    let home = Home::at(HEAD).await;
    let db = home.database();
    load(&db);
    change(&db);
    drop(db);
    home
}

fn payload(db: &Connection, table: &str, which: &str) -> Value {
    let sql = format!("SELECT payload_json FROM orchestration_v2_projection_{table} WHERE {which}");
    let text: String = db.query_row(&sql, [], |row| row.get(0)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn handoff(db: &Connection, thread: &str) -> Value {
    payload(db, "threads", &format!("thread_id = '{thread}'"))["handoff"].clone()
}

/// What a server takes up or starts by itself when it comes up on the copy:
/// talia-handoff looks for the first, the workers for the others.
fn nothing_to_take_up(db: &Connection, case: &str) {
    for nothing in [
        "orchestration_v2_projection_threads
         WHERE payload_json ->> '$.handoff.state' IN ('pending', 'departing')",
        "orchestration_v2_projection_runs
         WHERE status IN ('queued', 'preparing', 'starting', 'running', 'waiting')",
        "orchestration_v2_effect_outbox WHERE status IN ('pending', 'running')",
        "orchestration_v2_projection_messages
         WHERE payload_json ->> '$.text' LIKE '%the move failed%'",
        "peer_environment_links",
    ] {
        assert_eq!(count(db, nothing), 0, "{case}: {nothing}");
    }
}

fn thread(id: &str, db: &Connection) -> MovedThread {
    let sql = "SELECT title FROM orchestration_v2_projection_threads WHERE thread_id = ?1";
    MovedThread {
        id: id.to_owned(),
        title: db.query_row(sql, [id], |row| row.get(0)).unwrap(),
        label: "Other machine".to_owned(),
    }
}

/// The move of `id` has ended as a failed one, and the report says so.
async fn ended(home: &Home, report: &Report, id: &str, case: &str) {
    let db = home.imported();
    let failed = handoff(&db, id);
    assert_eq!(failed["state"], "failed", "{case}: {failed}");
    assert_eq!(failed["handoffId"], "move-1", "{case}");
    assert_eq!(failed["environmentId"], "env-other", "{case}");
    assert_eq!(failed["label"], "Other machine", "{case}");
    let why = failed["lastError"].as_str().unwrap();
    assert!(why.contains("look on Other machine"), "{case}: {why}");
    let fields: Vec<&String> = failed.as_object().unwrap().keys().collect();
    assert_eq!(fields.len(), 5, "{case}: {fields:?}");
    assert_eq!(report.moves_stopped, [thread(id, &db)], "{case}");
    assert_eq!(report.moved_away, [], "{case}");
    let text = report.to_string();
    let named = format!("  {} (to Other machine)", thread(id, &db).title);
    assert!(text.contains("being moved to another machine"), "{text}");
    assert!(text.contains(&named), "{case}: {text}");
    nothing_to_take_up(&db, case);
    drop(db);
    assert_eq!(listed(home).await, THREADS, "{case}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_under_way_ends_and_starts_nothing() {
    let confirming = || {
        let mut handoff = moving("departing");
        handoff["confirmingImport"] = json!(true);
        handoff["sentBundle"] = json!({"attachmentId": "a", "branch": null, "tip": "1",
            "snapshot": "2"});
        handoff["sentScratch"] = json!("b");
        handoff
    };
    for (case, id, state) in [
        // It waits for the turn that runs.
        ("pending", "parity-talk", moving("pending")),
        ("pending, turn over", "parity-tree", moving("pending")),
        ("departing", "parity-tree", moving("departing")),
        ("confirming import", "parity-tree", confirming()),
    ] {
        let home = home_with(|db| set_handoff(db, id, &state)).await;
        let before = contents(&home.from());
        let messages = count(&home.database(), "orchestration_v2_projection_messages");
        let report = home.import().await.unwrap();
        ended(&home, &report, id, case).await;
        let db = home.imported();
        assert_eq!(
            count(&db, "orchestration_v2_projection_messages"),
            messages,
            "{case}"
        );
        assert_eq!(contents(&home.from()), before, "{case}: the source");
    }
}

/// The sweep of the server passes an archived thread by and takes its move up
/// when it is unarchived.
#[tokio::test(flavor = "multi_thread")]
async fn the_move_of_an_archived_thread_ends_too() {
    let home = home_with(|db| {
        set_handoff(db, "parity-tree", &moving("departing"));
        let archive = "UPDATE orchestration_v2_projection_threads
             SET archived_at = ?1, payload_json = json_set(payload_json, '$.archivedAt', ?1)
             WHERE thread_id = 'parity-tree'";
        db.execute(archive, [AT]).unwrap();
    })
    .await;
    let report = home.import().await.unwrap();
    assert_eq!(report.moves_stopped.len(), 1);
    let db = home.imported();
    assert_eq!(handoff(&db, "parity-tree")["state"], "failed");
    nothing_to_take_up(&db, "archived");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_request_that_was_accepted_says_that_the_move_failed() {
    let home = home_with(|db| {
        set_handoff(db, "parity-tree", &moving("departing"));
        request(db, "accepted");
    })
    .await;
    let report = home.import().await.unwrap();
    ended(&home, &report, "parity-tree", "accepted").await;
    let db = home.imported();
    let card = payload(&db, "turn_items", "turn_item_id = 'turn-item:move'");
    assert_eq!(card["handoffStatus"], "accepted");
    assert_eq!(card["failure"], handoff(&db, "parity-tree")["lastError"]);
}

/// Nothing goes on with these: a finished move, a failed one, and a request
/// that nobody has answered.
#[tokio::test(flavor = "multi_thread")]
async fn what_waits_for_nothing_stays_as_it_is() {
    for state in ["departed", "failed"] {
        let home = home_with(|db| set_handoff(db, "parity-tree", &moving(state))).await;
        let report = home.import().await.unwrap();
        let db = home.imported();
        assert_eq!(handoff(&db, "parity-tree"), moving(state));
        assert_eq!(report.moves_stopped, [], "{state}");
        let text = report.to_string();
        assert!(!text.contains("being moved"), "{text}");
        if state == "departed" {
            assert_eq!(report.moved_away, [thread("parity-tree", &db)]);
            assert!(text.contains("had moved to another machine"), "{text}");
        } else {
            assert_eq!(report.moved_away, []);
        }
    }
    let home = home_with(|db| request(db, "pending")).await;
    let report = home.import().await.unwrap();
    let db = home.imported();
    let card = payload(&db, "turn_items", "turn_item_id = 'turn-item:move'");
    assert_eq!(card["handoffStatus"], "pending");
    assert_eq!(report.moves_stopped, []);
    nothing_to_take_up(&db, "asked");
}

/// Where the records of the thread cannot be read, by its rows.
#[tokio::test(flavor = "multi_thread")]
async fn the_move_of_a_thread_that_cannot_be_read_ends_by_its_rows() {
    let home = home_with(|db| {
        set_handoff(db, "parity-asking", &moving("pending"));
        let broken = "UPDATE orchestration_v2_projection_turn_items SET payload_json = '{}'
             WHERE status = 'running'";
        assert!(db.execute(broken, []).unwrap() > 0);
    })
    .await;
    let report = home.import().await.unwrap();
    let [unread] = report.unreadable.as_slice() else {
        panic!("{:?}", report.unreadable);
    };
    assert_eq!(
        (unread.id.as_str(), unread.left_out),
        ("parity-asking", false)
    );
    ended(&home, &report, "parity-asking", "unreadable").await;
}

/// Recovery passes over a deleted thread, and every open run counts as work.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_thread_is_left_with_no_open_run() {
    let home = home_with(|db| {
        let delete = "UPDATE orchestration_v2_projection_threads
             SET deleted_at = ?1, payload_json = json_set(payload_json, '$.deletedAt', ?1)
             WHERE thread_id = 'parity-talk'";
        db.execute(delete, [AT]).unwrap();
        set_handoff(db, "parity-talk", &moving("departing"));
    })
    .await;
    let report = home.import().await.unwrap();
    assert_eq!(report.moves_stopped, []);
    let db = home.imported();
    let open = "orchestration_v2_projection_runs WHERE thread_id = 'parity-talk'
         AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting')";
    assert_eq!(count(&db, open), 0);
}
