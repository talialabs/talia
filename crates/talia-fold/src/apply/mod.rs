//! The SQL fold: what each event writes to the projection tables
//! (`ProjectionStore.ts:3130-4244`).
//!
//! The statements name upstream's columns: triggers fire on the columns a
//! statement names, and a guarded upsert rewrites less than a full one.

mod content;
mod provider;
mod run;
mod thread;
mod work;

use std::borrow::Cow;

use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_contracts::stored;
use talia_json::utf16::to_well_formed;
use talia_model::{Event, EventBody, StoredEvent, ThreadId, Timestamp};
use talia_store::rusqlite::{OptionalExtension, params};
use talia_store::{Json, Query, WriteTx};

use crate::error::{Cause, FoldError};
use crate::{pull_request, rules};

/// What upstream's projection metadata names this fold.
const SCHEMA_VERSION: i64 = 2;

/// Upstream's guard on the size of a row it rewrites in place.
const REPEATABLE_UNITS: usize = 32 * 1024;

/// Writes what the events change in the projection tables, in their order, and
/// records the last sequence as projected (`applyStoredEvents`). `now` is the
/// time of that record.
///
/// # Errors
///
/// When an event cannot be written. The transaction must then be rolled back.
pub fn apply(tx: &WriteTx<'_>, events: &[StoredEvent], now: Timestamp) -> Result<(), FoldError> {
    let Some(last) = events.last() else {
        return Ok(());
    };
    for StoredEvent { event, .. } in events {
        write(tx, event).map_err(|cause| failed(event, cause))?;
    }
    record_sequence(tx, last.sequence, now).map_err(|cause| failed(&last.event, cause))
}

fn failed(event: &Event, cause: Cause) -> FoldError {
    FoldError::Apply {
        event_type: event.body.kind(),
        cause: Box::new(cause),
    }
}

fn write(tx: &WriteTx<'_>, event: &Event) -> Result<(), Cause> {
    use EventBody as E;
    match &event.body {
        E::ThreadCreated(thread)
        | E::ThreadArchived(thread)
        | E::ThreadUnarchived(thread)
        | E::ThreadDeleted(thread)
        | E::ThreadSettled(thread)
        | E::ThreadUnsettled(thread)
        | E::ThreadSnoozed(thread)
        | E::ThreadUnsnoozed(thread)
        | E::ThreadPinned(thread)
        | E::ThreadAutoSettleSet(thread)
        | E::ThreadUnpinned(thread)
        | E::ThreadPinReordered(thread)
        | E::ThreadActiveReordered(thread)
        | E::ThreadTagsUpdated(thread)
        | E::ThreadToolOverridesUpdated(thread)
        | E::ThreadVisited(thread)
        | E::ThreadMarkedUnread(thread)
        | E::ThreadMetadataUpdated(thread)
        | E::ThreadPullRequestSynced(thread)
        | E::ThreadIssueSynced(thread)
        | E::ThreadRuntimeModeUpdated(thread)
        | E::ThreadInteractionModeUpdated(thread)
        | E::ThreadModelSelectionUpdated(thread)
        | E::ThreadProviderSwitched(thread)
        | E::ThreadGuestShareUpdated(thread) => thread::write(tx, event, thread)?,
        E::RunCreated(run) | E::RunUpdated(run) => run::write(tx, run)?,
        E::RunAttemptCreated(attempt) | E::RunAttemptUpdated(attempt) => {
            run::write_attempt(tx, event, attempt)?;
        }
        E::NodeUpdated(node) => run::write_node(tx, node)?,
        E::ProviderSessionAttached(session) => {
            provider::write_session(tx, event, session)?;
            provider::bind_session(tx, event, session)?;
        }
        E::ProviderSessionUpdated(session) => provider::write_session(tx, event, session)?,
        E::ProviderSessionDetached(detached) => provider::detach_session(tx, event, detached)?,
        E::ProviderThreadUpdated(thread) => provider::write_thread(tx, event, thread)?,
        E::ProviderTurnUpdated(turn) => provider::write_turn(tx, event, turn)?,
        E::RuntimeRequestUpdated(request) => provider::write_request(tx, event, request)?,
        E::MessageUpdated(message) => content::write_message(tx, message)?,
        E::TurnItemUpdated(item) => content::write_turn_item(tx, item)?,
        E::CheckpointScopeCreated(scope) => content::write_checkpoint_scope(tx, scope)?,
        E::ThreadPullRequestLinkUpdated(link) => {
            let mut record = thread::read(tx, &event.thread_id)?;
            pull_request::apply_link(&mut record, link);
            thread::write(tx, event, &record)?;
        }
        E::ThreadVisitRecorded(visit) => {
            let mut record = thread::read(tx, &event.thread_id)?;
            rules::visit(&mut record, visit);
            thread::write(tx, event, &record)?;
        }
        E::RunBackgroundWorkCancelled(cancelled) => {
            run::write_cancelled_work(tx, event, cancelled)?;
        }
        E::RunOutputSubmitted(submitted) => run::write_output(tx, event, submitted)?,
        E::SubagentUpdated(subagent) => work::write_subagent(tx, subagent)?,
        E::PlanUpdated(plan) => work::write_plan(tx, plan)?,
        E::CheckpointCaptured(checkpoint) => work::write_checkpoint(tx, checkpoint)?,
        // A request writes no row; it only moves the thread.
        E::CheckpointRollbackRequested(_) => {}
        E::ContextHandoffUpdated(handoff) => work::write_handoff(tx, handoff)?,
        E::ContextTransferCreated(transfer) | E::ContextTransferUpdated(transfer) => {
            work::write_transfer(tx, transfer)?;
        }
    }
    if rules::moves_thread(event) {
        touch(tx, &event.thread_id, event.occurred_at)?;
    }
    Ok(())
}

fn touch(tx: &WriteTx<'_>, thread_id: &ThreadId, at: Timestamp) -> Result<(), Cause> {
    tx.run(
        "UPDATE orchestration_v2_projection_threads
         SET updated_at = ?1, payload_json = json_set(payload_json, '$.updatedAt', ?1)
         WHERE thread_id = ?2",
        params![at.to_string(), text(thread_id.as_str())],
    )?;
    Ok(())
}

fn record_sequence(tx: &WriteTx<'_>, sequence: i64, now: Timestamp) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_metadata (
           projection_name, schema_version, last_sequence, updated_at
         )
         VALUES ('thread-projections', ?1, ?2, ?3)
         ON CONFLICT(projection_name) DO UPDATE SET
           schema_version = excluded.schema_version,
           last_sequence = excluded.last_sequence,
           updated_at = excluded.updated_at",
        params![SCHEMA_VERSION, sequence, now.to_string()],
    )?;
    Ok(())
}

/// A record as upstream stores it in `payload_json`.
fn payload<T: Serialize>(record: &T) -> Result<String, Cause> {
    Ok(stored::with(|| talia_json::to_string(record))?)
}

/// A string for a text column, as `node:sqlite` binds it.
fn text(value: &str) -> Cow<'_, str> {
    to_well_formed(value)
}

/// The record in the `payload_json` of the row `sql` finds for `id`.
fn stored_record<T: DeserializeOwned>(
    tx: &WriteTx<'_>,
    sql: &str,
    id: &str,
) -> Result<Option<T>, Cause> {
    let row = tx
        .prepare_cached(sql)?
        .query_row([text(id)], |row| row.get::<_, Json<T>>(0))
        .optional()?;
    Ok(row.map(|Json(record)| record))
}

/// Whether upstream takes a row of this size for one it may rewrite in place.
fn repeatable(payload_json: &str) -> bool {
    talia_json::utf16::utf16_units(payload_json)
        .nth(REPEATABLE_UNITS)
        .is_none()
}
