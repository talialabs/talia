//! Runs, run attempts and execution nodes.

use std::sync::LazyLock;

use talia_model::{Event, Node, Run, RunAttempt, RunBackgroundWorkCancelled, RunOutputSubmitted};
use talia_store::rusqlite::params;
use talia_store::{Query, WriteTx};

use super::{payload, text};
use crate::error::Cause;

/// The new JSON with `path` kept from the stored row when the event leaves it
/// out (`keepRecordedRunField`).
fn keep_field(json: &str, path: &str) -> String {
    format!(
        "CASE
           WHEN json_type(excluded.payload_json, '{path}') IS NULL
             AND json_type(orchestration_v2_projection_runs.payload_json, '{path}') IS NOT NULL
           THEN json_set({json}, '{path}',
             orchestration_v2_projection_runs.payload_json -> '{path}')
           ELSE {json}
         END"
    )
}

/// Only a submission sets the output; a lifecycle write carries it as it was
/// when read (`keepRecordedRunOutput`).
fn keep_output(json: &str) -> String {
    format!(
        "CASE
           WHEN json_type(orchestration_v2_projection_runs.payload_json, '$.output') IS NOT NULL
           THEN json_set({json}, '$.output',
             json_extract(orchestration_v2_projection_runs.payload_json, '$.output'))
           ELSE {json}
         END"
    )
}

static UPSERT: LazyLock<String> = LazyLock::new(|| {
    let recorded = [
        "$.delegatedCompletion",
        "$.restartCancelledBackgroundWork",
        "$.explicitQueue",
    ]
    .iter()
    .fold("excluded.payload_json".to_owned(), |json, path| {
        keep_field(&json, path)
    });
    format!(
        "INSERT INTO orchestration_v2_projection_runs (
           run_id, thread_id, ordinal, provider, provider_instance_id, provider_thread_id,
           status, requested_at, completed_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(run_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           ordinal = excluded.ordinal,
           provider = excluded.provider,
           provider_instance_id = excluded.provider_instance_id,
           provider_thread_id = excluded.provider_thread_id,
           status = excluded.status,
           requested_at = excluded.requested_at,
           completed_at = excluded.completed_at,
           payload_json = {}",
        keep_output(&recorded)
    )
});

pub(super) fn write(tx: &WriteTx<'_>, run: &Run) -> Result<(), Cause> {
    tx.run(
        &UPSERT,
        params![
            text(run.id.as_str()),
            text(run.thread_id.as_str()),
            run.ordinal as i64,
            text(run.provider_instance_id.as_str()),
            run.provider_thread_id.as_ref().map(|id| text(id.as_str())),
            run.status.as_str(),
            run.requested_at.to_string(),
            run.completed_at.map(|at| at.to_string()),
            payload(run)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_attempt(
    tx: &WriteTx<'_>,
    event: &Event,
    attempt: &RunAttempt,
) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_run_attempts (
           attempt_id, thread_id, run_id, attempt_ordinal, root_node_id, provider,
           provider_instance_id, provider_thread_id, provider_turn_id, status, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(attempt_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           run_id = excluded.run_id,
           attempt_ordinal = excluded.attempt_ordinal,
           root_node_id = excluded.root_node_id,
           provider = excluded.provider,
           provider_instance_id = excluded.provider_instance_id,
           provider_thread_id = excluded.provider_thread_id,
           provider_turn_id = excluded.provider_turn_id,
           status = excluded.status,
           payload_json = excluded.payload_json",
        params![
            text(attempt.id.as_str()),
            text(event.thread_id.as_str()),
            text(attempt.run_id.as_str()),
            attempt.attempt_ordinal as i64,
            text(attempt.root_node_id.as_str()),
            text(attempt.provider_instance_id.as_str()),
            text(attempt.provider_thread_id.as_str()),
            attempt
                .provider_turn_id
                .as_ref()
                .map(|id| text(id.as_str())),
            attempt.status.as_str(),
            payload(attempt)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_node(tx: &WriteTx<'_>, node: &Node) -> Result<(), Cause> {
    // Node readers use the provider ids in `payload_json`. Copies an older
    // writer put in the columns are cleared.
    tx.run(
        "INSERT INTO orchestration_v2_projection_nodes (
           node_id, thread_id, run_id, parent_node_id, root_node_id, kind, status, started_at,
           completed_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(node_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           run_id = excluded.run_id,
           parent_node_id = excluded.parent_node_id,
           root_node_id = excluded.root_node_id,
           kind = excluded.kind,
           status = excluded.status,
           provider_thread_id = NULL,
           provider_turn_id = NULL,
           started_at = excluded.started_at,
           completed_at = excluded.completed_at,
           payload_json = excluded.payload_json",
        params![
            text(node.id.as_str()),
            text(node.thread_id.as_str()),
            node.run_id.as_ref().map(|id| text(id.as_str())),
            node.parent_node_id.as_ref().map(|id| text(id.as_str())),
            text(node.root_node_id.as_str()),
            node.kind.as_str(),
            node.status.as_str(),
            node.started_at.map(|at| at.to_string()),
            node.completed_at.map(|at| at.to_string()),
            payload(node)?,
        ],
    )?;
    Ok(())
}

/// Only this field changes, so a lifecycle write made meanwhile stays.
pub(super) fn write_cancelled_work(
    tx: &WriteTx<'_>,
    event: &Event,
    cancelled: &RunBackgroundWorkCancelled,
) -> Result<(), Cause> {
    tx.run(
        "UPDATE orchestration_v2_projection_runs
         SET payload_json = json_set(payload_json, '$.restartCancelledBackgroundWork', json(?1))
         WHERE run_id = ?2 AND thread_id = ?3",
        params![
            payload(&cancelled.restart_cancelled_background_work)?,
            text(cancelled.run_id.as_str()),
            text(event.thread_id.as_str()),
        ],
    )?;
    Ok(())
}

/// Only this field changes, so a lifecycle write made meanwhile stays.
pub(super) fn write_output(
    tx: &WriteTx<'_>,
    event: &Event,
    submitted: &RunOutputSubmitted,
) -> Result<(), Cause> {
    tx.run(
        "UPDATE orchestration_v2_projection_runs
         SET payload_json = json_set(payload_json, '$.output', json(?1))
         WHERE run_id = ?2 AND thread_id = ?3",
        params![
            payload(&submitted.output)?,
            text(submitted.run_id.as_str()),
            text(event.thread_id.as_str()),
        ],
    )?;
    Ok(())
}
