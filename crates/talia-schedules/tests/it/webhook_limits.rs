//! What keeps a webhook URL from starting more than it should: upstream's
//! tests of the rate limit, the full queue, one request sent twice at once and
//! a held delivery across a restart (`ScheduledTaskService.webhook.test.ts`).

use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts_rpc::ScheduledTaskUpsertInput;
use talia_kernel::{HookAnswer, HookRequest, RelayedDelivery, TaskHooks as _};

use crate::support::{Bench, millis, payload};

const TASK: &str = "scheduled-task:hook";

/// A server with one webhook task, and the token of its URL.
async fn hooked(schedule: Value) -> (Bench, String) {
    let bench = Bench::new("UTC", millis(&json!("2026-10-04T09:00:00.000Z"))).await;
    let input: ScheduledTaskUpsertInput = payload(
        "scheduledTasks.upsert",
        &json!({
            "id": TASK,
            "title": "Review PRs",
            "prompt": "Review this PR: {{body.pull_request.url}}",
            "enabled": true,
            "schedule": schedule,
            "projectId": "project-webhook",
            "workspaceStrategy": { "type": "root" },
            "modelSelection": { "instanceId": "codex", "model": "gpt-5.4" },
            "runtimeMode": "full-access",
            "interactionMode": "default",
        }),
    );
    let saved = bench.schedules.upsert(input).await.expect("a task");
    let path = saved.webhook.flatten().expect("a URL").path.to_string();
    let token = path.rsplit('/').next().unwrap_or_default().to_owned();
    (bench, token)
}

async fn send(bench: &Bench, token: &str, delivery: usize) -> HookAnswer {
    let request = request(token, delivery);
    bench.schedules.deliver(request).await
}

/// The request as the account service passes it on, always the same one.
async fn pass_on(bench: &Bench, token: &str) -> HookAnswer {
    let mut request = request(token, 1);
    let relayed = RelayedDelivery {
        id: "one".to_owned(),
        received_at: "2026-10-04T09:00:00.000Z".to_owned(),
    };
    request.relayed = Some(relayed);
    bench.schedules.deliver(request).await
}

fn request(token: &str, delivery: usize) -> HookRequest {
    let delivery = delivery.to_string();
    let headers = [
        ("content-type", "application/json"),
        ("delivery-id", delivery.as_str()),
    ];
    HookRequest {
        hook_id: TASK.to_owned(),
        token: token.to_owned(),
        method: "POST".to_owned(),
        query: String::new(),
        headers: headers
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.into()))
            .collect(),
        body: br#"{"pull_request":{"url":"https://github.com/org/repo/pull/45"}}"#.to_vec(),
        relayed: None,
    }
}

async fn count(bench: &Bench, table: &'static str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    let counted = bench
        .store
        .read(move |conn| Ok::<_, talia_store::Error>(conn.query_row(&sql, [], |row| row.get(0))?));
    counted.await.expect("a count")
}

async fn launched(bench: &Bench, at_least: usize) {
    let mut launched = bench.stage.launched.subscribe();
    let reached = launched.wait_for(|count| *count >= at_least).await;
    reached.expect("the stage");
}

/// Sends what is due and waits for it to have been sent.
async fn send_due(bench: &Bench) {
    for sending in bench.schedules.send_held().await.expect("the held ones") {
        sending.await.expect("a sender");
    }
}

#[tokio::test]
async fn a_flood_of_bad_signatures_is_cut_off_and_barely_logged() {
    let signature = json!({
        "header": "signature", "encoding": "hex", "prefix": "", "secret": "secret",
    });
    let (bench, token) = hooked(json!({ "type": "webhook", "signature": signature })).await;
    let mut outcomes = Vec::new();
    for delivery in 0..75 {
        outcomes.push(send(&bench, &token, delivery).await.outcome);
    }
    let of = |outcome| outcomes.iter().filter(|held| **held == outcome).count();
    assert_eq!((of("rejected_signature"), of("rate_limited")), (60, 15));
    assert_eq!(count(&bench, "scheduled_task_webhook_deliveries").await, 51);
    assert_eq!(*bench.stage.launched.borrow(), 0);
}

#[tokio::test]
async fn a_full_queue_gives_the_replay_key_back() {
    let dedupe = json!({ "replayKey": "{{headers.delivery-id}}" });
    let (bench, token) = hooked(json!({ "type": "webhook", "dedupe": dedupe })).await;
    bench.stage.holding.send_replace(true);
    for delivery in 0..20 {
        assert_eq!(send(&bench, &token, delivery).await.outcome, "accepted");
    }
    launched(&bench, 1).await;
    assert_eq!(send(&bench, &token, 20).await.outcome, "queue_full");
    bench.stage.holding.send_replace(false);
    launched(&bench, 20).await;
    assert_eq!(send(&bench, &token, 20).await.outcome, "accepted");
    launched(&bench, 21).await;
}

#[tokio::test]
async fn one_delivery_sent_twice_at_once_runs_once() {
    let dedupe = json!({ "replayKey": "{{headers.delivery-id}}" });
    let (bench, token) = hooked(json!({ "type": "webhook", "dedupe": dedupe })).await;
    bench.stage.holding.send_replace(true);
    let (first, second) = tokio::join!(send(&bench, &token, 1), send(&bench, &token, 1));
    let mut outcomes = [first.outcome, second.outcome];
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["accepted", "duplicate"]);
    bench.stage.holding.send_replace(false);
    launched(&bench, 1).await;
    assert_eq!(*bench.stage.launched.borrow(), 1);
}

#[tokio::test]
async fn a_held_delivery_is_sent_after_a_restart_once() {
    let dedupe = json!({
        "coalesceKey": "{{headers.content-type}}", "coalesceWindowSeconds": 10,
    });
    let (bench, token) = hooked(json!({ "type": "webhook", "dedupe": dedupe })).await;
    assert_eq!(send(&bench, &token, 1).await.outcome, "accepted");
    bench.clock.advance(Duration::from_secs(4)).await;
    let bench = bench.restarted();
    send_due(&bench).await;
    assert_eq!(*bench.stage.launched.borrow(), 0);
    bench.clock.advance(Duration::from_secs(6)).await;
    send_due(&bench).await;
    launched(&bench, 1).await;
    send_due(&bench).await;
    assert_eq!(*bench.stage.launched.borrow(), 1);
    assert_eq!(count(&bench, "scheduled_task_webhook_pending").await, 0);
}

#[tokio::test]
async fn one_that_the_account_service_sends_again_runs_once() {
    let (bench, token) = hooked(json!({ "type": "webhook" })).await;
    bench.stage.holding.send_replace(true);
    let (first, second) = tokio::join!(pass_on(&bench, &token), pass_on(&bench, &token));
    let mut outcomes = [first.outcome, second.outcome];
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["accepted", "duplicate"]);
    bench.stage.holding.send_replace(false);
    launched(&bench, 1).await;
    let bench = bench.restarted();
    assert_eq!(pass_on(&bench, &token).await.outcome, "duplicate");
    assert_eq!(*bench.stage.launched.borrow(), 1);
}

#[tokio::test]
async fn one_that_is_put_off_may_come_again() {
    let signature = json!({
        "header": "signature", "encoding": "hex", "prefix": "", "secret": "secret",
    });
    let (bench, token) = hooked(json!({ "type": "webhook", "signature": signature })).await;
    for delivery in 0..60 {
        let answer = send(&bench, &token, delivery).await;
        assert_eq!(answer.outcome, "rejected_signature");
    }
    for _ in 0..2 {
        assert_eq!(pass_on(&bench, &token).await.outcome, "rate_limited");
    }
    bench.clock.advance(Duration::from_mins(1)).await;
    assert_eq!(pass_on(&bench, &token).await.outcome, "rejected_signature");
    assert_eq!(pass_on(&bench, &token).await.outcome, "duplicate");
}

#[tokio::test]
async fn a_token_is_refused_without_the_request() {
    let (bench, token) = hooked(json!({ "type": "webhook" })).await;
    assert_eq!(bench.schedules.refused(TASK, &token).await, None);
    for (hook, token) in [(TASK, "wrong"), ("scheduled-task:none", token.as_str())] {
        let refused = bench.schedules.refused(hook, token).await;
        let refused = refused.expect("a refusal");
        assert_eq!((refused.status, refused.outcome), (404, "not_found"));
    }
    // Asking is no delivery.
    assert_eq!(count(&bench, "scheduled_task_webhook_deliveries").await, 0);
}
