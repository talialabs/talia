//! When sweeps run by themselves, and what clients see of them.

use anyhow::Result;
use serde_json::{Value, json};
use talia_model::{Event, StoredEvent};

use crate::fixture::{Server, rules};

fn event(kind: &str, thread: &str, payload: Value) -> Result<StoredEvent> {
    let event: Event = serde_json::from_value(json!({
        "id": "event", "threadId": thread, "occurredAt": "2026-01-01T00:00:00.000Z",
        "type": kind, "payload": payload,
    }))?;
    Ok(StoredEvent {
        sequence: 1,
        command_id: None,
        event,
    })
}

async fn happens(server: &Server, event: &StoredEvent) -> Result<()> {
    for reactor in &server.reactors {
        if reactor.wants(event) {
            let handled = reactor.handle(event).await;
            handled.map_err(|error| anyhow::anyhow!("{error}"))?;
        }
    }
    Ok(())
}

fn deleted_thread(server: &Server, id: &str) -> Value {
    let at = "2026-01-01T00:00:00.000Z";
    json!({
        "createdBy": "user", "creationSource": "web", "id": id, "projectId": "repo",
        "title": "t", "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": id,
        "worktreePath": server.at(id), "pullRequests": [], "activeProviderThreadId": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
        "forkedFrom": null, "createdAt": at, "updatedAt": at, "archivedAt": null,
        "settledOverride": null, "settledAt": null, "snoozedUntil": null, "snoozedAt": null,
        "lastVisitedAt": null, "deletedAt": at,
    })
}

#[tokio::test]
async fn at_the_start_every_hour_and_when_a_rule_changes() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.thread("old", 9, json!({})).await?;
    let mut reports = server.reports();
    assert_eq!(reports.nth(1).await?, Value::Null);
    server.start().await?;
    let first = reports.nth(2).await?;
    assert_eq!(
        (&first["trigger"], &first["entries"]),
        (&json!("automatic"), &json!([]))
    );

    // Another setting asks for nothing, a rule does.
    server.set(json!({ "enableProviderUpdateChecks": false }))?;
    server.set(rules(json!({ "worktreeAfterDays": 10 })))?;
    let second = reports.nth(3).await?;
    assert_eq!(second["entries"][0]["reason"], "Inactive for 9 of 10 days");

    server.pass(2);
    server.time.hour.notify_one();
    let third = reports.nth(4).await?;
    assert_eq!(third["entries"][0]["reason"], "Inactive for 11 days");
    assert_eq!(third["entries"][0]["outcome"], "removed");
    assert!(!server.is_there("old"));

    // A new client gets the last one at once.
    assert_eq!(server.reports().nth(1).await?, third);
    server.stop().await
}

#[tokio::test]
async fn after_a_thread_was_deleted_and_its_session_ended() -> Result<()> {
    let server = Server::new(rules(json!({ "worktreeOnDelete": true }))).await?;
    server.thread("gone", 0, json!({})).await?;
    let mut reports = server.reports();
    server.start().await?;
    assert_eq!(
        reports.nth(2).await?["entries"][0]["reason"],
        "No rules apply"
    );

    server.terminals.run("gone", 0);
    server.delete("gone").await?;
    let deleted = event("thread.deleted", "gone", deleted_thread(&server, "gone"))?;
    happens(&server, &deleted).await?;
    assert_eq!(
        reports.nth(3).await?["entries"][0]["reason"],
        "Open terminal"
    );
    assert!(server.is_there("gone"));

    server.terminals.end();
    let ended = event("provider-session.updated", "gone", session(&server)?)?;
    happens(&server, &ended).await?;
    assert_eq!(
        reports.nth(4).await?["entries"][0]["reason"],
        "Thread was deleted"
    );
    assert!(!server.is_there("gone"));

    // Nothing waits any more.
    happens(&server, &ended).await?;
    server.run().await?;
    assert_eq!(reports.nth(5).await?["trigger"], "manual");
    server.stop().await
}

/// What held the worktree ended without an event.
#[tokio::test]
async fn and_soon_again_when_its_worktree_had_to_wait() -> Result<()> {
    let server = Server::new(rules(json!({ "worktreeOnDelete": true }))).await?;
    server.thread("gone", 0, json!({})).await?;
    let mut reports = server.reports();
    server.start().await?;
    reports.nth(2).await?;
    server.terminals.run("gone", 0);
    server.delete("gone").await?;
    let deleted = event("thread.deleted", "gone", deleted_thread(&server, "gone"))?;
    happens(&server, &deleted).await?;
    let first = reports.nth(3).await?;
    assert_eq!(first["entries"][0]["reason"], "Open terminal");

    server.terminals.end();
    server.time.seconds.notify_one();
    let second = reports.nth(4).await?;
    assert_eq!(second["entries"][0]["reason"], "Thread was deleted");
    assert!(!server.is_there("gone"));
    // Then it is every hour again.
    server.time.hour.notify_one();
    assert_eq!(reports.nth(5).await?["trigger"], "automatic");
    server.stop().await
}

/// Of a session in some recording of upstream's.
const CAPABILITIES: &str = include_str!("capabilities.json");

fn session(server: &Server) -> Result<Value> {
    let capabilities: Value = serde_json::from_str(CAPABILITIES)?;
    let at = "2026-01-01T00:00:00.000Z";
    Ok(json!({
        "id": "session", "driver": "claudeAgent", "providerInstanceId": "claudeAgent",
        "status": "stopped", "cwd": server.at("gone"), "model": null,
        "capabilities": capabilities,
        "createdAt": at, "updatedAt": at, "lastError": null,
    }))
}
