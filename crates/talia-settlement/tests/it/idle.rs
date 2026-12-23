//! When the server compacts an idle thread, against what upstream's service
//! did with the same threads and the same clock (`tests/upstream/idle.mjs`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, KeyedLocks, Reactor,
    ReadError, Reads, RecordFilter, SettingsReader, ThreadGuard, ThreadTasks,
};
use talia_model::*;
use talia_prims::ManualClock;
use talia_provider::{BackgroundCompactions, CompactionStart};
use talia_settlement::{IdleCompaction, IdleServices};

use crate::support::{Settings, lock};

const FIXTURE: &str = include_str!("../fixtures/idle.json");
const MINUTE: u64 = 60;

/// One case's thread, as it is now.
struct World {
    records: Mutex<Value>,
    capture: bool,
    task: Value,
    /// The reads of the records, as upstream's store names them.
    reads: Mutex<Vec<Value>>,
    /// What was sent, with the minute it was sent in.
    sent: Mutex<Vec<Value>>,
    clock: ManualClock,
    now: i64,
    locks: KeyedLocks<ThreadId>,
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("upstream's record")
}

fn name(field: RecordField) -> &'static str {
    match field {
        RecordField::Runs => "runs",
        RecordField::Messages => "messages",
        RecordField::ProviderThreads => "providerThreads",
        RecordField::ProviderTurns => "providerTurns",
        RecordField::RuntimeRequests => "runtimeRequests",
        RecordField::TurnItems => "turnItems",
        RecordField::ContextTransfers => "contextTransfers",
        _ => "another list",
    }
}

fn asked(filter: &RecordFilter) -> Value {
    let statuses = |statuses: &Vec<RunStatus>| json!(statuses);
    let mut asked = json!({});
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            asked[key] = value;
        }
    };
    put(
        "messageRunIds",
        filter.message_run_ids.as_ref().map(|ids| json!(ids)),
    );
    put(
        "turnItemStatuses",
        filter.turn_item_statuses.as_ref().map(|s| json!(s)),
    );
    put("runStatuses", filter.run_statuses.as_ref().map(statuses));
    put(
        "includeLatestRun",
        filter.include_latest_run.then(|| json!(true)),
    );
    put(
        "providerThreadIds",
        filter.provider_thread_ids.as_ref().map(|ids| json!(ids)),
    );
    put(
        "providerTurnThreadIds",
        filter
            .provider_turn_thread_ids
            .as_ref()
            .map(|ids| json!(ids)),
    );
    put(
        "latestProviderTurnUsageOnly",
        filter.latest_provider_turn_usage_only.then(|| json!(true)),
    );
    put(
        "runtimeRequestStatuses",
        filter.runtime_request_statuses.as_ref().map(|s| json!(s)),
    );
    put(
        "contextTransferStatuses",
        filter.context_transfer_statuses.as_ref().map(|s| json!(s)),
    );
    asked
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, _thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(Some(parse(&lock(&self.records)["thread"])))
    }

    async fn thread_records(
        &self,
        _thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let all = lock(&self.records).clone();
        // The message of the run is upstream's `getMessagesById`.
        if fields != [RecordField::Messages] {
            let names: Vec<_> = fields.iter().copied().map(name).collect();
            lock(&self.reads).push(json!([names, asked(&filter)]));
        }
        let mut records = ThreadRecords::of(parse(&all["thread"]));
        for field in fields {
            let rows = &all[name(*field)];
            match field {
                RecordField::Runs => records.runs = parse(rows),
                RecordField::Messages => records.messages = parse(rows),
                RecordField::ProviderThreads => records.provider_threads = parse(rows),
                RecordField::ProviderTurns => records.provider_turns = parse(rows),
                RecordField::RuntimeRequests => records.runtime_requests = parse(rows),
                RecordField::TurnItems => records.turn_items = parse(rows),
                RecordField::ContextTransfers => records.context_transfers = parse(rows),
                _ => {}
            }
        }
        Ok(records)
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }

    async fn has_unsettled_capture(&self, _thread_id: &ThreadId) -> Result<bool, ReadError> {
        Ok(self.capture)
    }
}

#[async_trait]
impl ThreadTasks for World {
    async fn move_to_project(&self, _: &[ThreadId], _: &ProjectId) -> Result<(), Cause> {
        Ok(())
    }

    /// What `talia-schedules` answers for the case's task.
    async fn next_run_in(&self, _: &str, thread_id: &ThreadId) -> Result<Option<i64>, Cause> {
        let task = &self.task;
        if task["lastRunStatus"] == "running" {
            std::future::pending::<()>().await;
        }
        let continues = task["enabled"] == true
            && task["threadId"] == thread_id.as_str()
            && task["threadMode"] == "continue";
        let next = task["nextRunAt"].as_str().filter(|_| continues);
        Ok(next.and_then(|at| talia_prims::DateTimeUtc::parse(at).map(|at| at.millis())))
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let ms = talia_prims::Clock::now_millis(&self.clock) - self.now;
        let Command::Client(command) = command else {
            panic!("the server sends what a client may");
        };
        let command = serde_json::to_value(&*command).expect("a command");
        lock(&self.sent).push(json!({ "ms": ms, "command": command }));
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.locks.thread(thread_id.clone()).await
    }
}

async fn replay(case: &Value, now: i64) -> Result<Arc<World>> {
    let clock = ManualClock::at(now);
    let world = Arc::new(World {
        records: Mutex::new(case["records"].clone()),
        capture: case["capture"] == true,
        task: case["task"].clone(),
        reads: Mutex::default(),
        sent: Mutex::default(),
        clock: clock.clone(),
        now,
        locks: KeyedLocks::default(),
    });
    // A copy of the thread that is still being made, until a step ends it.
    let compactions = Arc::new(BackgroundCompactions::default());
    if case["copy"] == true {
        let start = CompactionStart {
            app_thread_id: parse(&case["records"]["thread"]["id"]),
            provider_thread_id: parse(&case["records"]["thread"]["activeProviderThreadId"]),
        };
        compactions.reserve(start).context("nothing held")?;
    }
    let env = Env {
        clock: Arc::new(clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    };
    let settings: Arc<dyn SettingsReader> = Arc::new(Settings::new(&case["settings"])?);
    let service = IdleCompaction::new(IdleServices {
        env: Need::ready(Arc::new(env)),
        reads: Need::ready(world.clone()),
        dispatcher: Need::ready(world.clone()),
        settings: Need::ready(settings),
        tasks: Want::ready(world.clone()),
        compactions: Want::ready(compactions.clone()),
    });
    service.start();
    for (number, step) in case["steps"]
        .as_array()
        .context("steps")?
        .iter()
        .enumerate()
    {
        if let Some(ordinal) = step["complete"].as_u64() {
            let runs: Vec<Run> = parse(&lock(&world.records)["runs"]);
            let run = runs.into_iter().find(|run| run.ordinal == ordinal);
            let run = run.context("the completed run")?;
            let event = EventDraft::new(
                run.thread_id.clone(),
                Timestamp::from_epoch_millis(now).context("a time")?,
                EventBody::RunUpdated(Box::new(run)),
            );
            let stored = StoredEvent {
                sequence: number as i64 + 1,
                command_id: None,
                event: event.with_id(EventId::new(format!("event:{number}"))?),
            };
            assert!(service.wants(&stored));
            service
                .handle(&stored)
                .await
                .map_err(|error| anyhow::anyhow!(error))?;
        } else if !step["records"].is_null() {
            *lock(&world.records) = step["records"].clone();
        } else if step["copyReady"] == true {
            // Whoever waits wakes the same way when a copy is finished.
            compactions.drop_where(|_, _| true);
        } else {
            let minutes = step["advance"].as_u64().context("a step")?;
            clock.advance(Duration::from_secs(minutes * MINUTE)).await;
        }
        clock.advance(Duration::ZERO).await;
    }
    service.stop().await;
    Ok(world)
}

#[tokio::test]
async fn it_compacts_when_upstream_does_and_reads_what_upstream_reads() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let cases = fixture["cases"].as_array().context("cases")?;
    assert!(cases.len() > 25);
    let mut wrong = Vec::new();
    for case in cases {
        let name = case["name"].as_str().context("a name")?;
        let world = replay(case, now).await?;
        let sent = Value::from(lock(&world.sent).clone());
        if sent != case["sent"] {
            wrong.push(format!("{name}: sent {sent} and not {}", case["sent"]));
        }
        let reads = Value::from(lock(&world.reads).clone());
        if reads != case["reads"] {
            wrong.push(format!("{name}: read {reads} and not {}", case["reads"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A task whose run never ends, as when the server stops in the middle of it.
#[tokio::test]
async fn a_stop_does_not_wait_for_the_run_of_a_task() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let cases = fixture["cases"].as_array().context("cases")?;
    let case = cases
        .iter()
        .find(|case| case["name"] == "task-after-the-cache");
    let mut case = case.context("the case")?.clone();
    case["task"]["lastRunStatus"] = "running".into();
    let stopped = tokio::time::timeout(Duration::from_secs(10), replay(&case, now)).await;
    let world = stopped.context("the service stops")??;
    assert!(lock(&world.sent).is_empty());
    Ok(())
}
