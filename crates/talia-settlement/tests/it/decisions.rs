//! `thread.auto-settle` on the records upstream decided it on
//! (`tests/upstream/cases.mjs`).

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_cmd_thread::{Services, ThreadCommands};
use talia_kernel::testing::{CountingUuids, FakeReads, UpsertOverlay};
use talia_kernel::{
    CommandHandler, CommandTable, Decide, DispatchError, EffectRequest, EffectStatus, Env,
    KeyedLocks, Overlay, Plan, Reads, StoredEffect,
};
use talia_model::{ClientCommand, Command, Run, ThreadRecords, Timestamp};
use talia_prims::ManualClock;
use talia_provider::{BackgroundCompactions, CompactionSource, CompactionStart};
use talia_settlement::{AutoSettle, Waiting};

use crate::support::{Database, Settings, WithEffects};

const CASES: &[(&str, &str)] = &[
    (
        "changed",
        include_str!("../fixtures/auto-settle/changed.json"),
    ),
    (
        "delegate",
        include_str!("../fixtures/auto-settle/delegate.json"),
    ),
    (
        "delegate-with-a-copy",
        include_str!("../fixtures/auto-settle/delegate-with-a-copy.json"),
    ),
    ("idle", include_str!("../fixtures/auto-settle/idle.json")),
    (
        "idle-without-time",
        include_str!("../fixtures/auto-settle/idle-without-time.json"),
    ),
    (
        "kept-active",
        include_str!("../fixtures/auto-settle/kept-active.json"),
    ),
    (
        "kept-active-snoozed",
        include_str!("../fixtures/auto-settle/kept-active-snoozed.json"),
    ),
    (
        "kept-active-snoozed-without-time",
        include_str!("../fixtures/auto-settle/kept-active-snoozed-without-time.json"),
    ),
    (
        "kept-active-woken",
        include_str!("../fixtures/auto-settle/kept-active-woken.json"),
    ),
    (
        "queued-run-long-held",
        include_str!("../fixtures/auto-settle/queued-run-long-held.json"),
    ),
    (
        "queued-run-may-start",
        include_str!("../fixtures/auto-settle/queued-run-may-start.json"),
    ),
    (
        "running",
        include_str!("../fixtures/auto-settle/running.json"),
    ),
    (
        "settled",
        include_str!("../fixtures/auto-settle/settled.json"),
    ),
    (
        "snoozed",
        include_str!("../fixtures/auto-settle/snoozed.json"),
    ),
    (
        "waiting-for-a-question",
        include_str!("../fixtures/auto-settle/waiting-for-a-question.json"),
    ),
    (
        "without-a-run",
        include_str!("../fixtures/auto-settle/without-a-run.json"),
    ),
];

fn records(value: &Value) -> Result<ThreadRecords> {
    let thread = serde_json::from_value(value["thread"].clone())?;
    let mut records = ThreadRecords::of(thread);
    macro_rules! lists {
        ($($field:ident = $key:literal),* $(,)?) => {
            $(if let Some(list) = value.get($key) {
                records.$field = serde_json::from_value(list.clone()).context($key)?;
            })*
        };
    }
    lists!(
        runs = "runs",
        attempts = "attempts",
        nodes = "nodes",
        subagents = "subagents",
        provider_sessions = "providerSessions",
        provider_threads = "providerThreads",
        provider_turns = "providerTurns",
        runtime_requests = "runtimeRequests",
        messages = "messages",
        plans = "plans",
        turn_items = "turnItems",
        checkpoint_scopes = "checkpointScopes",
        checkpoints = "checkpoints",
        context_handoffs = "contextHandoffs",
        context_transfers = "contextTransfers",
    );
    Ok(records)
}

async fn decide(answer: &Value, reads: WithEffects) -> Result<Plan, DispatchError> {
    let auto = AutoSettle::default();
    decide_by(&auto, answer, reads, Want::absent()).await
}

/// A background compaction that is being made of the thread's session, as the
/// cases `…-with-a-copy` hold one.
fn a_copy(reads: &WithEffects) -> Result<Want<BackgroundCompactions>> {
    let records = reads.reads.threads.values().next().context("a thread")?;
    let session = records.provider_sessions.last().context("a session")?;
    let start = CompactionStart {
        app_thread_id: records.thread.id.clone(),
        provider_thread_id: records
            .thread
            .active_provider_thread_id
            .clone()
            .context("a provider thread")?,
    };
    let compactions = BackgroundCompactions::default();
    let attempt = compactions.reserve(start.clone()).context("nothing held")?;
    let source = CompactionSource {
        app_thread_id: start.app_thread_id,
        provider_thread_id: start.provider_thread_id,
        provider_session_id: session.id.clone(),
        provider_instance_id: session.provider_instance_id.clone(),
        source_native_thread_id: "native".to_owned(),
        model_selection: records.thread.model_selection.clone(),
        requires_unpinned_head: true,
        used_tokens_at_cut: 0,
    };
    ensure!(compactions.begin(attempt, source), "it was dropped");
    Ok(Want::ready(Arc::new(compactions)))
}

async fn decide_by(
    auto: &AutoSettle,
    answer: &Value,
    reads: WithEffects,
    compactions: Want<BackgroundCompactions>,
) -> Result<Plan, DispatchError> {
    let now: Timestamp = serde_json::from_value(answer["now"].clone()).expect("a time");
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(CountingUuids::default()),
    };
    let command: ClientCommand =
        serde_json::from_value(answer["command"].clone()).expect("a command");
    let command = Command::from(command);
    let mut table = CommandTable::default();
    table.insert(
        "thread.settle",
        Arc::new(ThreadCommands::new(Services {
            settings: Want::absent(),
            adapters: Want::absent(),
            handoffs: Want::absent(),
            sessions: Want::absent(),
            shells: Want::absent(),
            compactions,
        })),
    );
    let reads: Arc<dyn Reads> = Arc::new(reads);
    let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
    let lock = KeyedLocks::default()
        .thread(command.thread_id().clone())
        .await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &table);
    auto.decide(&mut cx, &command).await?;
    Ok(cx.plan)
}

fn reads(answer: &Value) -> Result<WithEffects> {
    let mut reads = FakeReads::default();
    for value in answer["before"]["threads"]
        .as_object()
        .context("threads")?
        .values()
    {
        let records = records(value)?;
        reads.threads.insert(records.thread.id.clone(), records);
    }
    Ok(WithEffects {
        reads,
        effects: Default::default(),
    })
}

/// Event ids are random upstream, and JavaScript has one kind of number.
fn normal(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normal),
        Value::Object(fields) => {
            fields.retain(|key, value| match key.as_str() {
                "pendingBackgroundTasks" => value.as_array().is_none_or(|a| !a.is_empty()),
                "goal" => !value.is_null(),
                _ => true,
            });
            fields.values_mut().for_each(normal);
        }
        Value::Number(number) => {
            if let Some(float) = number.as_f64() {
                *value = json!(float);
            }
        }
        Value::String(text) if text.starts_with("event:") => *text = "event:-".to_owned(),
        _ => {}
    }
}

fn events_of(plan: &Plan) -> Result<Vec<Value>> {
    plan.events
        .iter()
        .map(|event| {
            let mut value = talia_contracts::stored::to_value(event)?;
            value["payload"] = event.body.payload_json()?;
            Ok(value)
        })
        .collect()
}

fn effects_of(plan: &Plan) -> Result<Vec<Value>> {
    plan.effects
        .iter()
        .map(|effect| {
            Ok(json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": talia_contracts::stored::to_value(&effect.request)?,
            }))
        })
        .collect()
}

#[tokio::test]
async fn auto_settle_is_decided_as_upstream_decides_it() -> Result<()> {
    for (name, text) in CASES {
        let answer: Value = serde_json::from_str(text)?;
        let reads = reads(&answer)?;
        let compactions = match name.ends_with("-with-a-copy") {
            true => a_copy(&reads)?,
            false => Want::absent(),
        };
        let decided = decide_by(&AutoSettle::default(), &answer, reads, compactions).await;
        if let Some(error) = answer["result"].get("error") {
            let Err(ours) = decided else {
                anyhow::bail!("{name}: upstream refused: {error}");
            };
            let cause = std::error::Error::source(&ours).map(ToString::to_string);
            let ours = cause.unwrap_or_else(|| ours.to_string());
            let theirs = error["cause"].as_str().context("a cause")?;
            ensure!(ours == theirs, "{name}: {ours:?}, upstream {theirs:?}");
            continue;
        }
        let plan = decided.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
        let mut ours = json!({ "events": events_of(&plan)?, "effects": effects_of(&plan)? });
        let mut theirs = json!({
            "events": answer["plan"]["events"],
            "effects": answer["plan"].get("effects").cloned().unwrap_or_else(|| json!([])),
        });
        normal(&mut ours);
        normal(&mut theirs);
        ensure!(ours == theirs, "{name}: {ours:#}\nupstream {theirs:#}");
    }
    Ok(())
}

/// The rows of tools/upstream-decide, a list of objects for each table, as
/// [`Database`] loads them.
fn listed(tables: &Value) -> Result<Value> {
    let mut listed = Vec::new();
    for (table, rows) in tables.as_object().context("tables")? {
        let rows = rows.as_array().context("rows")?;
        let Some(first) = rows.first().and_then(Value::as_object) else {
            continue;
        };
        let columns: Vec<&String> = first.keys().collect();
        let rows: Vec<Vec<&Value>> = rows
            .iter()
            .map(|row| columns.iter().map(|column| &row[column.as_str()]).collect())
            .collect();
        listed.push(json!({ "table": table, "columns": columns, "rows": rows }));
    }
    Ok(Value::Array(listed))
}

/// A delegated thread that waits for a usage limit to reset stays. The cases
/// ask the database too, so they carry upstream's rows.
#[tokio::test]
async fn a_delegated_thread_that_waits_for_its_limit_stays() -> Result<()> {
    let cases = [
        include_str!("../fixtures/auto-settle/limit-delegated-armed.json"),
        include_str!("../fixtures/auto-settle/limit-delegated-to-be-armed.json"),
        include_str!("../fixtures/auto-settle/limit-delegated-not-resumed.json"),
        include_str!("../fixtures/auto-settle/limit-delegated-long-over.json"),
        include_str!("../fixtures/auto-settle/limit-own-thread.json"),
    ];
    let mut refused = 0;
    for text in cases {
        let answer: Value = serde_json::from_str(text)?;
        let database = Database::new(&listed(&answer["before"]["tables"])?).await?;
        let settings = match answer.get("settings") {
            Some(settings) => settings.clone(),
            None => json!({}),
        };
        let auto = AutoSettle {
            limits: Some(Waiting {
                store: Need::ready(Arc::new(database.store.clone())),
                settings: Need::ready(Arc::new(Settings::new(&settings)?)),
                imported: Want::absent(),
            }),
        };
        let decided = decide_by(&auto, &answer, reads(&answer)?, Want::absent()).await;
        match answer["result"].get("error") {
            Some(error) => {
                let ours = decided.err().context("upstream refused it")?;
                let cause = std::error::Error::source(&ours).map(ToString::to_string);
                assert_eq!(cause.as_deref(), error["cause"].as_str());
                refused += 1;
            }
            None => assert!(!decided?.events.is_empty()),
        }
    }
    assert_eq!(refused, 2);
    Ok(())
}

#[tokio::test]
async fn a_restart_continuation_on_its_way_keeps_the_thread() -> Result<()> {
    let answer: Value = serde_json::from_str(include_str!("../fixtures/auto-settle/idle.json"))?;
    let mut held = reads(&answer)?;
    let records = held.reads.threads.values().next().context("a thread")?;
    let thread_id = records.thread.id.clone();
    let run: &Run = records.runs.first().context("a run")?;
    let id = format!("effect:restart-continuation:{}", run.id);
    held.effects.insert(
        id.clone(),
        StoredEffect {
            id,
            thread_id,
            request: EffectRequest::TerminalCleanup,
            status: EffectStatus::Pending,
            attempts: 0,
            created_at: Timestamp::UNIX_EPOCH,
        },
    );
    let Err(error) = decide(&answer, held).await else {
        anyhow::bail!("settled");
    };
    let why = std::error::Error::source(&error).map(ToString::to_string);
    ensure!(
        why.as_deref() == Some("The thread is waiting for a restart continuation."),
        "{error}"
    );
    Ok(())
}

/// Between the failure of a continuation's start and the retry, which are
/// committed apart, the thread stays, for two minutes at most.
#[tokio::test]
async fn a_restart_continuation_that_failed_to_start_keeps_the_thread_for_a_moment() -> Result<()> {
    let answer: Value = serde_json::from_str(include_str!("../fixtures/auto-settle/idle.json"))?;
    let now = answer["now"].clone();
    let source = json!("run:before-the-restart");
    let settles = async |answer: &Value, change: &dyn Fn(&mut Value)| -> Result<bool> {
        let mut held = reads(answer)?;
        let records = held.reads.threads.values_mut().next().context("a thread")?;
        let mut run = serde_json::to_value(records.runs.first().context("a run")?)?;
        run["status"] = json!("failed");
        run["completedAt"] = now.clone();
        run["restartContinuationOfRunId"] = source.clone();
        change(&mut run);
        records.runs = vec![serde_json::from_value(run)?];
        records.provider_turns.clear();
        records.turn_items.clear();
        match decide(answer, held).await {
            Ok(_) => Ok(true),
            Err(error) => {
                let why = std::error::Error::source(&error).map(ToString::to_string);
                ensure!(
                    why.as_deref() == Some("The thread is waiting for a restart continuation."),
                    "{error}"
                );
                Ok(false)
            }
        }
    };
    ensure!(!settles(&answer, &|_| {}).await?);
    let long_ago = json!("2020-01-01T00:00:00.000Z");
    ensure!(settles(&answer, &|run| run["completedAt"] = long_ago.clone()).await?);
    ensure!(
        settles(&answer, &|run| run["restartContinuationOfRunId"] =
            Value::Null)
        .await?
    );
    ensure!(settles(&answer, &|run| run["status"] = json!("completed")).await?);
    Ok(())
}
