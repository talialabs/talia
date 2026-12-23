//! What a write takes from the read tables over its own events.

use serde_json::{Value, json};
use talia_kernel::{EventSink, Write};
use talia_model::*;

use crate::harness::{Harness, commit, id};
use crate::records::*;

async fn write(h: &Harness, write: Write) -> Vec<Value> {
    let written = h.log.write(write).await.unwrap();
    written
        .events
        .iter()
        .map(|stored| stored.event.body.payload_json().unwrap())
        .collect()
}

fn one(event: Event) -> Write {
    Write {
        events: vec![event],
        ..Write::default()
    }
}

fn with(mut record: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        record[key] = value.clone();
    }
    record
}

#[tokio::test]
async fn a_delegated_completion_is_merged_into_the_stored_run() {
    let h = Harness::new().await;
    let cohort = json!({
        "disposition": "open",
        "nextGeneration": 2,
        "delivery": null,
    });
    h.seed_run(&run("run:1", "thread:a", "completed", "attempt:1"))
        .await;
    let stale = with(
        run("run:1", "thread:a", "running", "attempt:1"),
        json!({"delegatedCompletion": cohort}),
    );
    let event = || about("thread:a", "event:1", "run.updated", &stale);

    let mut merged = one(event());
    merged.delegated_completion_only = true;
    let written = write(&h, merged).await;
    assert_eq!(written[0]["status"], "completed");
    assert_eq!(written[0]["delegatedCompletion"], cohort);

    let mut wanted = commit("command:1", "thread:a", vec![event()]);
    wanted.events[0].id = id("event:2");
    wanted.delegated_completion_only_run = Some(id("run:2"));
    let other_run = h.log.commit_command(wanted).await.unwrap();
    let payload = other_run.events[0].event.body.payload_json().unwrap();
    assert_eq!(payload["status"], "running");
}

#[tokio::test]
async fn a_cancellation_of_an_answered_request_is_left_out() {
    let h = Harness::new().await;
    let live = json!({"type": "live", "providerSessionId": "session:1"});
    let pending = runtime_request("request:1", "node:1", "pending", live.clone());
    let cancelled = with(pending.clone(), json!({"status": "cancelled"}));
    let events = || {
        vec![
            about("thread:a", "event:1", "runtime-request.updated", &cancelled),
            about(
                "thread:a",
                "event:2",
                "node.updated",
                &node("node:1", "thread:a", "cancelled"),
            ),
            about(
                "thread:a",
                "event:3",
                "turn-item.updated",
                &user_input_item("item:1", "thread:a", "request:1", "cancelled"),
            ),
            about(
                "thread:a",
                "event:4",
                "node.updated",
                &node("node:9", "thread:a", "cancelled"),
            ),
        ]
    };
    let guarded = || Write {
        events: events(),
        guard_pending_request_cancellations: true,
        ..Write::default()
    };

    h.seed_runtime_request("thread:a", &pending).await;
    assert_eq!(write(&h, guarded()).await.len(), 4);

    let resolved = with(pending.clone(), json!({"status": "resolved"}));
    h.seed_runtime_request("thread:a", &resolved).await;
    let mut late = guarded();
    for (n, event) in (5..).zip(&mut late.events) {
        event.id = id(&format!("event:{n}"));
    }
    let written = write(&h, late).await;
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["id"], "node:9");
}

#[tokio::test]
async fn a_recorded_answer_survives_a_report_without_one() {
    let h = Harness::new().await;
    let not_resumable = json!({"type": "message"});
    let resolved = runtime_request("request:1", "node:1", "resolved", not_resumable);
    let answered = with(resolved.clone(), json!({"answers": {"b": "2", "a": "1"}}));
    h.seed_runtime_request("thread:a", &answered).await;
    let answer = json!({"requestId": "request:1", "answers": {}, "attachmentsByQuestionId": {}});
    let item = user_input_item("item:1", "thread:a", "request:1", "completed");
    let with_answer = with(item.clone(), json!({"questionAnswer": answer}));
    h.seed_turn_item("item:1", "thread:a", &with_answer).await;

    let events = vec![
        about("thread:a", "event:1", "runtime-request.updated", &resolved),
        about("thread:a", "event:2", "turn-item.updated", &item),
    ];
    let written = write(
        &h,
        Write {
            events,
            ..Write::default()
        },
    )
    .await;

    assert_eq!(written[0]["answers"].to_string(), r#"{"b":"2","a":"1"}"#);
    let expected: TurnItem = typed(&with_answer);
    let expected: Value = serde_json::from_str(&stored_form(&expected)).unwrap();
    assert_eq!(written[1]["questionAnswer"], expected["questionAnswer"]);
}

#[tokio::test]
async fn an_older_snapshot_of_a_run_keeps_the_newer_usage() {
    let h = Harness::new().await;
    let thread = provider_thread("provider-thread:1", "thread:a", "n1");
    let newer = with(
        thread.clone(),
        json!({"contextUsage": {"usedTokens": 7}, "updatedAt": "2026-12-21T11:00:00.000Z"}),
    );
    h.seed_provider_thread(&newer).await;
    let older = with(thread.clone(), json!({"contextUsage": {"usedTokens": 1}}));
    let report = |n: u32, payload: &Value| {
        let id = format!("event:{n}");
        about("thread:a", &id, "provider-thread.updated", payload)
    };
    let of_a_run = |n, payload| {
        let mut event = report(n, payload);
        event.draft.run_id = Some(id("run:1"));
        event
    };

    // A report that no run made is taken as it is.
    let written = write(&h, one(report(1, &older))).await;
    assert_eq!(written[0]["contextUsage"]["usedTokens"], 1);

    let written = write(&h, one(of_a_run(2, &older))).await;
    assert_eq!(written[0]["contextUsage"]["usedTokens"], 7);
    assert_eq!(written[0]["updatedAt"], "2026-12-21T11:00:00.000Z");

    let later = with(
        older.clone(),
        json!({"updatedAt": "2026-12-21T12:00:00.000Z"}),
    );
    let written = write(&h, one(of_a_run(3, &later))).await;
    assert_eq!(written[0]["contextUsage"]["usedTokens"], 1);

    let mut kept = one(report(4, &later));
    kept.keep_stored_context_usage = true;
    let written = write(&h, kept).await;
    assert_eq!(written[0]["contextUsage"]["usedTokens"], 7);
    assert_eq!(written[0]["updatedAt"], "2026-12-21T12:00:00.000Z");
}

#[tokio::test]
async fn usage_between_two_summaries_keeps_what_fills_the_window() {
    let h = Harness::new().await;
    let turn = |usage: Value| {
        json!({
            "id": "provider-turn:1", "providerThreadId": "provider-thread:1",
            "nodeId": "node:1", "runAttemptId": "attempt:1", "nativeTurnRef": null,
            "ordinal": 1, "status": "running", "startedAt": null, "completedAt": null,
            "tokenUsage": usage,
        })
    };
    let entry = |kind: &str, tokens: u64| json!({"kind": kind, "tokens": tokens});
    let used = |tokens: u64| json!({"usedTokens": tokens, "updatedAt": "2026-12-23T10:00:00.000Z"});
    let report = |n: u32, usage: Value| {
        let id = format!("event:{n}");
        let mut event = about("thread:a", &id, "provider-turn.updated", &turn(usage));
        event.draft.driver = Some(crate::harness::id("claudeAgent"));
        one(event)
    };
    let measured = with(
        used(100),
        json!({"breakdown": [entry("system_prompt", 30), entry("messages", 70)]}),
    );
    h.seed_provider_turn("thread:a", &turn(measured)).await;

    let written = write(&h, report(1, used(130))).await;
    let expected = json!([entry("system_prompt", 30), entry("messages", 100)]);
    assert_eq!(written[0]["tokenUsage"]["breakdown"], expected);

    // Less than the rest alone: the split no longer holds.
    let written = write(&h, report(2, used(10))).await;
    assert_eq!(written[0]["tokenUsage"]["breakdown"], json!([]));

    // An empty split stays empty.
    let emptied = with(used(100), json!({"breakdown": []}));
    let written = write(&h, report(3, emptied)).await;
    assert_eq!(written[0]["tokenUsage"]["breakdown"], json!([]));
}
