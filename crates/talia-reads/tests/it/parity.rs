//! Every read of `tests/fixtures` against what upstream answered on the same
//! rows. `upstream/make-fixtures.mjs` wrote the fixtures.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_kernel::{EffectStatus, ReadError, Reads, RecordFilter, StoredEffect, TurnStartContext};
use talia_model::*;
use talia_reads::SqlReads;
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sqlite;
use talia_store::{Options, StateDir, Store};

#[derive(Deserialize)]
struct Fixture {
    tables: serde_json::Map<String, Value>,
    strings: Vec<String>,
    calls: Vec<Call>,
}

#[derive(Deserialize)]
struct Table {
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Call {
    read: String,
    thread_id: String,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    effect_id: Option<String>,
    #[serde(default)]
    command_id: Option<String>,
    #[serde(default)]
    provider_thread_id: Option<String>,
    #[serde(default)]
    message_ids: Vec<String>,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    filter: Option<Value>,
    expect: Value,
}

fn field(name: &str) -> Result<RecordField> {
    Ok(match name {
        "runs" => RecordField::Runs,
        "attempts" => RecordField::Attempts,
        "nodes" => RecordField::Nodes,
        "subagents" => RecordField::Subagents,
        "providerSessions" => RecordField::ProviderSessions,
        "providerThreads" => RecordField::ProviderThreads,
        "providerTurns" => RecordField::ProviderTurns,
        "runtimeRequests" => RecordField::RuntimeRequests,
        "messages" => RecordField::Messages,
        "plans" => RecordField::Plans,
        "turnItems" => RecordField::TurnItems,
        "checkpointScopes" => RecordField::CheckpointScopes,
        "checkpoints" => RecordField::Checkpoints,
        "contextHandoffs" => RecordField::ContextHandoffs,
        "contextTransfers" => RecordField::ContextTransfers,
        _ => anyhow::bail!("unknown field {name}"),
    })
}

/// How upstream stores the record.
fn stored<T: Serialize>(record: &T) -> Result<String> {
    Ok(talia_contracts::stored::with(|| {
        talia_json::to_string(record)
    })?)
}

fn stored_all<T: Serialize>(records: &[T]) -> Result<Value> {
    Ok(records
        .iter()
        .map(stored)
        .collect::<Result<Vec<_>>>()?
        .into())
}

fn list(records: &ThreadRecords, field: RecordField) -> Result<Value> {
    match field {
        RecordField::Runs => stored_all(&records.runs),
        RecordField::Attempts => stored_all(&records.attempts),
        RecordField::Nodes => stored_all(&records.nodes),
        RecordField::Subagents => stored_all(&records.subagents),
        RecordField::ProviderSessions => stored_all(&records.provider_sessions),
        RecordField::ProviderThreads => stored_all(&records.provider_threads),
        RecordField::ProviderTurns => stored_all(&records.provider_turns),
        RecordField::RuntimeRequests => stored_all(&records.runtime_requests),
        RecordField::Messages => stored_all(&records.messages),
        RecordField::Plans => stored_all(&records.plans),
        RecordField::TurnItems => stored_all(&records.turn_items),
        RecordField::CheckpointScopes => stored_all(&records.checkpoint_scopes),
        RecordField::Checkpoints => stored_all(&records.checkpoints),
        RecordField::ContextHandoffs => stored_all(&records.context_handoffs),
        RecordField::ContextTransfers => stored_all(&records.context_transfers),
    }
}

/// A read's answer in the shape the fixtures give it, with the records written
/// out.
async fn answer(reads: &SqlReads, call: &Call) -> Result<Value> {
    let thread_id = ThreadId::new(call.thread_id.clone())?;
    let answer = match call.read.as_str() {
        "findThread" => match reads.find_thread(&thread_id).await? {
            Some(thread) => stored(&thread)?.into(),
            None => Value::Null,
        },
        "visibleItems" => stored_all(&reads.visible_items(&thread_id).await?)?,
        "threadRecords" => {
            let fields = call
                .fields
                .iter()
                .map(|name| field(name))
                .collect::<Result<Vec<_>>>()?;
            let filter = match &call.filter {
                Some(filter) => crate::filter::parse(filter)?,
                None => RecordFilter::default(),
            };
            match reads.thread_records(&thread_id, &fields, filter).await {
                Ok(records) => {
                    let mut answer = serde_json::Map::new();
                    answer.insert("thread".into(), stored(&records.thread)?.into());
                    for (name, field) in call.fields.iter().zip(&fields) {
                        answer.insert(name.clone(), list(&records, *field)?);
                    }
                    answer.into()
                }
                Err(ReadError::NotFound(_)) => json!({ "error": "notFound" }),
                Err(error) => return Err(error.into()),
            }
        }
        "hasProviderThread" => {
            let id = call
                .provider_thread_id
                .clone()
                .context("providerThreadId")?;
            let id = ProviderThreadId::new(id)?;
            reads.has_provider_thread(&thread_id, &id).await?.into()
        }
        "liveNestedThreads" => reads
            .live_nested_threads(&thread_id)
            .await?
            .iter()
            .map(|(child, parent)| json!([child.as_str(), parent.as_str()]))
            .collect::<Vec<_>>()
            .into(),
        "folderUsers" => reads
            .folder_users()
            .await?
            .iter()
            .map(|user| {
                // Of the relationships only the one to a task matters.
                json!({
                    "id": user.thread_id,
                    "projectId": user.project_id,
                    "worktreePath": user.worktree_path,
                    "parentThreadId": user.parent_thread_id,
                    "isSubagent": user.is_subagent,
                    "folders": user.other_folders,
                })
            })
            .collect::<Vec<_>>()
            .into(),
        "threadsToRecover" => reads
            .threads_to_recover()
            .await?
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .into(),
        "threadsWithUnreadSteers" => reads
            .threads_with_unread_steers()
            .await?
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .into(),
        "firstSteers" => {
            let message_ids = { call.message_ids.iter() }
                .map(MessageId::new)
                .collect::<Result<Vec<_>, _>>()?;
            let steers = reads.first_steers(&thread_id, &message_ids).await?;
            { steers.iter().map(stored_effect) }
                .collect::<Result<Vec<_>>>()?
                .into()
        }
        "effectCreatedAt" => {
            let effect_id = call.effect_id.as_deref().context("effectId")?;
            match reads.effect_created_at(effect_id).await {
                Ok(at) => at.to_string().into(),
                Err(ReadError::Failed { .. }) => json!({ "error": "missing" }),
                Err(error) => return Err(error.into()),
            }
        }
        "storedEffect" => {
            let effect_id = call.effect_id.as_deref().context("effectId")?;
            match reads.stored_effect(effect_id).await? {
                Some(effect) => stored_effect(&effect)?,
                None => Value::Null,
            }
        }
        "commandEffects" => {
            let command_id = CommandId::new(call.command_id.clone().context("commandId")?)?;
            let effects = reads.command_effects(&command_id).await?;
            effects
                .iter()
                .map(stored_effect)
                .collect::<Result<Vec<_>>>()?
                .into()
        }
        "recoveryRecords" => match reads.recovery_records(&thread_id).await {
            Ok(records) => {
                anyhow::ensure!(
                    records.plans.is_empty()
                        && records.checkpoints.is_empty()
                        && records.checkpoint_scopes.is_empty()
                        && records.context_handoffs.is_empty()
                        && records.context_transfers.is_empty(),
                    "a list upstream does not read"
                );
                let mut answer = serde_json::Map::new();
                answer.insert("thread".into(), stored(&records.thread)?.into());
                for name in RECOVERY_LISTS {
                    answer.insert(name.into(), list(&records, field(name)?)?);
                }
                answer.into()
            }
            Err(ReadError::NotFound(_)) => json!({ "error": "notFound" }),
            Err(error) => return Err(error.into()),
        },
        "messageCount" => reads.message_count(&thread_id).await?.into(),
        "effectIsUnsettled" => {
            let effect_id = call.effect_id.as_deref().context("effectId")?;
            reads.effect_is_unsettled(effect_id).await?.into()
        }
        "commandHasUnsettledEffects" => {
            let command_id = CommandId::new(call.command_id.clone().context("commandId")?)?;
            reads
                .command_has_unsettled_effects(&command_id)
                .await?
                .into()
        }
        "turnStart" => {
            let run_id = RunId::new(call.run_id.clone().context("runId")?)?;
            match reads.turn_start(&thread_id, &run_id).await {
                Ok(context) => turn_start(&context)?,
                Err(ReadError::NotFound(_)) => json!({ "error": "notFound" }),
                Err(error) => return Err(error.into()),
            }
        }
        "turnItem" => {
            let item_id = TurnItemId::new(call.item_id.clone().context("itemId")?)?;
            match reads.turn_item(&thread_id, &item_id).await? {
                Some(item) => stored(&item)?.into(),
                None => Value::Null,
            }
        }
        "nextTurnItemOrdinal" => reads.next_turn_item_ordinal(&thread_id).await?.into(),
        "appOwnedChildren" => reads
            .app_owned_children(&thread_id)
            .await?
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .into(),
        "hasUnsettledCapture" => reads.has_unsettled_capture(&thread_id).await?.into(),
        other => anyhow::bail!("unknown read {other}"),
    };
    Ok(answer)
}

/// The lists upstream's recovery projection has.
const RECOVERY_LISTS: [&str; 10] = [
    "runs",
    "attempts",
    "nodes",
    "subagents",
    "providerSessions",
    "providerThreads",
    "providerTurns",
    "runtimeRequests",
    "messages",
    "turnItems",
];

fn stored_effect(effect: &StoredEffect) -> Result<Value> {
    let status = match effect.status {
        EffectStatus::Pending => "pending",
        EffectStatus::Running => "running",
        EffectStatus::Succeeded => "succeeded",
        EffectStatus::Failed => "failed",
        EffectStatus::Cancelled => "cancelled",
    };
    Ok(json!({
        "id": effect.id,
        "threadId": effect.thread_id.as_str(),
        "request": talia_json::from_str::<Value>(&stored(&effect.request)?)?,
        "status": status,
        "attempts": effect.attempts,
        "createdAt": effect.created_at.to_string(),
    }))
}

/// The lists upstream's turn start context has.
const TURN_START_LISTS: [&str; 11] = [
    "runs",
    "attempts",
    "nodes",
    "providerSessions",
    "providerThreads",
    "providerTurns",
    "messages",
    "checkpointScopes",
    "contextHandoffs",
    "contextTransfers",
    "turnItems",
];

fn turn_start(context: &TurnStartContext) -> Result<Value> {
    let records = &context.records;
    anyhow::ensure!(
        records.subagents.is_empty()
            && records.runtime_requests.is_empty()
            && records.plans.is_empty()
            && records.checkpoints.is_empty(),
        "a list upstream does not read"
    );
    let mut answer = serde_json::Map::new();
    answer.insert("thread".into(), stored(&records.thread)?.into());
    for name in TURN_START_LISTS {
        answer.insert(name.into(), list(records, field(name)?)?);
    }
    let routable = context
        .routable_subagents
        .iter()
        .map(|subagent| {
            json!({
                "childThreadId": subagent.child_thread_id.as_ref().map(|id| id.as_str()),
                "providerThreadId": subagent.provider_thread_id.as_ref().map(|id| id.as_str()),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "omittedCompletedRuns": context.omitted_completed_runs,
        "hasConversation": context.has_conversation,
        "routableSubagents": routable,
        "records": answer,
    }))
}

/// The fixture's answer with the records its indexes name.
fn expected(call: &Call, strings: &[String]) -> Result<Value> {
    let text = |index: &Value| -> Result<Value> {
        match index {
            Value::Null => Ok(Value::Null),
            index => {
                let index = usize::try_from(index.as_u64().context("an index")?)?;
                Ok(strings.get(index).context("a string")?.clone().into())
            }
        }
    };
    let records = |records: &Value| -> Result<Value> {
        let mut answer = serde_json::Map::new();
        for (name, value) in records.as_object().context("records")? {
            let value = match value {
                Value::Array(indexes) => {
                    indexes.iter().map(text).collect::<Result<Vec<_>>>()?.into()
                }
                index => text(index)?,
            };
            answer.insert(name.clone(), value);
        }
        Ok(answer.into())
    };
    if call.expect.get("error").is_some() {
        return Ok(call.expect.clone());
    }
    match call.read.as_str() {
        "findThread" | "turnItem" => text(&call.expect),
        "threadRecords" | "recoveryRecords" => records(&call.expect),
        "visibleItems" => {
            let indexes = call.expect.as_array().context("items")?;
            Ok(indexes.iter().map(text).collect::<Result<Vec<_>>>()?.into())
        }
        "turnStart" => {
            let mut answer = call.expect.clone();
            answer["records"] = records(&call.expect["records"])?;
            Ok(answer)
        }
        _ => Ok(call.expect.clone()),
    }
}

fn value(value: &Value) -> Result<Sqlite> {
    Ok(match value {
        Value::Null => Sqlite::Null,
        Value::Number(number) => match number.as_i64() {
            Some(integer) => Sqlite::Integer(integer),
            None => Sqlite::Real(number.as_f64().context("a number")?),
        },
        Value::String(text) => Sqlite::Text(text.clone()),
        other => anyhow::bail!("unexpected column value {other}"),
    })
}

/// A database holding the fixture's rows, made by this server's migrations.
async fn database(
    directory: &std::path::Path,
    tables: &serde_json::Map<String, Value>,
) -> Result<Store> {
    let store = Store::open(Options::new(StateDir::new(directory))).await?;
    let tables = tables
        .iter()
        .map(|(name, table)| {
            let Table { columns, rows } = Table::deserialize(table)?;
            let rows = rows
                .iter()
                .map(|row| row.iter().map(value).collect())
                .collect::<Result<Vec<Vec<_>>>>()?;
            Ok((name.clone(), columns, rows))
        })
        .collect::<Result<Vec<_>>>()?;
    store
        .write(move |tx| -> Result<(), talia_store::Error> {
            for (name, columns, rows) in &tables {
                let places = vec!["?"; columns.len()].join(", ");
                let columns = columns.join(", ");
                let sql = format!("INSERT INTO {name} ({columns}) VALUES ({places})");
                let mut statement = tx.prepare(&sql)?;
                for row in rows {
                    statement.execute(params_from_iter(row))?;
                }
            }
            Ok(())
        })
        .await?;
    Ok(store)
}

#[tokio::test]
async fn reads_answer_as_upstream_does() -> Result<()> {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = std::fs::read_dir(&fixtures)?
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<Vec<_>>>()?;
    files.sort();
    assert!(!files.is_empty());
    let mut failures = BTreeMap::new();
    for file in files {
        let fixture: Fixture = talia_json::from_str(&std::fs::read_to_string(&file)?)?;
        let directory = tempfile::tempdir()?;
        let store = database(directory.path(), &fixture.tables).await?;
        let reads = SqlReads::new(store);
        let name = file
            .file_stem()
            .context("a name")?
            .to_string_lossy()
            .into_owned();
        for (index, call) in fixture.calls.iter().enumerate() {
            let actual = answer(&reads, call)
                .await
                .unwrap_or_else(|error| json!({ "failed": format!("{error:?}") }));
            let expected = expected(call, &fixture.strings)?;
            if actual != expected {
                failures.insert(
                    format!(
                        "{name} #{index}: {} {} {:?} {}",
                        call.read,
                        call.thread_id,
                        call.fields,
                        call.filter
                            .as_ref()
                            .map(Value::to_string)
                            .unwrap_or_default()
                    ),
                    difference(&expected, &actual),
                );
            }
        }
    }
    let report = failures
        .iter()
        .take(8)
        .map(|(call, difference)| format!("{call}\n{difference}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        failures.is_empty(),
        "{} reads differ:\n{report}",
        failures.len()
    );
    Ok(())
}

/// The first place two answers differ.
fn difference(expected: &Value, actual: &Value) -> String {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for name in left.keys().chain(right.keys()) {
                let (left, right) = (left.get(name), right.get(name));
                if left != right {
                    let null = Value::Null;
                    return format!(
                        "  in {name}: {}",
                        difference(left.unwrap_or(&null), right.unwrap_or(&null))
                    );
                }
            }
            "  equal".into()
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            match left
                .iter()
                .zip(right)
                .enumerate()
                .find(|(_, (a, b))| a != b)
            {
                Some((index, (a, b))) => format!("[{index}] {}", difference(a, b)),
                None => "  equal".into(),
            }
        }
        _ => format!("\n  upstream {expected}\n  talia    {actual}"),
    }
}
