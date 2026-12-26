//! What goes on in the other server has ended in the copy. `busy.json` holds
//! the rows of a home in the middle of its work, which upstream's own server
//! wrote (`upstream/prove --record`); the rest is added here.

use serde_json::{Value, json};
use talia_import::Stopped;
use talia_store::HEAD;
use talia_store::rusqlite::{Connection, params};

use crate::busy::{insert, load};
use crate::home::Home;

const AT: &str = "2026-12-22T02:59:00.000Z";
pub const RUN: &str = "run:thread:parity-tree:ordinal:1";

/// Work that a scripted agent does not get a server to do.
pub fn add_the_rest(db: &Connection) {
    let watch = json!({
        "startedAt": AT, "headSha": null, "failedChecks": [], "passed": false,
        "passedChecks": [], "remarksThrough": AT, "remarkIds": [], "conflicting": false,
        "wakes": 0,
    });
    let set = json!({
        "pullRequests": [{
            "host": "github.com", "repository": "a/b", "number": 1,
            "url": "https://github.com/a/b/pull/1", "source": "agent", "linkedAt": AT,
            "snapshot": null, "stack": null, "watch": watch,
        }],
        "guestShare": {
            "id": "0f8fad5b-d9cb-469f-a165-70867728950e", "host": "guest.invalid",
            "createdAt": AT, "expiresAt": "2027-12-22T02:59:00.000Z", "guestName": null,
            "messages": [],
        },
        "limitRecovery": {"runId": RUN, "resetAt": "2026-12-22T05:00:00.000Z", "autoResume": true},
        "titleRegeneration": {"requestId": "command:title", "startedAt": AT},
        "rollbackRequestId": "command:back",
    });
    let patch = "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_patch(payload_json, ?1) WHERE thread_id = 'parity-tree'";
    db.execute(patch, [set.to_string()]).unwrap();
    let cohort = json!({"delegatedCompletion":
        {"disposition": "open", "nextGeneration": 1, "delivery": null}});
    let patch = "UPDATE orchestration_v2_projection_runs
         SET payload_json = json_set(json_patch(payload_json, ?1),
             '$.delegatedCompletion.delivery', json('null')) WHERE run_id = ?2";
    db.execute(patch, params![cohort.to_string(), RUN]).unwrap();

    let task = json!({
        "id": "node:task", "threadId": "parity-tree", "runId": RUN, "parentNodeId": "node:parent",
        "origin": "app_owned", "createdBy": "agent", "driver": "claudeAgent",
        "providerInstanceId": "claudeAgent", "providerThreadId": null,
        "childThreadId": "parity-talk", "nativeTaskRef": null, "prompt": "Look", "title": null,
        "model": null, "completionWake": "always",
        "completionDelivery": {"state": "pending", "observedByRunId": null},
        "status": "running", "result": null, "startedAt": AT, "completedAt": null,
        "updatedAt": AT,
    });
    insert(
        db,
        "orchestration_v2_projection_subagents",
        &json!({
            "subagent_id": "node:task", "thread_id": "parity-tree", "run_id": RUN,
            "parent_node_id": "node:parent", "provider": "claudeAgent",
            "child_thread_id": "parity-talk", "origin": "app_owned", "status": "running",
            "started_at": AT, "updated_at": AT, "payload_json": task, "driver": "claudeAgent",
            "provider_instance_id": "claudeAgent", "completion_delivery_state": "pending",
        }),
    );
    // A message into a turn that ended before the agent read it.
    db.execute(
        "INSERT INTO orchestration_v2_projection_turn_items
           (turn_item_id, thread_id, run_id, node_id, provider_thread_id, ordinal, type, status,
            updated_at, payload_json)
         SELECT 'turn-item:steer', thread_id, run_id, node_id, provider_thread_id, ordinal + 50,
                type, 'pending', updated_at,
                json_set(payload_json, '$.id', 'turn-item:steer', '$.status', 'pending',
                         '$.inputIntent', 'steer', '$.ordinal', ordinal + 50,
                         '$.completedAt', json('null'))
         FROM orchestration_v2_projection_turn_items
         WHERE thread_id = 'parity-tree' AND type = 'user_message'",
        [],
    )
    .unwrap();
    insert(
        db,
        "orchestration_v2_effect_outbox",
        &json!({
            "effect_id": "effect:back", "command_id": "command:back", "thread_id": "parity-tree",
            "effect_type": "provider-thread.rollback", "payload_json": "{}", "status": "pending",
            "available_at": AT, "created_at": AT, "updated_at": AT,
        }),
    );
    insert(
        db,
        "workflow_runs",
        &json!({
            "run_id": "workflow:1", "workflow": "nightly", "version": 1, "engine_tag": "a",
            "idempotency_key": "key", "title": "Nightly", "status": "running", "started_at": AT,
            "updated_at": AT,
        }),
    );
    insert(
        db,
        "auth_sessions",
        &json!({
            "session_id": "session:1", "subject": "me", "scopes": "[]", "method": "cookie",
            "client_label": "a-signed-in-browser", "issued_at": AT, "expires_at": AT,
        }),
    );
}

pub fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM {sql}"), [], |row| row.get(0))
        .unwrap()
}

fn payload(db: &Connection, table: &str, id: &str) -> Value {
    let text: String = db
        .query_row(
            &format!("SELECT payload_json FROM orchestration_v2_projection_{table} WHERE {id}"),
            [],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_ran_goes_on() {
    let mut home = Home::at(HEAD).await;
    {
        let db = home.database();
        load(&db);
        add_the_rest(&db);
    }
    let report = home.import().await.unwrap();
    assert_eq!(
        report.stopped,
        Stopped {
            runs: 2,
            queued_messages: 1,
            unread_messages: 1,
            delegated_tasks: 1,
            scheduled_tasks: 1,
            pull_request_watches: 1,
            guest_links: 1,
            limit_notes: 1,
            workflow_runs: 1,
            effects: 1,
        }
    );
    let db = home.imported();
    let open = "status IN ('queued', 'preparing', 'starting', 'running', 'waiting', 'pending')";
    for table in [
        "runs",
        "run_attempts",
        "provider_turns",
        "subagents",
        "nodes",
    ] {
        let table = format!("orchestration_v2_projection_{table}");
        assert_eq!(count(&db, &format!("{table} WHERE {open}")), 0, "{table}");
    }
    for nothing in [
        "orchestration_v2_effect_outbox WHERE status IN ('pending', 'running')",
        "orchestration_v2_projection_provider_sessions WHERE status NOT IN ('stopped', 'error')",
        "orchestration_v2_projection_turn_items WHERE status = 'pending'",
        "scheduled_tasks WHERE enabled = 1 OR next_run_at IS NOT NULL",
        "workflow_runs WHERE ended_at IS NULL",
        "auth_sessions",
    ] {
        assert_eq!(count(&db, nothing), 0, "{nothing}");
    }
    let thread = payload(&db, "threads", "thread_id = 'parity-tree'");
    for ended in ["guestShare", "limitRecovery", "titleRegeneration"] {
        assert_eq!(thread[ended], Value::Null, "{ended}");
    }
    let link = &thread["pullRequests"][0];
    assert!(link.get("watch").is_none(), "{link}");
    assert_eq!(link["endedWatch"]["wakes"], 0);
    assert!(link["endedWatch"]["stoppedAt"].is_string());
    assert_eq!(thread["rollbackFailure"]["requestId"], "command:back");
    let run = payload(&db, "runs", &format!("run_id = '{RUN}'"));
    assert_eq!(run["status"], "completed");
    assert_eq!(run["delegatedCompletion"]["disposition"], "disposed");
    let task = payload(&db, "subagents", "subagent_id = 'node:task'");
    assert_eq!(task["completionDelivery"]["state"], "disposed");
    // The threads keep their places in the list.
    let updated = "SELECT updated_at FROM orchestration_v2_projection_threads
         WHERE thread_id = 'parity-tree'";
    let updated: String = db.query_row(updated, [], |row| row.get(0)).unwrap();
    assert_eq!(updated, "2026-12-22T02:58:48.277Z");
    drop(db);
    // Not even in a free page of the file.
    let bytes = std::fs::read(home.to().join("userdata/statev2.sqlite")).unwrap();
    let needle = b"a-signed-in-browser";
    assert!(!bytes.windows(needle.len()).any(|part| part == needle));

    // A server that starts on the copy finds as little to do as this.
    home.imported_becomes_source();
    let again = home.import().await.unwrap();
    assert_eq!(again.stopped, Stopped::default());
}
