//! The records of one thread (`readCanonicalProjection`,
//! `ProjectionStore.ts:5373-6750`, without the client's history window).

use std::collections::HashMap;

use serde::de::DeserializeOwned;
use talia_kernel::{ReadError, RecordFilter};
use talia_model::*;
use talia_store::rusqlite::Connection;

use crate::error::Failure;
use crate::order::{message_ordinals, sort_messages};
use crate::query::Sql;

pub(crate) fn thread(conn: &Connection, thread_id: &ThreadId) -> Result<Option<Thread>, Failure> {
    let mut sql =
        Sql::new("SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id =");
    sql.bind(thread_id.as_str()).push("LIMIT 1");
    Ok(sql.payloads(conn)?.into_iter().next())
}

pub(crate) fn thread_records(
    conn: &Connection,
    thread_id: &ThreadId,
    fields: &[RecordField],
    filter: &RecordFilter,
) -> Result<ThreadRecords, Failure> {
    let thread = thread(conn, thread_id)?.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
    if *filter != RecordFilter::default() {
        return Err(ReadError::NotBuilt("record filters").into());
    }
    let mut records = ThreadRecords::of(thread);
    let id = thread_id.as_str();
    let wants = |field| fields.contains(&field);

    if wants(RecordField::Runs) {
        records.runs = of_thread(conn, id, "runs", "ORDER BY ordinal ASC")?;
    }
    if wants(RecordField::Attempts) {
        records.attempts = of_thread(
            conn,
            id,
            "run_attempts",
            "ORDER BY run_id ASC, attempt_ordinal ASC",
        )?;
    }
    if wants(RecordField::Nodes) {
        records.nodes = of_thread(
            conn,
            id,
            "nodes",
            "ORDER BY COALESCE(started_at, ''), node_id ASC",
        )?;
    }
    if wants(RecordField::Subagents) {
        records.subagents = of_thread(
            conn,
            id,
            "subagents",
            "ORDER BY COALESCE(started_at, ''), subagent_id ASC",
        )?;
    }
    if wants(RecordField::ProviderSessions) {
        records.provider_sessions = provider_sessions(conn, id)?;
    }
    if wants(RecordField::ProviderThreads) {
        records.provider_threads = provider_threads(conn, id)?;
    }
    if wants(RecordField::ProviderTurns) {
        records.provider_turns = of_thread(
            conn,
            id,
            "provider_turns",
            "ORDER BY provider_thread_id ASC, ordinal ASC",
        )?;
    }
    if wants(RecordField::RuntimeRequests) {
        records.runtime_requests = of_thread(
            conn,
            id,
            "runtime_requests",
            "ORDER BY created_at ASC, runtime_request_id ASC",
        )?;
    }
    if wants(RecordField::Messages) {
        records.messages = of_thread(
            conn,
            id,
            "messages",
            "ORDER BY created_at ASC, message_id ASC",
        )?;
    }
    if wants(RecordField::Plans) {
        records.plans = of_thread(conn, id, "plans", "ORDER BY plan_id ASC")?;
    }
    if wants(RecordField::CheckpointScopes) {
        records.checkpoint_scopes = of_thread(
            conn,
            id,
            "checkpoint_scopes",
            "ORDER BY ordinal_within_parent ASC, scope_id ASC",
        )?;
    }
    if wants(RecordField::Checkpoints) {
        records.checkpoints = of_thread(
            conn,
            id,
            "checkpoints",
            "ORDER BY scope_id ASC, ordinal_within_scope ASC",
        )?;
    }
    if wants(RecordField::ContextHandoffs) {
        records.context_handoffs = of_thread(conn, id, "context_handoffs", "ORDER BY rowid ASC")?;
    }
    if wants(RecordField::ContextTransfers) {
        records.context_transfers = context_transfers(conn, id)?;
    }
    if wants(RecordField::TurnItems) {
        records.turn_items = of_thread(
            conn,
            id,
            "turn_items",
            "ORDER BY ordinal ASC, turn_item_id ASC",
        )?;
    }
    if records.messages.len() > 1 {
        // The loaded items already order the messages when they are all there.
        let ordinals = if wants(RecordField::TurnItems) {
            HashMap::new()
        } else {
            message_ordinals(conn, id, None)?
        };
        sort_messages(&mut records.messages, &records.turn_items, ordinals);
    }
    Ok(records)
}

/// `table` names a projection table that has a `thread_id` column.
fn of_thread<T: DeserializeOwned>(
    conn: &Connection,
    thread_id: &str,
    table: &str,
    order: &str,
) -> Result<Vec<T>, Failure> {
    let mut sql = Sql::new("SELECT payload_json FROM");
    sql.push(&format!(
        "orchestration_v2_projection_{table} WHERE thread_id ="
    ))
    .bind(thread_id)
    .push(order);
    sql.payloads(conn)
}

fn provider_sessions(conn: &Connection, thread_id: &str) -> Result<Vec<ProviderSession>, Failure> {
    let mut sql = Sql::new(
        "SELECT sessions.payload_json
        FROM orchestration_v2_projection_provider_sessions AS sessions
        INNER JOIN orchestration_v2_projection_provider_session_bindings AS bindings
          ON bindings.provider_session_id = sessions.provider_session_id
        WHERE bindings.thread_id =",
    );
    sql.bind(thread_id)
        .push("ORDER BY sessions.updated_at ASC, sessions.provider_session_id ASC");
    sql.payloads(conn)
}

/// The provider threads of the thread's own turns, of its nodes and of its
/// tasks.
fn provider_threads(conn: &Connection, thread_id: &str) -> Result<Vec<ProviderThread>, Failure> {
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_provider_threads
        WHERE (thread_id =",
    );
    sql.bind(thread_id).push("OR owner_node_id IN (");
    nodes_owning_provider_threads(&mut sql, thread_id);
    sql.push(
        ") OR provider_thread_id IN (
          SELECT provider_thread_id FROM orchestration_v2_projection_subagents
          WHERE thread_id =",
    )
    .bind(thread_id)
    .push(
        "AND provider_thread_id IS NOT NULL))
        ORDER BY COALESCE(first_run_ordinal, 0), provider_thread_id ASC",
    );
    sql.payloads(conn)
}

/// Starts from the few owned provider threads; a thread can have a large
/// settled node history.
pub(crate) fn nodes_owning_provider_threads(sql: &mut Sql, thread_id: &str) {
    sql.push(
        "SELECT owner.node_id
        FROM orchestration_v2_projection_provider_threads AS owned
          INDEXED BY orchestration_v2_projection_provider_threads_owner_idx
        CROSS JOIN orchestration_v2_projection_nodes AS owner
          ON owner.node_id = owned.owner_node_id
        WHERE owned.owner_node_id IS NOT NULL AND owner.thread_id =",
    )
    .bind(thread_id);
}

fn context_transfers(conn: &Connection, thread_id: &str) -> Result<Vec<ContextTransfer>, Failure> {
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_context_transfers
        WHERE (source_thread_id =",
    );
    sql.bind(thread_id)
        .push("OR target_thread_id =")
        .bind(thread_id)
        .push(") ORDER BY rowid ASC");
    sql.payloads(conn)
}
