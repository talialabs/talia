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

/// A provider's subagent that works again makes its settled thread active,
/// unless it was settled after the work started.
#[tokio::test]
async fn a_resumed_native_subagent_unsettles_its_thread() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
    for (settled_at, unsettled) in [
        ("2026-01-01T00:00:00.000Z", true),
        ("2026-01-03T00:00:00.000Z", false),
    ] {
        let mut reads = WithEffects::default();
        let thread = child(settled_at)?;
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
        let events = sink.events();
        ensure!(events.len() == usize::from(unsettled), "{settled_at}");
        for event in events {
            let EventBody::ThreadUnsettled(thread) = &event.event.body else {
                anyhow::bail!("another event");
            };
            ensure!(thread.settled_override.is_none() && thread.settled_at.is_none());
            ensure!(thread.unsettled_at == Some(Some(Timestamp::UNIX_EPOCH)));
        }
    }
    Ok(())
}
