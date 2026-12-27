//! What the worlds do not reach.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::{CountingUuids, FakeSink};
use talia_kernel::{Env, Reactor};
use talia_model::{EventBody, EventDraft, StoredEvent, Subagent, Thread, ThreadRecords, Timestamp};
use talia_prims::ManualClock;
use talia_settlement::{Services, Settlement, closes_a_pull_request};
use talia_store::rusqlite::params_from_iter;
use talia_store::{Options, StateDir, Store};

use crate::support::{Recorded, Settings, WithEffects};

#[test]
fn the_same_commands_close_a_pull_request() -> Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../fixtures/commands.json"))?;
    for case in cases {
        let command = case["command"].as_str().context("a command")?;
        ensure!(
            Some(closes_a_pull_request(command)) == case["closes"].as_bool(),
            "{command}"
        );
    }
    Ok(())
}

fn child(settled_at: &str) -> Result<Thread> {
    let answer: Value = serde_json::from_str(include_str!("../fixtures/auto-settle/idle.json"))?;
    let mut thread = answer["before"]["threads"]["thread:example"]["thread"].clone();
    thread["id"] = json!("thread:child");
    thread["settledOverride"] = json!("settled");
    thread["settledAt"] = json!(settled_at);
    Ok(serde_json::from_value(thread)?)
}

fn resumed() -> Result<Subagent> {
    Ok(serde_json::from_value(json!({
        "id": "node:parent:child",
        "threadId": "thread:example",
        "runId": "run:1",
        "parentNodeId": "node:parent:root",
        "origin": "provider_native",
        "createdBy": "agent",
        "driver": "claudeAgent",
        "providerInstanceId": "claudeAgent",
        "providerThreadId": null,
        "childThreadId": "thread:child",
        "nativeTaskRef": null,
        "prompt": "go on",
        "title": null,
        "model": null,
        "result": null,
        "status": "running",
        "startedAt": "2026-01-02T00:00:00.000Z",
        "completedAt": null,
        "updatedAt": "2026-01-02T00:00:00.000Z",
    }))?)
}

/// A resumed subagent's thread is unsettled by what stores the adapter's event
/// (`talia-run`, as upstream's ingestor), under that run. A second writer here
/// would win now and then, and its event would name no run.
#[tokio::test]
async fn a_resumed_native_subagent_is_not_unsettled_here() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let mut reads = WithEffects::default();
    let thread = child("2026-01-01T00:00:00.000Z")?;
    reads
        .reads
        .threads
        .insert(thread.id.clone(), ThreadRecords::of(thread));
    let sink = FakeSink::default();
    let service = Settlement::new(Services {
        store: Need::ready(Arc::new(store.clone())),
        env: Need::ready(Arc::new(Env {
            clock: Arc::new(ManualClock::at(0)),
            uuids: Arc::new(CountingUuids::default()),
        })),
        reads: Need::ready(Arc::new(reads)),
        sink: Need::ready(Arc::new(sink.clone())),
        dispatcher: Need::ready(Arc::new(Recorded::default())),
        settings: Need::ready(Arc::new(Settings::new(&json!({}))?)),
        projects: Want::absent(),
        terminals: Want::absent(),
        shells: Want::absent(),
        pull_requests: Want::absent(),
        scripts: Want::absent(),
        imported: Want::absent(),
    });
    let draft = EventDraft::new(
        "thread:example".to_owned().try_into()?,
        Timestamp::UNIX_EPOCH,
        EventBody::SubagentUpdated(Box::new(resumed()?)),
    );
    let stored = StoredEvent {
        sequence: 1,
        command_id: None,
        event: draft.with_id("event:1".to_owned().try_into()?),
    };
    ensure!(service.wants(&stored));
    service
        .handle(&stored)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    ensure!(sink.events().is_empty());
    Ok(())
}

/// Without it each look at a thread that only a scheduled task writes to reads
/// every prompt that the task ever sent.
#[tokio::test]
async fn who_wrote_last_is_read_from_its_index() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    let plans = store.read(|conn| -> Result<Vec<String>> {
        let mut plans = Vec::new();
        for sql in [
            include_str!("../../src/sql/thread.sql"),
            include_str!("../../src/sql/threads.sql"),
        ] {
            let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let unknown = vec![""; statement.parameter_count()];
            let steps = statement.query_map(params_from_iter(unknown), |row| row.get(3))?;
            plans.push(steps.collect::<Result<Vec<String>, _>>()?.join("\n"));
        }
        Ok(plans)
    });
    for plan in plans.await? {
        let index = "orchestration_v2_projection_messages_resuming_idx";
        ensure!(plan.contains(index), "{plan}");
    }
    Ok(())
}
