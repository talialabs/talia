//! Provider sessions, threads, turns and the runtime requests they raise.

use talia_contracts::OrchestrationV2RuntimeRequestKind as RequestKind;
use talia_model::{
    Event, ProviderSession, ProviderSessionDetached, ProviderThread, ProviderTurn, RuntimeRequest,
    Thread,
};
use talia_store::rusqlite::params;
use talia_store::{Query, WriteTx};

use super::{payload, stored_record, text};
use crate::error::Cause;
use crate::rules;

pub(super) fn write_session(
    tx: &WriteTx<'_>,
    event: &Event,
    session: &ProviderSession,
) -> Result<(), Cause> {
    tx.run(
        "INSERT INTO orchestration_v2_projection_provider_sessions (
           provider_session_id, thread_id, provider, driver, provider_instance_id, status,
           updated_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?3, ?5, ?6, ?7)
         ON CONFLICT(provider_session_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           provider = excluded.provider,
           driver = excluded.driver,
           provider_instance_id = excluded.provider_instance_id,
           status = excluded.status,
           updated_at = excluded.updated_at,
           payload_json = excluded.payload_json",
        params![
            text(session.id.as_str()),
            text(event.thread_id.as_str()),
            text(session.provider_instance_id.as_str()),
            text(session.driver.as_str()),
            session.status.as_str(),
            session.updated_at.to_string(),
            payload(session)?,
        ],
    )?;
    Ok(())
}

pub(super) fn bind_session(
    tx: &WriteTx<'_>,
    event: &Event,
    session: &ProviderSession,
) -> Result<(), Cause> {
    tx.run(
        "INSERT OR IGNORE INTO orchestration_v2_projection_provider_session_bindings (
           provider_session_id, thread_id
         )
         VALUES (?1, ?2)",
        params![text(session.id.as_str()), text(event.thread_id.as_str())],
    )?;
    Ok(())
}

/// The thread lets go of the session; the session's row stays.
pub(super) fn detach_session(
    tx: &WriteTx<'_>,
    event: &Event,
    detached: &ProviderSessionDetached,
) -> Result<(), Cause> {
    tx.run(
        "DELETE FROM orchestration_v2_projection_provider_session_bindings
         WHERE provider_session_id = ?1 AND thread_id = ?2",
        params![
            text(detached.provider_session_id.as_str()),
            text(event.thread_id.as_str())
        ],
    )?;
    Ok(())
}

pub(super) fn write_thread(
    tx: &WriteTx<'_>,
    event: &Event,
    thread: &ProviderThread,
) -> Result<(), Cause> {
    let mut stamped = thread.clone();
    if rules::needs_stamps(thread) {
        let previous: Option<ProviderThread> = stored_record(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_provider_threads
             WHERE provider_thread_id = ?1 LIMIT 1",
            thread.id.as_str(),
        )?;
        rules::attribute_tasks(&mut stamped, previous.as_ref(), event);
    }
    let app_thread = thread.app_thread_id.as_ref().map(|id| text(id.as_str()));
    tx.run(
        "INSERT INTO orchestration_v2_projection_provider_threads (
           provider_thread_id, thread_id, owner_node_id, provider, driver, provider_instance_id,
           provider_session_id, status, first_run_ordinal, last_run_ordinal, updated_at,
           payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(provider_thread_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           owner_node_id = excluded.owner_node_id,
           provider = excluded.provider,
           driver = excluded.driver,
           provider_instance_id = excluded.provider_instance_id,
           provider_session_id = excluded.provider_session_id,
           status = excluded.status,
           first_run_ordinal = excluded.first_run_ordinal,
           last_run_ordinal = excluded.last_run_ordinal,
           updated_at = excluded.updated_at,
           payload_json = excluded.payload_json",
        params![
            text(thread.id.as_str()),
            app_thread,
            thread.owner_node_id.as_ref().map(|id| text(id.as_str())),
            text(thread.provider_instance_id.as_str()),
            text(thread.driver.as_str()),
            thread
                .provider_session_id
                .as_ref()
                .map(|id| text(id.as_str())),
            thread.status.as_str(),
            thread.first_run_ordinal.map(|ordinal| ordinal as i64),
            thread.last_run_ordinal.map(|ordinal| ordinal as i64),
            thread.updated_at.to_string(),
            payload(&stamped)?,
        ],
    )?;

    // The app thread follows the provider thread that last reported for it.
    let Some(app_thread_id) = &thread.app_thread_id else {
        return Ok(());
    };
    if rules::is_queued_placeholder(thread) {
        return Ok(());
    }
    let found: Option<Thread> = stored_record(
        tx,
        "SELECT payload_json FROM orchestration_v2_projection_threads
         WHERE thread_id = ?1 LIMIT 1",
        app_thread_id.as_str(),
    )?;
    let Some(mut app) = found else {
        return Ok(());
    };
    app.active_provider_thread_id = Some(thread.id.clone());
    if !event.cleanup {
        app.updated_at = thread.updated_at;
    }
    tx.run(
        "UPDATE orchestration_v2_projection_threads
         SET active_provider_thread_id = ?1, updated_at = ?2, payload_json = ?3
         WHERE thread_id = ?4",
        params![
            text(thread.id.as_str()),
            app.updated_at.to_string(),
            payload(&app)?,
            text(app_thread_id.as_str()),
        ],
    )?;
    Ok(())
}

pub(super) fn write_turn(
    tx: &WriteTx<'_>,
    event: &Event,
    turn: &ProviderTurn,
) -> Result<(), Cause> {
    let mut kept = turn.clone();
    if !matches!(turn.token_usage, Some(Some(_))) {
        let previous: Option<ProviderTurn> = stored_record(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_provider_turns
             WHERE provider_turn_id = ?1 LIMIT 1",
            turn.id.as_str(),
        )?;
        rules::keep_usage(&mut kept, previous.as_ref());
    }
    tx.run(
        "INSERT INTO orchestration_v2_projection_provider_turns (
           provider_turn_id, thread_id, provider_thread_id, node_id, run_attempt_id, ordinal,
           status, started_at, completed_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(provider_turn_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           provider_thread_id = excluded.provider_thread_id,
           node_id = excluded.node_id,
           run_attempt_id = excluded.run_attempt_id,
           ordinal = excluded.ordinal,
           status = excluded.status,
           started_at = excluded.started_at,
           completed_at = excluded.completed_at,
           payload_json = excluded.payload_json",
        params![
            text(kept.id.as_str()),
            text(event.thread_id.as_str()),
            text(kept.provider_thread_id.as_str()),
            text(kept.node_id.as_str()),
            kept.run_attempt_id.as_ref().map(|id| text(id.as_str())),
            kept.ordinal as i64,
            kept.status.as_str(),
            kept.started_at.map(|at| at.to_string()),
            kept.completed_at.map(|at| at.to_string()),
            payload(&kept)?,
        ],
    )?;
    Ok(())
}

pub(super) fn write_request(
    tx: &WriteTx<'_>,
    event: &Event,
    request: &RuntimeRequest,
) -> Result<(), Cause> {
    let kind = match request.kind {
        RequestKind::ProviderRequestKind(kind) => kind.as_str(),
        RequestKind::Variant1(kind) => kind.as_str(),
    };
    tx.run(
        "INSERT INTO orchestration_v2_projection_runtime_requests (
           runtime_request_id, thread_id, node_id, provider_turn_id, kind, status, created_at,
           resolved_at, payload_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(runtime_request_id)
         DO UPDATE SET
           thread_id = excluded.thread_id,
           node_id = excluded.node_id,
           provider_turn_id = excluded.provider_turn_id,
           kind = excluded.kind,
           status = excluded.status,
           created_at = excluded.created_at,
           resolved_at = excluded.resolved_at,
           payload_json = excluded.payload_json",
        params![
            text(request.id.as_str()),
            text(event.thread_id.as_str()),
            text(request.node_id.as_str()),
            request
                .provider_turn_id
                .as_ref()
                .map(|id| text(id.as_str())),
            kind,
            request.status.as_str(),
            request.created_at.to_string(),
            request.resolved_at.map(|at| at.to_string()),
            payload(request)?,
        ],
    )?;
    Ok(())
}
