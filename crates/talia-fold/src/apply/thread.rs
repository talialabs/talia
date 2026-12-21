//! `orchestration_v2_projection_threads`.

use talia_contracts::OrchestrationV2AppThreadForkedFrom as ForkedFrom;
use talia_model::{Event, EventBody, Thread, ThreadId};
use talia_store::rusqlite::params;
use talia_store::{Query, WriteTx};

use super::{payload, stored_record, text};
use crate::error::Cause;

/// The stored thread, for an event that names only what changes in it.
pub(super) fn read(tx: &WriteTx<'_>, thread_id: &ThreadId) -> Result<Thread, Cause> {
    stored_record(
        tx,
        "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
        thread_id.as_str(),
    )?
    .ok_or_else(|| Cause::ThreadNotFound(thread_id.clone()))
}

pub(super) fn write(tx: &WriteTx<'_>, event: &Event, thread: &Thread) -> Result<(), Cause> {
    let payload_json = payload(thread)?;
    let thread_id = text(event.thread_id.as_str());
    let worktree = thread
        .worktree_path
        .as_ref()
        .map(|path| text(path.as_str()));
    match &event.body {
        // Queued with the settlement so a stop before its event is handled
        // still runs the settle script. A re-emitted settlement keeps its
        // `settledAt` and is skipped.
        EventBody::ThreadSettled(_) => {
            let settled = thread
                .settled_override
                .is_some_and(|value| value.as_str() == "settled");
            if let Some(settled_at) = thread.settled_at.filter(|_| settled && worktree.is_some()) {
                tx.run(
                    "INSERT INTO pending_settle_scripts (thread_id, settled_at)
                     SELECT ?1, ?2
                     WHERE NOT EXISTS (
                       SELECT 1 FROM orchestration_v2_projection_threads
                       WHERE thread_id = ?1 AND json_extract(payload_json, '$.settledAt') = ?2
                     )
                     ON CONFLICT (thread_id) DO UPDATE SET settled_at = excluded.settled_at",
                    params![thread_id, settled_at.to_string()],
                )?;
            }
        }
        // A queued settle script tears down the worktree it was settled in.
        // Dropped with the move, so it never runs in the new folder.
        EventBody::ThreadMetadataUpdated(_) => {
            tx.run(
                "DELETE FROM pending_settle_scripts
                 WHERE thread_id = ?1
                   AND EXISTS (
                     SELECT 1 FROM orchestration_v2_projection_threads
                     WHERE thread_id = ?1
                       AND json_extract(payload_json, '$.worktreePath') IS NOT ?2
                   )",
                params![thread_id, worktree],
            )?;
        }
        _ => {}
    }

    let instance = text(thread.provider_instance_id.as_str());
    tx.run(
        "INSERT INTO orchestration_v2_projection_threads (
           thread_id, project_id, title, default_provider, provider_instance_id, runtime_mode,
           interaction_mode, active_provider_thread_id, created_at, updated_at, archived_at,
           deleted_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(thread_id)
         DO UPDATE SET
           project_id = excluded.project_id,
           title = excluded.title,
           default_provider = excluded.default_provider,
           provider_instance_id = excluded.provider_instance_id,
           runtime_mode = excluded.runtime_mode,
           interaction_mode = excluded.interaction_mode,
           active_provider_thread_id = excluded.active_provider_thread_id,
           created_at = excluded.created_at,
           updated_at = excluded.updated_at,
           archived_at = excluded.archived_at,
           deleted_at = excluded.deleted_at,
           payload_json = excluded.payload_json",
        params![
            text(thread.id.as_str()),
            text(thread.project_id.as_str()),
            text(thread.title.as_str()),
            instance,
            thread.runtime_mode.as_str(),
            thread.interaction_mode.as_str(),
            thread
                .active_provider_thread_id
                .as_ref()
                .map(|id| text(id.as_str())),
            thread.created_at.to_string(),
            thread.updated_at.to_string(),
            thread.archived_at.map(|at| at.to_string()),
            thread.deleted_at.map(|at| at.to_string()),
            payload_json,
        ],
    )?;

    // Read once: the runs the fork took with it.
    if let (EventBody::ThreadCreated(_), Some(ForkedFrom::Run(fork))) =
        (&event.body, &thread.forked_from)
    {
        tx.run(
            "UPDATE orchestration_v2_projection_threads
             SET fork_run_ids_json = (
               SELECT json_group_array(run_id)
               FROM orchestration_v2_projection_runs
               WHERE thread_id = ?1
                 AND ordinal <= (
                   SELECT ordinal FROM orchestration_v2_projection_runs
                   WHERE thread_id = ?1 AND run_id = ?2
                 )
                 AND status <> 'rolled_back'
             )
             WHERE thread_id = ?3 AND fork_run_ids_json IS NULL",
            params![
                text(fork.thread_id.as_str()),
                text(fork.run_id.as_str()),
                thread_id
            ],
        )?;
    }
    Ok(())
}
