//! What a write checks against the read tables, inside its transaction and
//! before it appends anything (`EventSink.ts`, `writeEffect` and the
//! `writeIf…` variants).

use serde::Serialize;
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2ContextTransferType as TransferType, stored,
};
use talia_kernel::{Guard, WorkRecord};
use talia_model::*;
use talia_store::WriteTx;
use talia_store::rusqlite::{OptionalExtension, Params};

use crate::error::Failure;

/// A value as a read table's `payload_json` holds it.
fn stored_form<T: Serialize>(value: &T) -> Result<String, Failure> {
    Ok(stored::with(|| talia_json::to_string(value))?)
}

/// One text column of the first row, if there is one.
fn text(tx: &WriteTx<'_>, sql: &str, params: impl Params) -> Result<Option<String>, Failure> {
    Ok(tx
        .prepare_cached(sql)?
        .query_row(params, |row| row.get(0))
        .optional()?)
}

fn is_stored<T: Serialize>(
    tx: &WriteTx<'_>,
    sql: &str,
    id: &str,
    expected: &T,
) -> Result<bool, Failure> {
    Ok(text(tx, sql, [id])? == Some(stored_form(expected)?))
}

/// The one node snapshot of a write is the stored one already.
pub(crate) fn node_is_stored(tx: &WriteTx<'_>, events: &[Event]) -> Result<bool, Failure> {
    let [event] = events else { return Ok(false) };
    let EventBody::NodeUpdated(node) = &event.body else {
        return Ok(false);
    };
    is_stored(
        tx,
        "SELECT payload_json FROM orchestration_v2_projection_nodes WHERE node_id = ?1",
        node.id.as_str(),
        node.as_ref(),
    )
}

/// Whether the caller's condition still holds.
pub(crate) fn holds(tx: &WriteTx<'_>, guard: Guard) -> Result<bool, Failure> {
    match guard {
        Guard::None => Ok(true),
        Guard::OnlyIf(condition) => Ok(condition()),
        Guard::RunCurrent {
            thread_id,
            run_id,
            attempt_id,
            status,
            unless_interrupt_requested,
        } => {
            let current: Option<(String, Option<String>)> = tx
                .prepare_cached(
                    "SELECT status, json_extract(payload_json, '$.activeAttemptId') \
                     FROM orchestration_v2_projection_runs \
                     WHERE run_id = ?1 AND thread_id = ?2",
                )?
                .query_row((run_id.as_str(), thread_id.as_str()), |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            let is_current = current.is_some_and(|(stored_status, stored_attempt)| {
                stored_status == status.as_str()
                    && stored_attempt.as_deref() == Some(attempt_id.as_str())
            });
            let Some((request, result)) = unless_interrupt_requested else {
                return Ok(is_current);
            };
            if !is_current {
                return Ok(false);
            }
            let exists = |item: &TurnItemId| {
                text(
                    tx,
                    "SELECT turn_item_id FROM orchestration_v2_projection_turn_items \
                     WHERE thread_id = ?1 AND turn_item_id = ?2",
                    (thread_id.as_str(), item.as_str()),
                )
                .map(|found| found.is_some())
            };
            let pending = exists(&request)? && !exists(&result)?;
            Ok(!pending)
        }
        Guard::ProviderThreadOwner {
            provider_thread_id,
            run_id,
            attempt_id,
            last_run_ordinal,
        } => {
            let current: Option<(Option<String>, Option<i64>)> = tx
                .prepare_cached(
                    "SELECT json_extract(r.payload_json, '$.activeAttemptId'), p.last_run_ordinal \
                     FROM orchestration_v2_projection_provider_threads p \
                     JOIN orchestration_v2_projection_runs r \
                     ON r.run_id = ?1 AND r.thread_id = p.thread_id \
                     WHERE p.provider_thread_id = ?2 LIMIT 1",
                )?
                .query_row((run_id.as_str(), provider_thread_id.as_str()), |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            Ok(current.is_some_and(|(stored_attempt, ordinal)| {
                stored_attempt.as_deref() == Some(attempt_id.as_str())
                    && ordinal == i64::try_from(last_run_ordinal).ok()
            }))
        }
        Guard::ProviderThreadUnchanged(expected) => is_stored(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_provider_threads \
             WHERE provider_thread_id = ?1",
            expected.id.as_str(),
            expected.as_ref(),
        ),
        Guard::TurnItemUnchanged(expected) => {
            let id = stored::to_value(&expected)?;
            is_stored(
                tx,
                "SELECT payload_json FROM orchestration_v2_projection_turn_items \
                 WHERE turn_item_id = ?1",
                id["id"].as_str().unwrap_or_default(),
                expected.as_ref(),
            )
        }
        Guard::SubagentUnchanged(expected) => is_stored(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_subagents \
             WHERE subagent_id = ?1",
            expected.id.as_str(),
            expected.as_ref(),
        ),
        Guard::NotEndedAfter { record, at } => {
            Ok(ended_at(tx, &record)?.is_none_or(|ended| ended <= at))
        }
    }
}

/// When the stored record ended; `None` while it is at work.
fn ended_at(tx: &WriteTx<'_>, record: &WorkRecord) -> Result<Option<Timestamp>, Failure> {
    let (table, key, id) = match record {
        WorkRecord::Node(id) => ("nodes", "node_id", id.as_str()),
        WorkRecord::Subagent(id) => ("subagents", "subagent_id", id.as_str()),
        WorkRecord::TurnItem(id) => ("turn_items", "turn_item_id", id.as_str()),
        WorkRecord::ProviderTurn(id) => ("provider_turns", "provider_turn_id", id.as_str()),
    };
    let sql = format!(
        "SELECT json_extract(payload_json, '$.completedAt') FROM orchestration_v2_projection_{table} \
         WHERE {key} = ?1 AND CASE WHEN json_valid(payload_json) THEN \
           json_extract(payload_json, '$.status') NOT IN ('pending', 'running', 'waiting') \
           AND json_extract(payload_json, '$.completedAt') IS NOT NULL END"
    );
    let ended = text(tx, &sql, [id])?;
    Ok(ended.and_then(|at| Timestamp::parse(&at).ok()))
}

/// Another thread's provider thread already has this native session.
pub(crate) fn native_thread_owned(
    tx: &WriteTx<'_>,
    imported: &ProviderThread,
) -> Result<bool, Failure> {
    let Some(native) = &imported.native_thread_ref else {
        return Ok(false);
    };
    let owner = text(
        tx,
        "SELECT provider_thread_id FROM orchestration_v2_projection_provider_threads \
         WHERE driver = ?1 AND provider_instance_id = ?2 AND thread_id IS NOT ?3 \
         AND (CASE WHEN json_valid(payload_json) \
              THEN json_extract(payload_json, '$.nativeThreadRef.nativeId') END) = ?4 \
         LIMIT 1",
        (
            imported.driver.as_str(),
            imported.provider_instance_id.as_str(),
            imported.app_thread_id.as_ref().map(ThreadId::as_str),
            native.native_id.as_ref().map(|id| id.as_str()),
        ),
    )?;
    Ok(owner.is_some())
}

/// The last run of a thread that a live fork of it still shows, directly or
/// through further forks (`lastRunsShownByLiveForks`).
const LAST_RUN_SHOWN_BY_FORKS: &str = "WITH RECURSIVE showing(thread_id, deleted_at, through) AS (
  SELECT fork.thread_id, fork.deleted_at, fork_run.ordinal
  FROM orchestration_v2_projection_context_transfers AS transfer
  JOIN orchestration_v2_projection_threads AS fork ON fork.thread_id = transfer.target_thread_id
  JOIN orchestration_v2_projection_runs AS fork_run
    ON fork_run.run_id = json_extract(fork.payload_json, '$.forkedFrom.runId')
  WHERE transfer.source_thread_id = ?1
    AND transfer.type = 'fork'
    AND fork_run.thread_id = ?1
    AND json_extract(fork.payload_json, '$.forkedFrom.type') = 'run'
    AND json_extract(fork.payload_json, '$.forkedFrom.threadId') = ?1
    AND json_extract(fork.payload_json, '$.lineage.sideChat') IS NOT 1
  UNION
  SELECT child.thread_id, child.deleted_at, showing.through
  FROM showing
  JOIN orchestration_v2_projection_context_transfers AS transfer
    ON transfer.source_thread_id = showing.thread_id AND transfer.type = 'fork'
  JOIN orchestration_v2_projection_threads AS child ON child.thread_id = transfer.target_thread_id
  WHERE json_extract(child.payload_json, '$.forkedFrom.type') = 'run'
    AND json_extract(child.payload_json, '$.forkedFrom.threadId') = showing.thread_id
    AND json_extract(child.payload_json, '$.lineage.sideChat') IS NOT 1
)
SELECT run_id FROM orchestration_v2_projection_runs
WHERE thread_id = ?1 AND run_id = ?2
  AND ordinal <= (SELECT MAX(through) FROM showing WHERE deleted_at IS NULL)";

/// Why a fork or merge-back command must be refused: its source thread is
/// missing or deleted. A fork may still take a run that a live fork shows.
pub(crate) fn missing_source(
    tx: &WriteTx<'_>,
    command_type: &str,
    events: &[Event],
) -> Result<Option<&'static str>, Failure> {
    let merge_back = command_type == "thread.merge_back";
    if !merge_back && command_type != "thread.fork" {
        return Ok(None);
    }
    for event in events {
        let (source, fork_run) = match &event.body {
            EventBody::ThreadCreated(thread) if !merge_back => match &thread.forked_from {
                Some(ForkedFrom::Run(from)) => (&from.thread_id, Some(&from.run_id)),
                _ => continue,
            },
            EventBody::ContextTransferCreated(transfer)
                if merge_back && transfer.r#type == TransferType::MergeBack =>
            {
                (&transfer.source_thread_id, None)
            }
            _ => continue,
        };
        let live = text(
            tx,
            "SELECT thread_id FROM orchestration_v2_projection_threads \
             WHERE thread_id = ?1 AND deleted_at IS NULL",
            [source.as_str()],
        )?;
        if live.is_some() {
            continue;
        }
        let shown = match fork_run {
            Some(run) => text(tx, LAST_RUN_SHOWN_BY_FORKS, (source.as_str(), run.as_str()))?,
            None => None,
        };
        if shown.is_none() {
            return Ok(Some(if merge_back {
                "Cannot merge back from a missing or deleted thread."
            } else {
                "Cannot fork a missing or deleted thread."
            }));
        }
    }
    Ok(None)
}
