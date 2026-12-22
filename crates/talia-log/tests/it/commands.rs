//! Receipts: a command is committed once, and a refusal is remembered.

use std::sync::Arc;

use serde_json::json;
use talia_kernel::{
    CancelEffects, EventSink, ReceiptStatus, RejectedCommand, SinkError, Subscription, Write,
};
use talia_log::Tables;

use crate::harness::{Harness, at, commit, event, id, ids, note, take, turn_start};

fn error_cause(error: &SinkError) -> String {
    match error {
        SinkError::Write { cause, .. } | SinkError::Stream { cause, .. } => {
            cause.as_ref().map(ToString::to_string).unwrap_or_default()
        }
    }
}

#[tokio::test]
async fn a_command_is_committed_with_its_receipt_and_effects() {
    let harness = Harness::new().await;
    let mut command = commit(
        "command:1",
        "thread:a",
        vec![note("thread:a", 1), note("thread:a", 2)],
    );
    command.effects = vec![turn_start("effect:command:1:start", "thread:a")];
    let committed = harness.log.commit_command(command).await.unwrap();
    assert!(committed.committed);
    assert_eq!(committed.receipt.result_sequence, 2);
    assert_eq!(committed.receipt.status, ReceiptStatus::Accepted);
    assert_eq!(
        ids(&committed.events),
        ["event:thread:a:1", "event:thread:a:2"]
    );
    assert_eq!(
        harness
            .log
            .receipt(&id("command:1"))
            .await
            .unwrap()
            .as_ref(),
        Some(&committed.receipt)
    );
    let receipts = harness
        .column(
            "SELECT json_array(command_id, aggregate_kind, aggregate_id, command_type, \
             accepted_at, result_sequence, status, error) FROM orchestration_command_receipts",
        )
        .await;
    assert_eq!(
        receipts,
        [
            r#"["command:1","thread","thread:a","thread.visit","2026-12-21T10:00:01.000Z",2,"accepted",null]"#
        ]
    );
    let events = harness
        .column("SELECT json_array(command_id, correlation_id) FROM orchestration_events")
        .await;
    assert_eq!(events, [r#"["command:1","command:1"]"#; 2]);
    let effects = harness
        .column(
            "SELECT json_array(effect_id, command_id, thread_id, effect_type, payload_json, \
             status, attempt_count, available_at, lease_owner, created_at, updated_at, \
             completed_at, last_error) FROM orchestration_v2_effect_outbox",
        )
        .await;
    assert_eq!(
        effects,
        [
            r#"["effect:command:1:start","command:x","thread:a","provider-turn.start","{\"type\":\"provider-turn.start\",\"runId\":\"run:1\"}","pending",0,"1970-01-01T00:00:00.000Z",null,"1970-01-01T00:00:00.000Z","1970-01-01T00:00:00.000Z",null,null]"#
        ]
    );
}

#[tokio::test]
async fn a_repeated_command_id_returns_the_first_result_and_writes_nothing() {
    let harness = Harness::new().await;
    let first = harness
        .log
        .commit_command(commit("command:1", "thread:a", vec![note("thread:a", 1)]))
        .await
        .unwrap();
    let mut stream = harness.log.subscribe(Subscription {
        after_sequence: 1,
        ..Subscription::default()
    });
    let mut again = commit("command:1", "thread:a", vec![note("thread:a", 2)]);
    again.effects = vec![turn_start("effect:again", "thread:a")];
    let second = harness.log.commit_command(again).await.unwrap();
    assert!(!second.committed);
    assert_eq!(second.receipt, first.receipt);
    assert_eq!(ids(&second.events), ["event:thread:a:1"]);
    assert_eq!(second.cancelled_effects, 0);
    assert!(crate::harness::is_waiting(&mut stream));
    assert_eq!(
        harness
            .column("SELECT COUNT(*) FROM orchestration_v2_effect_outbox")
            .await,
        ["0"]
    );
}

#[tokio::test]
async fn a_refusal_is_stored_and_answers_the_retry() {
    let harness = Harness::new().await;
    harness
        .log
        .commit_command(commit("command:1", "thread:a", vec![note("thread:a", 1)]))
        .await
        .unwrap();
    let rejected = |command: &str, error: &str| RejectedCommand {
        command_id: id(command),
        thread_id: id("thread:a"),
        command_type: "message.dispatch",
        rejected_at: at("2026-12-21T10:00:02.000Z"),
        error: error.to_owned(),
    };
    let receipt = harness
        .log
        .commit_rejected(rejected("command:2", "Thread is archived."))
        .await
        .unwrap();
    assert_eq!(receipt.status, ReceiptStatus::Rejected);
    assert_eq!(receipt.result_sequence, 1);
    assert_eq!(receipt.error.as_deref(), Some("Thread is archived."));
    let again = harness
        .log
        .commit_rejected(rejected("command:2", "Another reason."))
        .await
        .unwrap();
    assert_eq!(again, receipt);
    // A command that reuses the id is answered with the refusal.
    let commit = harness
        .log
        .commit_command(commit("command:2", "thread:a", vec![note("thread:a", 2)]))
        .await
        .unwrap();
    assert!(!commit.committed);
    assert_eq!(commit.receipt, receipt);
    assert!(commit.events.is_empty());
    // A refusal never replaces an accepted receipt.
    let kept = harness
        .log
        .commit_rejected(rejected("command:1", "late"))
        .await
        .unwrap();
    assert_eq!(kept.status, ReceiptStatus::Accepted);
}

#[tokio::test]
async fn an_id_of_a_project_command_is_refused() {
    let harness = Harness::new().await;
    harness
        .store
        .exclusive(|conn| -> Result<(), talia_store::Error> {
            Ok(conn.execute_batch(
                "INSERT INTO orchestration_command_receipts VALUES \
                 ('command:p', 'project', 'project:1', '2026-12-21T10:00:00.000Z', 1, \
                  'accepted', NULL, 'project.create')",
            )?)
        })
        .await
        .unwrap();
    let error = harness
        .log
        .commit_command(commit("command:p", "thread:a", vec![note("thread:a", 1)]))
        .await
        .unwrap_err();
    assert_eq!(
        error_cause(&error),
        "Command command:p was already used by a project command."
    );
    assert_eq!(harness.log.receipt(&id("command:p")).await.unwrap(), None);
}

#[tokio::test]
async fn a_command_with_nothing_to_do_writes_nothing() {
    let harness = Harness::new().await;
    let mut command = commit("command:1", "thread:a", Vec::new());
    command.cancel_effects = Some(CancelEffects {
        thread_ids: Vec::new(),
        kinds: vec!["provider-turn.start"],
        reason: "nothing".to_owned(),
    });
    let error = harness.log.commit_command(command).await.unwrap_err();
    assert_eq!(
        error_cause(&error),
        "Command command:1 produced no orchestration events."
    );
    // The receipt went with the rest of the transaction.
    assert_eq!(harness.log.receipt(&id("command:1")).await.unwrap(), None);

    // Effects alone are enough; the receipt then names the thread's last event.
    harness
        .log
        .commit_command(commit("command:2", "thread:a", vec![note("thread:a", 1)]))
        .await
        .unwrap();
    let mut command = commit("command:3", "thread:a", Vec::new());
    command.effects = vec![turn_start("effect:1", "thread:a")];
    let committed = harness.log.commit_command(command).await.unwrap();
    assert!(committed.committed);
    assert_eq!(committed.receipt.result_sequence, 1);

    // So is a command that was allowed to change nothing.
    for first in [true, false] {
        let command = commit("command:4", "thread:a", Vec::new());
        let stored = harness.log.commit_command(command).await.unwrap();
        assert_eq!(stored.committed, first);
        assert_eq!(stored.receipt.result_sequence, 1);
        assert_eq!(stored.receipt.status, ReceiptStatus::Accepted);
    }
}

#[tokio::test]
async fn a_command_cancels_the_unfinished_effects_of_its_threads() {
    let harness = Harness::new().await;
    let mut first = commit("command:1", "thread:a", vec![note("thread:a", 1)]);
    first.effects = vec![
        turn_start("effect:a", "thread:a"),
        turn_start("effect:b", "thread:b"),
        turn_start("effect:c", "thread:c"),
    ];
    harness.log.commit_command(first).await.unwrap();
    let mut second = commit("command:2", "thread:a", vec![note("thread:a", 2)]);
    second.cancel_effects = Some(CancelEffects {
        thread_ids: vec![id("thread:b")],
        kinds: vec!["provider-turn.start", "provider-turn.steer"],
        reason: "Thread deleted.".to_owned(),
    });
    second.effects = vec![turn_start("effect:new", "thread:a")];
    let committed = harness.log.commit_command(second).await.unwrap();
    assert_eq!(committed.cancelled_effects, 2);
    let rows = harness
        .column(
            "SELECT json_array(effect_id, status, last_error, completed_at IS NOT NULL) \
             FROM orchestration_v2_effect_outbox ORDER BY rowid",
        )
        .await;
    assert_eq!(
        rows,
        [
            r#"["effect:a","cancelled","Thread deleted.",1]"#,
            r#"["effect:b","cancelled","Thread deleted.",1]"#,
            r#"["effect:c","pending",null,0]"#,
            r#"["effect:new","pending",null,0]"#,
        ]
    );
}

#[tokio::test]
async fn an_effect_stored_twice_is_one_row() {
    let harness = Harness::new().await;
    for n in 1..=2 {
        let mut command = commit(
            &format!("command:{n}"),
            "thread:a",
            vec![note("thread:a", n)],
        );
        command.effects = vec![turn_start("effect:same", "thread:a")];
        harness.log.commit_command(command).await.unwrap();
    }
    assert_eq!(
        harness
            .column("SELECT COUNT(*) FROM orchestration_v2_effect_outbox")
            .await,
        ["1"]
    );
    let mut stream = harness.log.subscribe(Subscription::default());
    assert_eq!(take(&mut stream, 2).await.len(), 2);
}

#[tokio::test]
async fn an_item_keeps_the_place_reserved_for_it() {
    let h = Harness::new().await;
    let reserve = |item: &str| {
        let (thread, item) = (id("thread:a"), id(item));
        let log = h.log.clone();
        async move { log.reserve_turn_item(&thread, &item, None).await.unwrap() }
    };
    let places = "SELECT turn_item_id || ' ' || ordinal \
        FROM orchestration_v2_turn_item_positions ORDER BY ordinal";

    reserve("item:text").await;
    reserve("item:tool").await;
    reserve("item:text").await;

    let rows = h.column(places).await;
    assert_eq!(rows.len(), 2);
    assert!(rows[0].starts_with("item:text ") && rows[1].starts_with("item:tool "));
    assert_eq!(
        h.column("SELECT COUNT(*) FROM orchestration_events").await,
        ["0"]
    );
}

#[tokio::test]
async fn a_new_item_can_go_ahead_of_its_run() {
    let h = Harness::with_tables(Arc::new(Tables)).await;
    let notice = |n: usize, item: &str| {
        let now = "2026-12-21T10:00:00.000Z";
        event(json!({
            "id": format!("event:{n}"), "threadId": "thread:a", "runId": "run:1",
            "occurredAt": now, "type": "turn-item.updated",
            "payload": {
                "id": item, "threadId": "thread:a", "runId": "run:1", "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": 7, "status": "completed", "title": null,
                "startedAt": now, "completedAt": now, "updatedAt": now,
                "type": "system_notice", "message": item,
            },
        }))
    };
    let items = ["item:prompt", "item:summary", "item:summary"];
    for (n, item) in items.into_iter().enumerate() {
        let first = (item == "item:summary").then(|| (id("run:1"), id(item)));
        let write = Write {
            events: vec![notice(n, item)],
            turn_item_at_run_start: first,
            ..Write::default()
        };
        h.log.write(write).await.unwrap();
    }
    let places = "SELECT turn_item_id || ' ' || ordinal \
        FROM orchestration_v2_turn_item_positions ORDER BY ordinal";
    assert_eq!(h.column(places).await, ["item:summary 0", "item:prompt 1"]);
}
