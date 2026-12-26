//! Threads a usage limit stopped, against what upstream's queries and
//! `limitRecoveryCommand` answered for the same rows
//! (`tests/upstream/make-limit-fixtures.mjs`).

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::{CountingUuids, FakeSink};
use talia_kernel::{
    DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, KeyedLocks, ThreadGuard,
};
use talia_model::{ClientCommand, Command, ThreadId, ThreadRecords, Timestamp};
use talia_prims::ManualClock;
use talia_settlement::limits::{self, Asked, Limited};
use talia_settlement::{LimitRecovery, RecoveryServices};

use crate::support::{Database, Settings, WithEffects, lock};

const FIXTURE: &str = include_str!("../fixtures/limits.json");

fn time(millis: i64) -> Result<Timestamp> {
    Timestamp::from_epoch_millis(millis).context("a time")
}

fn asked(entry: &Value, now: i64) -> Result<Asked> {
    let flag = |name: &str| entry[name].as_bool().context("a flag");
    let hours = entry["hours"].as_f64().context("hours")?;
    Ok(Asked {
        now: time(now + (hours * 3_600_000.0) as i64)?,
        auto_resume: flag("autoResume")?,
        snooze: flag("snooze")?,
        include_pending_resumes: flag("includePendingResumes")?,
    })
}

fn row(found: &Limited) -> Value {
    let mut row = json!({
        "id": found.thread.id,
        "runId": found.run_id,
        "resetAt": found.reset_at,
        "completedAt": found.run_completed_at.map(Timestamp::epoch_millis),
        "refusedOf": found.refused_continuation_of,
    });
    if found.run_completed_at.is_none() {
        row["requestedAt"] = json!(found.run_requested_at.epoch_millis());
    }
    row
}

async fn read(database: &Database, only: Option<&str>, asked: Asked) -> Result<Vec<Limited>> {
    let only = only
        .map(|id| ThreadId::try_from(id.to_owned()))
        .transpose()?;
    Ok(database
        .store
        .read(move |conn| limits::limited(conn, only.as_ref(), asked))
        .await?)
}

/// Upstream 3be75cfbc.
#[tokio::test]
async fn a_thread_that_cannot_be_read_does_not_hide_the_others() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let database = Database::new(&fixture["tables"]).await?;
    let asked = asked(&fixture["queries"][0], now)?;
    let ids = |found: Vec<Limited>| -> Vec<String> {
        let ids = found.iter().map(|one| one.thread.id.as_str().to_owned());
        ids.collect()
    };
    let mut all = ids(read(&database, None, asked).await?);
    assert!(all.len() > 1);
    let damaged = all.remove(0);
    let sql = "UPDATE orchestration_v2_projection_threads
        SET payload_json = json_set(payload_json, '$.settledOverride', 'from-a-newer-build')
        WHERE thread_id = ?1";
    let id = damaged.clone();
    let changed = database
        .store
        .write(move |tx| Ok::<_, talia_store::Error>(tx.execute(sql, [id])?));
    assert_eq!(changed.await?, 1);
    assert_eq!(ids(read(&database, None, asked).await?), all);
    assert!(read(&database, Some(&damaged), asked).await?.is_empty());

    // A value beside the thread's own that is not what it should be.
    let damaged = all.remove(0);
    let sql = "UPDATE orchestration_v2_projection_runs
        SET payload_json = json_set(payload_json, '$.usageLimitContinuationOfRunId', 7)
        WHERE thread_id = ?1";
    let changed = database
        .store
        .write(move |tx| Ok::<_, talia_store::Error>(tx.execute(sql, [damaged])?));
    assert!(changed.await? > 0);
    assert_eq!(ids(read(&database, None, asked).await?), all);
    Ok(())
}

#[tokio::test]
async fn the_threads_and_what_to_do_about_them_are_upstreams() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let database = Database::new(&fixture["tables"]).await?;
    let list = |name: &str| fixture[name].as_array().cloned().unwrap_or_default();

    let queries = list("queries");
    assert!(!queries.is_empty());
    for query in &queries {
        let found = read(&database, None, asked(query, now)?).await?;
        let rows: Vec<Value> = found.iter().map(row).collect();
        let without = |entry: &Value| {
            let mut entry = entry.clone();
            if let Some(entry) = entry.as_object_mut() {
                entry.retain(|_, value| !value.is_null());
            }
            entry
        };
        let expected = query["candidates"].as_array().context("candidates")?;
        assert_eq!(
            rows.iter().map(without).collect::<Vec<_>>(),
            expected.iter().map(without).collect::<Vec<_>>(),
            "{} {query:.120}",
            query["hours"]
        );
    }

    let decisions = list("commands");
    let mut commands = 0;
    for entry in &decisions {
        let asked = asked(entry, now)?;
        let found = read(&database, None, asked).await?;
        let id = entry["id"].as_str().context("an id")?;
        let limited = found
            .iter()
            .find(|limited| limited.thread.id.as_str() == id)
            .with_context(|| format!("{id} is not found"))?;
        let command = limited
            .step(asked.auto_resume, asked.now.epoch_millis(), asked.snooze)
            .map(|step| serde_json::to_value(step.command(&limited.thread.id)))
            .transpose()?;
        commands += usize::from(command.is_some());
        assert_eq!(
            command.unwrap_or(Value::Null),
            entry["command"],
            "{id} {} {} {}",
            entry["hours"],
            asked.auto_resume,
            asked.snooze
        );
    }
    assert!(commands > 100, "{commands}");

    for one in list("one") {
        let options = Asked {
            now: time(now)?,
            auto_resume: true,
            snooze: true,
            include_pending_resumes: true,
        };
        let found = read(&database, one["id"].as_str(), options).await?;
        let ids: Vec<Value> = found.iter().map(|found| json!(found.thread.id)).collect();
        let expected = one["candidates"].as_array().context("candidates")?;
        let expected: Vec<Value> = expected.iter().map(|row| row["id"].clone()).collect();
        assert_eq!(ids, expected, "{}", one["id"]);
    }

    for wake in list("wakes") {
        let hours = wake["hours"].as_f64().context("hours")?;
        let at = time(now + (hours * 3_600_000.0) as i64)?;
        let found = database
            .store
            .read(move |conn| limits::wake_at(conn, at))
            .await?;
        let expected = wake["at"].as_f64().map(|millis| millis.round() as i64);
        assert_eq!(found, expected, "{hours}");
    }
    Ok(())
}

/// Answers a continuation as a command it has answered before, or as a new one.
struct Answering {
    replayed: bool,
    sent: Mutex<Vec<ClientCommand>>,
    locks: KeyedLocks<ThreadId>,
}

#[async_trait]
impl Dispatcher for Answering {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(command) = command else {
            panic!("a command of the server's own");
        };
        let replayed = self.replayed && matches!(*command, ClientCommand::MessageDispatch(_));
        lock(&self.sent).push(*command);
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.locks.thread(thread_id.clone()).await
    }
}

/// A continuation that was refused is answered again without a message, so the
/// thread has to ask under a new id (`Orchestrator.ts`, the replay of a
/// `message.dispatch`).
#[tokio::test]
async fn a_refused_continuation_asks_again_under_a_new_id() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let database = Database::new(&fixture["tables"]).await?;
    let asked = Asked {
        now: time(now)?,
        auto_resume: false,
        snooze: false,
        include_pending_resumes: false,
    };
    let mut reads = WithEffects::default();
    for found in read(&database, None, asked).await? {
        let id = found.thread.id.clone();
        reads
            .reads
            .threads
            .insert(id, ThreadRecords::of(found.thread));
    }
    let reads = Arc::new(reads);

    for replayed in [false, true] {
        let dispatcher = Arc::new(Answering {
            replayed,
            sent: Mutex::default(),
            locks: KeyedLocks::default(),
        });
        let recovery = LimitRecovery::new(RecoveryServices {
            store: Need::ready(Arc::new(database.store.clone())),
            env: Need::ready(Arc::new(Env {
                clock: Arc::new(ManualClock::at(now)),
                uuids: Arc::new(CountingUuids::default()),
            })),
            reads: Need::ready(reads.clone()),
            sink: Need::ready(Arc::new(FakeSink::default())),
            dispatcher: Need::ready(dispatcher.clone()),
            settings: Need::ready(Arc::new(Settings::new(&json!({}))?)),
            imported: Want::absent(),
        });
        recovery.sweep().await;

        let sent: Vec<Value> = lock(&dispatcher.sent)
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()?;
        let continued: Vec<&Value> = { sent.iter() }
            .filter(|command| command["type"] == "message.dispatch")
            .collect();
        assert!(!continued.is_empty(), "nothing was due");
        let again: Vec<&Value> = { sent.iter() }
            .filter(|command| command["type"] == "thread.metadata.update")
            .collect();
        if !replayed {
            assert_eq!(again, Vec::<&Value>::new());
            continue;
        }
        assert_eq!(again.len(), continued.len());
        for (message, update) in continued.iter().zip(&again) {
            assert_eq!(update["threadId"], message["threadId"]);
            assert_ne!(update["commandId"], message["commandId"]);
            let recovery = &update["limitRecovery"];
            assert_eq!(recovery["runId"], message["usageLimitContinuationOfRunId"]);
            assert_eq!(recovery["autoResume"], true);
            assert_eq!(recovery["snooze"], false);
        }
    }
    Ok(())
}
